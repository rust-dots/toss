//! Background loops: live no-key collector with sliding-window decay and
//! real DART 60s freshness gate, Toss/Public-KRX/Shadow C10 loop, OpenBot
//! folder hot-reload watcher, 1H hourly situation check, and EOD lifecycle.
//!
//! All loops are advisory-only data pumps: they collect, parse, gate and
//! mark cells dirty. Nothing here touches an order surface.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use cockpit_collector::fetcher::RawItemBuilder;
use cockpit_collector::health::{env_satisfied, is_krx_kind_today, is_official_opendart};
use cockpit_collector::{CollectorScheduler, ConnectorSpec};
use cockpit_core::dedup::normalize_domain;
use cockpit_core::{
    evaluate_signal_quality, CellId, QualityGrade, RawItemSignalRow, SignalQualityInput,
};
use cockpit_engine::jev::GateMode;
use cockpit_engine::timeline::KST_OFFSET_SEC;
use cockpit_engine::SectorQuoteSnapshot;
use cockpit_toss::cells::{C10CellEvaluator, LiveMarketInputs};
use cockpit_toss::public_quotes::PublicQuoteClient;
use cockpit_toss::rest::TossReadOnlyRestClient;
use cockpit_toss::PublicQuoteSnapshot;
use futures_util::stream::{self, StreamExt};

use crate::server::AppState;
use crate::service::{CellWindowEvent, CockpitService};

/// Ingestion counters returned for one connector fetch.
#[derive(Debug, Default)]
struct IngestionStats {
    ingested: u64,
    filtered_noise: u64,
    deduped: u64,
    latest_published: Option<String>,
}

/// Computes the age in whole minutes between `published_at` and `now`
/// (returning `None` if unparseable, clamping future timestamps to `0`).
pub fn compute_age_minutes(published_at: &str, now: DateTime<Utc>) -> Option<i64> {
    let raw = published_at.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some((now - dt.with_timezone(&Utc)).num_minutes().max(0));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(raw) {
        return Some((now - dt.with_timezone(&Utc)).num_minutes().max(0));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y.%m.%d %H:%M:%S",
        "%Y.%m.%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, fmt) {
            let kst = FixedOffset::east_opt(KST_OFFSET_SEC)?;
            let dt = kst
                .from_local_datetime(&naive)
                .single()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| naive.and_utc());
            return Some((now - dt).num_minutes().max(0));
        }
    }
    for fmt in ["%Y-%m-%d", "%Y.%m.%d", "%Y%m%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(raw, fmt) {
            if let Some(naive) = date.and_hms_opt(0, 0, 0) {
                let kst = FixedOffset::east_opt(KST_OFFSET_SEC)?;
                let dt = kst
                    .from_local_datetime(&naive)
                    .single()
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|| naive.and_utc());
                return Some((now - dt).num_minutes().max(0));
            }
        }
    }
    None
}

/// Converts a [`PublicQuoteSnapshot`] into an engine [`SectorQuoteSnapshot`].
fn to_sector_quote_snapshot(
    snap: &PublicQuoteSnapshot,
    override_last_price: Option<f64>,
) -> SectorQuoteSnapshot {
    let last_price = override_last_price
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(snap.last_price);
    let prev_close =
        (snap.prev_close.is_finite() && snap.prev_close > 0.0).then_some(snap.prev_close);
    let change_pct = snap.change_pct.is_finite().then_some(snap.change_pct);
    let avg_volume_20d = (snap.avg_volume_20d.is_finite() && snap.avg_volume_20d > 0.0)
        .then_some(snap.avg_volume_20d);
    let volume_ratio_20d = (snap.volume_ratio_20d.is_finite() && snap.volume_ratio_20d > 0.0)
        .then_some(snap.volume_ratio_20d);
    let sma_20 = (snap.sma_20.is_finite() && snap.sma_20 > 0.0).then_some(snap.sma_20);
    let high_20d = (snap.high_20d.is_finite() && snap.high_20d > 0.0).then_some(snap.high_20d);
    let swing_low_20d = (snap.low_20d.is_finite() && snap.low_20d > 0.0).then_some(snap.low_20d);
    let swing_low_60d = (snap.low_60d.is_finite() && snap.low_60d > 0.0).then_some(snap.low_60d);
    let high_52w = (snap.fifty_two_week_high.is_finite() && snap.fifty_two_week_high > 0.0)
        .then_some(snap.fifty_two_week_high);
    let low_52w = (snap.fifty_two_week_low.is_finite() && snap.fifty_two_week_low > 0.0)
        .then_some(snap.fifty_two_week_low);
    let atr_14_pct =
        (snap.atr_14_pct.is_finite() && snap.atr_14_pct > 0.0).then_some(snap.atr_14_pct);
    let atr_14 = if last_price.is_finite() && last_price > 0.0 {
        atr_14_pct.map(|pct| last_price * pct)
    } else {
        None
    };

    SectorQuoteSnapshot {
        last_price,
        prev_close,
        change_pct,
        volume: snap.volume,
        avg_volume_20d,
        volume_ratio_20d,
        sma_20,
        high_20d,
        swing_low_20d,
        swing_low_60d,
        high_52w,
        low_52w,
        atr_14,
        atr_14_pct,
    }
}

