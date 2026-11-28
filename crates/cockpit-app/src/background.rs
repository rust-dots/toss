//! Background loops: live no-key collector with sliding-window decay and
//! real DART 60s freshness gate, Toss/Public-KRX/Shadow C10 loop, OpenBot
//! folder hot-reload watcher, 1H hourly situation check, and EOD lifecycle.
//!
//! All loops are advisory-only data pumps: they collect, parse, gate and
//! mark cells dirty. Nothing here touches an order surface.

use std::collections::HashSet;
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
use cockpit_toss::cells::{C10CellEvaluator, LiveMarketInputs};
use cockpit_toss::public_quotes::PublicQuoteClient;
use cockpit_toss::rest::{TossReadOnlyRestClient, DEFAULT_BASE_URL};
use cockpit_toss::token::TossCredentials;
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

/// Fetches public KRX quotes and 14-day ATR% via `PublicQuoteClient`, updates
/// `service.prices` and `service.atr_pcts`, sets `market_data_mode = "PUBLIC_KRX"`,
/// and recalculates picks.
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
        for (ticker, snap) in quotes {
            if snap.last_price.is_finite() && snap.last_price > 0.0 {
                prices.insert(ticker.clone(), snap.last_price);
            }
            if snap.atr_14_pct.is_finite() && snap.atr_14_pct > 0.0 {
                atrs.insert(ticker, snap.atr_14_pct);
            }
        }
    }
    *service.market_data_mode.lock().unwrap() = "PUBLIC_KRX".to_string();
    let _ = service.recalculate_picks();
    count
}

/// Refreshes only `service.atr_pcts` from `PublicQuoteClient` without altering
/// `LIVE_TOSS` prices or `market_data_mode`.
async fn refresh_public_atr_only(
    service: &Arc<CockpitService>,
    client: &PublicQuoteClient,
    tickers: &[String],
) {
    let quotes = client.fetch_quotes(tickers).await;
    if quotes.is_empty() {
        return;
    }
    let mut atrs = service.atr_pcts.lock().unwrap();
    for (ticker, snap) in quotes {
        if snap.atr_14_pct.is_finite() && snap.atr_14_pct > 0.0 {
            atrs.insert(ticker, snap.atr_14_pct);
        }
    }
}

/// Live no-key collection loop: executes an immediate initial pass, then every
/// 20s polls `due_specs`, parses signals through quality/dedup/lexicon gates,
/// updates sliding-window `C01..C09` cells, enforces DART 60s freshness and
/// persists connector health.
pub fn spawn_collector_loop(state: AppState) {
    tokio::spawn(async move {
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
fn persist_health_one(
    service: &Arc<CockpitService>,
    h: &cockpit_collector::ConnectorRuntimeHealth,
) {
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
}

/// Persists scheduler health into the DB (40 rows).
fn persist_health(service: &Arc<CockpitService>, scheduler: &CollectorScheduler) {
    for h in scheduler.health.all() {
        persist_health_one(service, &h);
    }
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
        _ => return false,
    };
    {
        let mut prices = service.prices.lock().unwrap();
        for (ticker, price) in &quotes {
            if price.is_finite() && *price > 0.0 {
                prices.insert(ticker.clone(), *price);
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
    for fallback in ["005930", "000660", "069500"] {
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
    for ticker in &target_tickers {
        let last_price = quotes.get(ticker).copied().unwrap_or(0.0);
        if last_price <= 0.0 {
            continue;
        }
        let orderbook = toss.get_orderbook(ticker).await.ok();
        let investor_recs = toss
            .get_investor_trading(ticker, Some(3))
            .await
            .ok()
            .map(|p| p.records)
            .unwrap_or_default();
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
        let program_net_buy = toss
            .get_program_trades(ticker, Some(1))
            .await
            .ok()
            .and_then(|p| p.records.into_iter().next())
            .and_then(|r| r.arbitrage.net_buy_volume.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let warnings: Vec<String> = toss
            .get_stock_warnings(ticker)
            .await
            .ok()
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.warning_type)
            .collect();
        let short_rate_pct = toss
            .get_short_selling(ticker, Some(1))
            .await
            .ok()
            .and_then(|p| p.records.into_iter().next())
            .and_then(|r| r.short_selling_volume_rate)
            .and_then(|s| s.trim().parse::<f64>().ok());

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
    *service.market_data_mode.lock().unwrap() = "LIVE_TOSS".to_string();
    let _ = service.recalculate_picks();
    true
}

/// Toss / Public KRX / Normal-Shadow C10 loop:
/// - When `TOSS_CLIENT_ID` + `TOSS_CLIENT_SECRET` are set, runs live read-only
///   Toss REST + `C10CellEvaluator::evaluate_live` (`LIVE_TOSS`), falling back to
///   `PublicQuoteClient` (`PUBLIC_KRX`) on errors.
/// - When keys are unset (`WAITING_KEY`), immediately fetches all 41 KRX public
///   quotes & 14d ATR% (`PUBLIC_KRX`), refreshes every 60s, and runs only the
///   `"normal"` C10 shadow tick every 15s (never re-injecting shock scenarios).
pub fn spawn_toss_loop(state: AppState) {
    tokio::spawn(async move {
        let creds = TossCredentials::from_env();
        let toss_client = creds.map(|c| TossReadOnlyRestClient::new(DEFAULT_BASE_URL, c, false));
        let quote_client = PublicQuoteClient::new();
        let all_tickers: Vec<String> = state
            .service
            .ticker_entries
            .iter()
            .map(|t| t.ticker.clone())
            .collect();

        // Immediate initial quote fetch + C10 pass on boot.
        if let Some(ref client) = toss_client {
            if !poll_toss_live_round(&state.service, client, &quote_client, &all_tickers, true)
                .await
            {
                refresh_public_krx_quotes(&state.service, &quote_client, &all_tickers).await;
                let _ = state.service.run_shadow_tick(&["normal"]);
            }
        } else {
            refresh_public_krx_quotes(&state.service, &quote_client, &all_tickers).await;
            let _ = state.service.run_shadow_tick(&["normal"]);
        }

        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.tick().await;
        let mut tick_count: u64 = 0;
        loop {
            ticker.tick().await;
            tick_count = tick_count.wrapping_add(1);
            let refresh_60s = tick_count % 4 == 0;
            if let Some(ref client) = toss_client {
                if !poll_toss_live_round(
                    &state.service,
                    client,
                    &quote_client,
                    &all_tickers,
                    refresh_60s,
                )
                .await
                {
                    if refresh_60s {
                        refresh_public_krx_quotes(&state.service, &quote_client, &all_tickers)
                            .await;
                    }
                    let _ = state.service.run_shadow_tick(&["normal"]);
                }
            } else {
                if refresh_60s {
                    refresh_public_krx_quotes(&state.service, &quote_client, &all_tickers).await;
                }
                let _ = state.service.run_shadow_tick(&["normal"]);
            }
        }
    });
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