/// Fetches public KRX quotes and 14-day ATR% via `PublicQuoteClient`, updates
/// `service.prices`, `service.atr_pcts`, and `service.quote_snapshots`, sets
/// `market_data_mode = "PUBLIC_KRX"`, and recalculates picks.
pub async fn refresh_public_krx_quotes(
    service: &Arc<CockpitService>,
    client: &PublicQuoteClient,
    tickers: &[String],
) -> usize {
    let quotes = client.fetch_quotes(tickers).await;
    if quotes.is_empty() {
        return 0;
    }
    let count = quotes.len();
    {
        let mut prices = service.prices.lock().unwrap();
        let mut atrs = service.atr_pcts.lock().unwrap();
        let mut q_snaps = service.quote_snapshots.lock().unwrap();
        for (ticker, snap) in quotes {
            if snap.last_price.is_finite() && snap.last_price > 0.0 {
                prices.insert(ticker.clone(), snap.last_price);
                q_snaps.insert(ticker.clone(), to_sector_quote_snapshot(&snap, None));
            }
            if snap.atr_14_pct.is_finite() && snap.atr_14_pct > 0.0 {
                atrs.insert(ticker, snap.atr_14_pct);
            }
        }
    }
    *service.market_data_mode.lock().unwrap() = "PUBLIC_KRX".to_string();
    if count > 0 {
        service.note_public_quote_success();
    }
    let _ = service.recalculate_picks();
    count
}

/// Refreshes `service.atr_pcts` and `service.quote_snapshots` from
/// `PublicQuoteClient` without altering `LIVE_TOSS` prices or `market_data_mode`.
async fn refresh_public_atr_only(
    service: &Arc<CockpitService>,
    client: &PublicQuoteClient,
    tickers: &[String],
) {
    let quotes = client.fetch_quotes(tickers).await;
    if quotes.is_empty() {
        return;
    }
    let live_prices = service.prices.lock().unwrap().clone();
    let mut atrs = service.atr_pcts.lock().unwrap();
    let mut q_snaps = service.quote_snapshots.lock().unwrap();
    for (ticker, snap) in quotes {
        let override_price = live_prices.get(&ticker).copied();
        if snap.atr_14_pct.is_finite() && snap.atr_14_pct > 0.0 {
            atrs.insert(ticker.clone(), snap.atr_14_pct);
        }
        if (snap.last_price.is_finite() && snap.last_price > 0.0)
            || override_price.is_some_and(|p| p.is_finite() && p > 0.0)
        {
            q_snaps.insert(ticker, to_sector_quote_snapshot(&snap, override_price));
        }
    }
}

/// Live no-key collection loop: executes an immediate initial pass, then every
/// 20s polls `due_specs`, parses signals through quality/dedup/lexicon gates,
/// updates sliding-window `C01..C09` cells, enforces DART 60s freshness and
/// persists connector health.
pub fn spawn_collector_loop(state: AppState) {
    tokio::spawn(async move {
        // rustls cannot finish the post-handshake renegotiation that
        // fred.stlouisfed.org requests, so that one host is fetched below
        // with curl.exe (schannel). A 5s connect deadline does not help:
        // the TCP handshake already succeeds and the body never arrives.
        // Forcing HTTP/1 on this shared client is also the wrong lever.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(7))
            .build()
            .expect("reqwest client");
        let mut scheduler = CollectorScheduler::new(state.service.specs.clone());
        scheduler.register_default_post_bodies();
        let fetch_sched = Arc::new({
            let mut s = CollectorScheduler::new(state.service.specs.clone());
            s.register_default_post_bodies();
            s
        });

        // Immediate initial pass so live data populates shortly after server boot.
        run_collector_round(&state.service, &http, &mut scheduler, &fetch_sched).await;

        let mut ticker = tokio::time::interval(Duration::from_secs(20));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            run_collector_round(&state.service, &http, &mut scheduler, &fetch_sched).await;
        }
    });
}

/// Executes one concurrent collection round across all currently due specs.
async fn run_collector_round(
    service: &Arc<CockpitService>,
    http: &reqwest::Client,
    scheduler: &mut CollectorScheduler,
    fetch_sched: &Arc<CollectorScheduler>,
) {
    let round_started = std::time::Instant::now();
    let now_ms = chrono::Utc::now().timestamp_millis() as u64;
    let mut due_specs: Vec<ConnectorSpec> = scheduler
        .due_specs(now_ms)
        .into_iter()
        .map(|d| d.spec.clone())
        .collect();

    // Include WS routes that declare a public HTTP(S) REST fallback (`probe_override_url`),
    // e.g. `c01_upbit_ws` and `c01_binance_ws`.
    for spec in &fetch_sched.specs {
        let poll_interval_ms = (spec.poll_sec as u64).saturating_mul(1000);
        let poll_due = scheduler
            .last_poll_ms
            .get(&spec.site_id)
            .map(|&last| now_ms.saturating_sub(last) >= poll_interval_ms)
            .unwrap_or(true);
        if spec.method.eq_ignore_ascii_case("WS")
            && spec
                .probe_override_url
                .as_deref()
                .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"))
            && scheduler.classify_spec(spec) != cockpit_collector::RouteActivation::WaitingKey
            && !scheduler.circuit_blocks(&spec.site_id, now_ms)
            && poll_due
            && !due_specs.iter().any(|d| d.site_id == spec.site_id)
            && scheduler.limiter.try_acquire(&spec.site_id, now_ms)
                == cockpit_collector::RateLimitDecision::Allowed
        {
            due_specs.push(spec.clone());
        }
    }

    if due_specs.is_empty() {
        let _ = service.recompute_sliding_window_cells(service.now_utc());
        return;
    }

    for spec in &due_specs {
        scheduler.mark_polled(&spec.site_id, now_ms);
    }
    let due_len = due_specs.len();

    let mut stream = stream::iter(due_specs.into_iter().map(|spec| {
        let fetch_sched = Arc::clone(fetch_sched);
        let http = http.clone();
        async move {
            if let Some(payloads) = fred_csv_via_curl(&spec).await {
                return (spec, Ok(payloads));
            }
            let started = std::time::Instant::now();
            let fut = async {
                let mut payloads = fetch_sched.fetch_symbol_bytes(&http, &spec).await?;
                if spec.site_id == "c02_gdelt_v2_bulk" {
                    if let Some((bytes, latency_ms, _)) = payloads.first() {
                        if let Ok(Some((zip_url, zip_bytes))) = fetch_sched
                            .fetch_gdelt_latest_export_zip(&http, bytes)
                            .await
                        {
                            let elapsed = (started.elapsed().as_millis() as u64).max(*latency_ms);
                            payloads = vec![(zip_bytes, elapsed, zip_url)];
                        }
                    }
                }
                Ok::<_, cockpit_collector::CollectorError>(payloads)
            };
            let outcome = match tokio::time::timeout(Duration::from_secs(12), fut).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("timeout 12s".to_string()),
            };
            (spec, outcome)
        }
    }))
    .buffer_unordered(12);

    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    let mut total_ingested = 0u64;
    let has_opendart_key = env_satisfied("DART_API_KEY");

    while let Some((spec, outcome)) = stream.next().await {
        let remaining = scheduler.remaining_tokens_for(&spec.site_id);
        let ts_dt = service.now_utc();
        let ts_iso = ts_dt.to_rfc3339();
        match outcome {
            Ok(payloads) => {
                ok_count += 1;
                let mut combined = IngestionStats::default();
                let mut max_latency = 1u64;
                for (bytes, latency_ms, effective_url) in payloads {
                    max_latency = max_latency.max(latency_ms);
                    let stats = ingest_parsed(service, &spec, &effective_url, &bytes);
                    combined.ingested += stats.ingested;
                    combined.filtered_noise += stats.filtered_noise;
                    combined.deduped += stats.deduped;
                    if let Some(pub_at) = stats.latest_published {
                        if match combined.latest_published.as_ref() {
                            None => true,
                            Some(cur) => pub_at > *cur,
                        } {
                            combined.latest_published = Some(pub_at);
                        }
                    }
                }
                total_ingested += combined.ingested;

                if is_official_opendart(&spec.site_id) {
                    *service.gate_mode.lock().unwrap() = GateMode::Live;
                    service.freshness.lock().unwrap().record_success(ts_dt);
                } else if !has_opendart_key && is_krx_kind_today(&spec.site_id) {
                    service.freshness.lock().unwrap().record_success(ts_dt);
                }

                scheduler
                    .health
                    .record_success(&spec.site_id, max_latency, remaining, &ts_iso);
                scheduler.health.record_ingestion_stats(
                    &spec.site_id,
                    combined.ingested,
                    combined.filtered_noise,
                    combined.deduped,
                    combined.latest_published.as_deref(),
                );
                if let Some(h) = scheduler.health.site_health(&spec.site_id).cloned() {
                    persist_health_one(service, &h);
                }
            }
            Err(err) => {
                err_count += 1;
                scheduler
                    .health
                    .record_failure(&spec.site_id, err, remaining, &ts_iso);
                let (failures, circuit_open) = {
                    let row = scheduler.health.site_health(&spec.site_id);
                    (
                        row.map(|health| health.consecutive_failures).unwrap_or(0),
                        row.is_some_and(|health| {
                            health.circuit_state == cockpit_collector::CircuitState::Open
                        }),
                    )
                };
                let failed_ms = Utc::now().timestamp_millis().max(0) as u64;
                if let Some(stamp) =
                    long_interval_retry_stamp(failed_ms, spec.poll_sec, failures, circuit_open)
                {
                    scheduler.last_poll_ms.insert(spec.site_id.clone(), stamp);
                }
                if let Some(h) = scheduler.health.site_health(&spec.site_id).cloned() {
                    persist_health_one(service, &h);
                }
            }
        }
    }

    // Recompute 30m/15m/5m sliding windows once per round and refresh DART fail-closed gate.
    let _ = service.recompute_sliding_window_cells(service.now_utc());
    let _ = service.recalculate_picks();
    persist_health(service, scheduler);
    tracing::info!(
        due = due_len,
        ok = ok_count,
        err = err_count,
        ingested = total_ingested,
        elapsed_ms = round_started.elapsed().as_millis() as u64,
        "collector round finished"
    );
}

/// `c01_fred_csv` only. Akamai answers the GET and then renegotiates TLS.
/// rustls never completes that step, so the shared reqwest client times out
/// and the Chrome UA fallback tarpits. Windows curl uses schannel, which
/// renegotiates, and the spec UA is kept (a browser UA is not sent).
async fn fred_csv_via_curl(spec: &ConnectorSpec) -> Option<Vec<(Vec<u8>, u64, String)>> {
    if spec.site_id != "c01_fred_csv" {
        return None;
    }
    let url = spec.url.clone();
    let user_agent = spec
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| "radial-cockpit/0.1 (macro heatmap collector)".to_string());
    let effective_url = url.clone();
    let fetched = tokio::task::spawn_blocking(move || curl_http1_get(&url, &user_agent))
        .await
        .ok()
        .flatten()?;
    Some(vec![(fetched.0, fetched.1, effective_url)])
}

/// GET through `curl.exe --http1.1`. `None` when curl is missing or the
/// status is not successful, so the caller can keep the reqwest path.
fn curl_http1_get(url: &str, user_agent: &str) -> Option<(Vec<u8>, u64)> {
    let started = std::time::Instant::now();
    let mut command = std::process::Command::new("curl.exe");
    // Hide the transient console the windows subsystem GUI would otherwise flash.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .arg("--http1.1")
        .arg("--silent")
        .arg("--show-error")
        .arg("--fail")
        .arg("--max-time")
        .arg("15")
        .arg("--user-agent")
        .arg(user_agent)
        .arg(url)
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    Some((output.stdout, elapsed_ms.max(1)))
}

/// Poll stamp for a long-interval route after a failure that has not opened
/// the circuit. The next due check lands about 60s later instead of the full
/// `poll_sec` (30 minutes for `c01_fred_csv`).
fn long_interval_retry_stamp(
    now_ms: u64,
    poll_sec: f64,
    consecutive_failures: u32,
    circuit_open: bool,
) -> Option<u64> {
    if circuit_open || poll_sec <= 60.0 || consecutive_failures == 0 || consecutive_failures >= 3 {
        return None;
    }
    let poll_ms = (poll_sec * 1000.0) as u64;
    let backoff_ms = 60_000u64.min(poll_ms);
    Some(now_ms.saturating_add(backoff_ms).saturating_sub(poll_ms))
}

/// Parses fetched bytes, computes real `age_minutes`, gates/scores signals,
/// persists raw items + evidence signals, and records sliding-window events
/// for `C01..C09` cells.
fn ingest_parsed(
    service: &Arc<CockpitService>,
    spec: &ConnectorSpec,
    effective_url: &str,
    bytes: &[u8],
) -> IngestionStats {
    let mut stats = IngestionStats::default();
    let signals = match cockpit_parsers::parse_payload(&spec.site_id, effective_url, bytes) {
        Ok(signals) => signals,
        Err(_) => return stats,
    };
    if signals.is_empty() {
        return stats;
    }

    let catalog = cockpit_core::Catalog::default_embedded();
    let now = service.now_utc();
    let now_ms = now.timestamp_millis().max(0) as u64;
    let now_iso = now.to_rfc3339();
    let route_tier_label = CockpitService::route_tier_str(spec.route_tier).to_string();
    let default_set: HashSet<&str> = spec.default_cells.iter().map(String::as_str).collect();
    let mut touched_events = false;

    for sig in signals.iter().take(40) {
        if cockpit_parsers::is_noise_headline(&sig.title)
            || service.lexicon.evaluate(&sig.title).blocked
        {
            stats.filtered_noise += 1;
            continue;
        }

        let item_url = if sig.url.trim().is_empty() {
            effective_url
        } else {
            sig.url.trim()
        };
        let reg = match service
            .dedup
            .lock()
            .unwrap()
            .register(&sig.title, item_url, now_ms)
        {
            Ok(reg) => reg,
            Err(_) => continue,
        };
        if !reg.is_new_event && reg.independent_sources == 1 {
            stats.deduped += 1;
            continue;
        }

        let mut cell_strs: Vec<String> = Vec::new();
        let matched = catalog.match_cells_for_text(&spec.default_cells, &sig.title);
        let matched_non_default = matched.iter().any(|c| !default_set.contains(c.as_str()));
        for c in matched {
            if !cell_strs.contains(&c) {
                cell_strs.push(c);
            }
        }
        for hint in &sig.ticker_hints {
            if let Some(meta) = catalog.lookup_ticker(hint) {
                let extra = if sig.polarity_hint < -0.15 {
                    &meta.risk_cells
                } else {
                    &meta.bullish_cells
                };
                for c in extra {
                    if !cell_strs.contains(c) {
                        cell_strs.push(c.clone());
                    }
                }
            }
        }

        let valid_cells: Vec<(String, CellId)> = cell_strs
            .into_iter()
            .filter_map(|s| s.parse::<CellId>().ok().map(|id| (s, id)))
            .collect();
        let valid_cell_strs: Vec<String> = valid_cells.iter().map(|(s, _)| s.clone()).collect();

        let sig_polarity = if sig.polarity_hint.abs() > f64::EPSILON {
            sig.polarity_hint.clamp(-1.0, 1.0)
        } else if let Some((first_str, _)) = valid_cells.first() {
            catalog
                .estimate_polarity(first_str, &sig.title)
                .clamp(-1.0, 1.0)
        } else {
            0.0
        };

        let distinct_windows: HashSet<u8> = valid_cells.iter().map(|(_, id)| id.row()).collect();
        let k_count = (distinct_windows.len() as u32).max(1);
        let age_minutes = compute_age_minutes(&sig.published_at, now);
        let assessment = evaluate_signal_quality(&SignalQualityInput {
            route_tier: route_tier_label.clone(),
            trust_weight: spec.trust_weight,
            age_minutes,
            independent_sources_u: reg.independent_sources.max(1),
            cross_window_k: k_count,
            lexicon_blocked: false,
            is_noise: false,
            entity_matched: !sig.ticker_hints.is_empty() || matched_non_default,
        });
        if assessment.grade == QualityGrade::Reject {
            continue;
        }

        let builder = RawItemBuilder::new(&spec.site_id, &spec.category);
        let Ok(item) = builder.build(
            &sig.title,
            item_url,
            &sig.published_at,
            sig.payload_json.clone(),
        ) else {
            continue;
        };

        let signal_row = RawItemSignalRow {
            item_hash: item.id.clone(),
            site_id: spec.site_id.clone(),
            category: spec.category.clone(),
            route_tier: route_tier_label.clone(),
            title: sig.title.clone(),
            url: item.url.clone(),
            published_at: item.published_at.clone(),
            cell_ids_json: serde_json::to_string(&valid_cell_strs)
                .unwrap_or_else(|_| "[]".to_string()),
            ticker_hints_json: serde_json::to_string(&sig.ticker_hints)
                .unwrap_or_else(|_| "[]".to_string()),
            polarity: sig_polarity,
            trust_weight: spec.trust_weight,
            quality_score: assessment.score as i64,
            quality_grade: assessment.grade.as_str().to_string(),
            cluster_u: reg.independent_sources as i64,
            ingested_at: now_iso.clone(),
        };

        {
            let db = service.db.lock().unwrap();
            let _ = db.upsert_raw_item(&item);
            let _ = db.upsert_raw_item_signal(&signal_row);
        }

        stats.ingested += 1;
        if !item.published_at.is_empty()
            && stats
                .latest_published
                .as_ref()
                .map(|cur| item.published_at > *cur)
                .unwrap_or(true)
        {
            stats.latest_published = Some(item.published_at.clone());
        }

        let source_key = normalize_domain(item_url).unwrap_or_else(|| spec.site_id.clone());
        let mut events_map = service.cell_window_events.lock().unwrap();
        for (_, cid) in valid_cells {
            if cid.row() > 9 {
                continue;
            }
            events_map.entry(cid).or_default().push(CellWindowEvent {
                seen_at: now,
                source_key: source_key.clone(),
                category: spec.category.clone(),
                polarity: sig_polarity,
                weight: spec.trust_weight.max(0.2),
                cluster_u: reg.independent_sources.max(1),
            });
            touched_events = true;
        }
    }

    if touched_events {
        let _ = service.recompute_sliding_window_cells(now);
    }

    stats
}

/// Persists a single connector runtime health entry into the DB.
///
/// Returns the row that was written so the collector round can publish one
/// cache snapshot. Callers that persist a single site do not publish.
fn persist_health_one(
    service: &Arc<CockpitService>,
    h: &cockpit_collector::ConnectorRuntimeHealth,
) -> cockpit_core::ConnectorHealthRow {
    let now_iso = service.now_utc().to_rfc3339();
    let (_, dart_fresh) = service.dart_state();
    let existing = service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .ok()
        .and_then(|rows| rows.into_iter().find(|r| r.site_id == h.site_id))
        .unwrap_or_default();
    let is_dart_family = h.site_id.starts_with("c09_opendart")
        || h.site_id == "c09_krx_kind_today"
        || h.site_id == "c08_opendart_financials";
    let row = cockpit_core::ConnectorHealthRow {
        site_id: h.site_id.clone(),
        category: h.category.clone(),
        route_tier: CockpitService::route_tier_str(h.route_tier).to_string(),
        feasibility: CockpitService::feasibility_str(h.feasibility).to_string(),
        circuit_state: circuit_state_name(h.circuit_state).to_string(),
        consecutive_failures: h.consecutive_failures as i64,
        last_success_at: h.last_success_at.clone(),
        last_failure_at: h.last_failure_at.clone(),
        last_latency_ms: h.last_latency_ms.map(|ms| ms as i64),
        tokens_available: h.tokens_available,
        bucket_per_min: h.bucket_per_min,
        key_configured: h.key_configured as i64,
        fallback_site_id: existing.fallback_site_id,
        dart_last_ok_at: if is_dart_family {
            h.last_success_at.clone().or(existing.dart_last_ok_at)
        } else {
            existing.dart_last_ok_at
        },
        dart_fail_closed: if is_dart_family {
            (!dart_fresh) as i64
        } else {
            existing.dart_fail_closed
        },
        updated_at: now_iso,
    };
    let _ = service.db.lock().unwrap().upsert_connector_health(&row);
    row
}

/// Persists scheduler health into the DB and publishes one cache snapshot.
fn persist_health(service: &Arc<CockpitService>, scheduler: &CollectorScheduler) {
    let rows: Vec<cockpit_core::ConnectorHealthRow> = scheduler
        .health
        .all()
        .iter()
        .map(|health| persist_health_one(service, health))
        .collect();
    service.update_connector_health_cache(rows);
}

/// Circuit state DB string.
fn circuit_state_name(state: cockpit_collector::CircuitState) -> &'static str {
    match state {
        cockpit_collector::CircuitState::Closed => "CLOSED",
        cockpit_collector::CircuitState::Open => "OPEN",
        cockpit_collector::CircuitState::HalfOpen => "HALF_OPEN",
    }
}

/// Hourly situation loop: runs an initial snapshot 12s after startup, then
/// evaluates 1-hour market regime transitions every 3600s.
pub fn spawn_hourly_situation_loop(state: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        let _ = state.service.run_hourly_situation_check();
        let mut ticker = tokio::time::interval(Duration::from_secs(3600));
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let _ = state.service.run_hourly_situation_check();
        }
    });
}

/// Polls live Toss OpenAPI quotes + C10 evaluation when `TOSS_CLIENT_ID` and
/// `TOSS_CLIENT_SECRET` are set. Returns `false` if Toss polling failed so the
/// caller can fall back cleanly to public KRX quotes.
async fn poll_toss_live_round(
    service: &Arc<CockpitService>,
    toss: &TossReadOnlyRestClient,
    quote_client: &PublicQuoteClient,
    all_tickers: &[String],
    refresh_atr: bool,
) -> bool {
    let quotes = match toss.fetch_multi_quotes_readonly(all_tickers).await {
        Ok(q) if !q.is_empty() => q,
        Ok(_) => {
            service.record_toss_quote_round_failure(None);
            return false;
        }
        Err(err) => {
            service.record_toss_quote_round_failure(Some(&err));
            return false;
        }
    };
    {
        let mut prices = service.prices.lock().unwrap();
        let mut q_snaps = service.quote_snapshots.lock().unwrap();
        for (ticker, price) in &quotes {
            if price.is_finite() && *price > 0.0 {
                prices.insert(ticker.clone(), *price);
                if let Some(existing) = q_snaps.get_mut(ticker) {
                    existing.last_price = *price;
                    if let Some(pct) = existing.atr_14_pct {
                        existing.atr_14 = Some(*price * pct);
                    }
                }
            }
        }
    }
    if refresh_atr {
        refresh_public_atr_only(service, quote_client, all_tickers).await;
    }

    // Evaluate live C10 orderbook/investor/program/warning signals for focus/top tickers.
    let mut target_tickers: Vec<String> = Vec::new();
    if let Some(focus) = service.focus_ticker.lock().unwrap().clone() {
        target_tickers.push(focus);
    }
    for p in service.picks_json_value() {
        if let Some(t) = p.get("ticker").and_then(|v| v.as_str()) {
            if !target_tickers.iter().any(|x| x == t) {
                target_tickers.push(t.to_string());
            }
        }
    }
    for fallback in ["005930", "000660", "015760"] {
        if target_tickers.len() >= 5 {
            break;
        }
        if !target_tickers.iter().any(|x| x == fallback) {
            target_tickers.push(fallback.to_string());
        }
    }
    target_tickers.truncate(5);

    let evaluator = C10CellEvaluator::new();
    let mut updated = false;
    let mut attempted = false;
    let mut orderbook_ok = true;
    let mut investor_ok = true;
    let mut program_ok = true;
    let mut warnings_ok = true;
    let mut short_ok = true;
    for ticker in &target_tickers {
        let last_price = quotes.get(ticker).copied().unwrap_or(0.0);
        if last_price <= 0.0 {
            continue;
        }
        attempted = true;
        let orderbook = match toss.get_orderbook(ticker).await {
            Ok(book) => Some(book),
            Err(_) => {
                orderbook_ok = false;
                None
            }
        };
        let investor_recs = match toss.get_investor_trading(ticker, Some(3)).await {
            Ok(page) => page.records,
            Err(_) => {
                investor_ok = false;
                Vec::new()
            }
        };
        let foreigner_net_buy = investor_recs
            .first()
            .and_then(|r| r.foreigner.net_buy_volume.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let institution_streak = investor_recs
            .iter()
            .take_while(|r| {
                r.institution
                    .net_buy_volume
                    .trim()
                    .parse::<i64>()
                    .unwrap_or(0)
                    > 0
            })
            .count() as u32;
        let program_net_buy = match toss.get_program_trades(ticker, Some(1)).await {
            Ok(page) => page
                .records
                .into_iter()
                .next()
                .and_then(|r| r.arbitrage.net_buy_volume.trim().parse::<i64>().ok())
                .unwrap_or(0),
            Err(_) => {
                program_ok = false;
                0
            }
        };
        let warnings: Vec<String> = match toss.get_stock_warnings(ticker).await {
            Ok(rows) => rows.into_iter().map(|w| w.warning_type).collect(),
            Err(_) => {
                warnings_ok = false;
                Vec::new()
            }
        };
        let short_rate_pct = match toss.get_short_selling(ticker, Some(1)).await {
            Ok(page) => page
                .records
                .into_iter()
                .next()
                .and_then(|r| r.short_selling_volume_rate)
                .and_then(|s| s.trim().parse::<f64>().ok()),
            Err(_) => {
                short_ok = false;
                None
            }
        };

        let signals = evaluator.evaluate_live(LiveMarketInputs {
            orderbook,
            foreigner_net_buy,
            institution_streak,
            program_net_buy,
            volume_ratio: 1.0,
            last_price,
            vwap: last_price,
            warnings,
            short_rate_pct,
        });
        let inputs = signals.attention_inputs();
        if let Some(entry) = service.ticker_entries.iter().find(|t| t.ticker == *ticker) {
            let mut heatmap = service.heatmap.lock().unwrap();
            for cell in entry.bullish_cells.iter().chain(entry.risk_cells.iter()) {
                let Ok(id) = cell.parse::<CellId>() else {
                    continue;
                };
                if id.row() != 10 {
                    continue;
                }
                let per_cell = signals.is_active(&id);
                let scaled = cockpit_core::AttentionInputs {
                    independent_sources: if per_cell {
                        inputs.independent_sources
                    } else {
                        0
                    },
                    categories: if per_cell { inputs.categories } else { 0 },
                    velocity_5m: if per_cell { inputs.velocity_5m } else { 0 },
                    polarity: if per_cell { inputs.polarity } else { 0.0 },
                };
                heatmap.update_cell(id, scaled);
                updated = true;
            }
        }
    }

    if updated {
        let _ = service.persist_heatmap_dirty();
    }
    let mut flow_ok = BTreeSet::new();
    if attempted && orderbook_ok {
        flow_ok.insert("C10-06".to_string());
    }
    if attempted && investor_ok {
        flow_ok.insert("C10-03".to_string());
        flow_ok.insert("C10-04".to_string());
    }
    if attempted && program_ok {
        flow_ok.insert("C10-05".to_string());
    }
    if attempted && warnings_ok && short_ok {
        flow_ok.insert("C10-10".to_string());
    }
    service.record_toss_quote_round_success(flow_ok);
    *service.market_data_mode.lock().unwrap() = "LIVE_TOSS".to_string();
    let _ = service.recalculate_picks();
    true
}

/// Toss / Public KRX / Normal-Shadow C10 loop:
/// - When `TOSS_CLIENT_ID` + `TOSS_CLIENT_SECRET` are set, runs live read-only
///   Toss REST + `C10CellEvaluator::evaluate_live` (`LIVE_TOSS`), falling back to
///   `PublicQuoteClient` (`PUBLIC_KRX`) on errors.
/// - When keys are unset (`WAITING_KEY`), immediately fetches KOSPI public
///   quotes & 14d ATR% (`PUBLIC_KRX`), refreshes every 60s, and runs only the
///   `"normal"` C10 shadow tick every 15s (never re-injecting shock scenarios).
pub fn spawn_toss_loop(state: AppState) {
    tokio::spawn(async move {
        let quote_client = PublicQuoteClient::new();
        let all_tickers: Vec<String> = state
            .service
            .ticker_entries
            .iter()
            .map(|t| t.ticker.clone())
            .collect();

        run_toss_round(&state, &quote_client, &all_tickers, true).await;

        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.tick().await;
        let mut tick_count: u64 = 0;
        loop {
            ticker.tick().await;
            tick_count = tick_count.wrapping_add(1);
            let refresh_60s = tick_count % 4 == 0;
            run_toss_round(&state, &quote_client, &all_tickers, refresh_60s).await;
        }
    });
}

/// One quote round. Re-reads the Toss client so a credential swap is visible.
async fn run_toss_round(
    state: &AppState,
    quote_client: &PublicQuoteClient,
    all_tickers: &[String],
    refresh_public: bool,
) {
    let _round = state.service.toss_round_gate.lock().await;
    state.service.discover_account_seq_if_missing().await;
    if let Some(client) = state.service.current_toss_rest() {
        if !poll_toss_live_round(
            &state.service,
            &client,
            quote_client,
            all_tickers,
            refresh_public,
        )
        .await
        {
            if refresh_public {
                refresh_public_krx_quotes(&state.service, quote_client, all_tickers).await;
            }
            let _ = state.service.run_shadow_tick(&["normal"]);
        }
    } else if refresh_public {
        refresh_public_krx_quotes(&state.service, quote_client, all_tickers).await;
        let _ = state.service.run_shadow_tick(&["normal"]);
    } else {
        let _ = state.service.run_shadow_tick(&["normal"]);
    }
    let _ = state.service.refresh_account_cache().await;
}

/// OpenBot folder hot-reload watcher + KST 15:10/15:20/15:35 lifecycle loop.
pub fn spawn_openbot_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        loop {
            ticker.tick().await;
            let _ = state.service.reload_openbot_briefings();
            let _ = state.service.sync_pick_lifecycle();
            if state.service.kst_phase_name() == "scored" {
                let _ = state.service.run_eod_scoring();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::long_interval_retry_stamp;

    #[test]
    fn long_interval_failure_retries_after_one_minute_until_the_circuit_opens() {
        let now = 10_000_000u64;
        let poll_sec = 1800.0;
        let poll_ms = 1_800_000u64;
        let stamp = long_interval_retry_stamp(now, poll_sec, 1, false).unwrap();
        assert!((now + 59_000).saturating_sub(stamp) < poll_ms);
        assert!((now + 60_000).saturating_sub(stamp) >= poll_ms);
        assert!(long_interval_retry_stamp(now, poll_sec, 2, false).is_some());
        assert!(long_interval_retry_stamp(now, poll_sec, 3, false).is_none());
        assert!(long_interval_retry_stamp(now, poll_sec, 1, true).is_none());
        assert!(long_interval_retry_stamp(now, 60.0, 1, false).is_none());
        assert!(long_interval_retry_stamp(now, 30.0, 1, false).is_none());
    }
}
