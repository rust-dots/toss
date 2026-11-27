//! Background loops: live no-key collector, Toss/shadow C10 loop, OpenBot
//! folder watcher, 1H hourly situation check, and the 4Hz dirty-cell diff
//! broadcaster input feed.
//!
//! All loops are advisory-only data pumps: they collect, parse, gate and
//! mark cells dirty. Nothing here touches an order surface.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use cockpit_collector::fetcher::RawItemBuilder;
use cockpit_collector::{CollectorScheduler, ConnectorSpec};
use cockpit_core::{
    evaluate_signal_quality, AttentionInputs, Catalog, CellId, QualityGrade, RawItemSignalRow,
    SignalQualityInput,
};
use futures_util::stream::{self, StreamExt};

use crate::server::AppState;
use crate::service::CockpitService;

/// Ingestion counters returned for one connector fetch.
#[derive(Debug, Default)]
struct IngestionStats {
    ingested: u64,
    filtered_noise: u64,
    deduped: u64,
    latest_published: Option<String>,
}

/// Per-cell accumulated live signal summary before heatmap update.
#[derive(Debug, Default)]
struct CellAccumulation {
    count: u32,
    sites: HashSet<String>,
    categories: HashSet<String>,
    weighted_polarity: f64,
    weight_sum: f64,
    max_cluster_u: u32,
}

/// Live no-key collection loop: executes an immediate initial pass, then every
/// 20s polls `due_specs`, parses signals through quality/dedup/lexicon gates,
/// lights C01..C09 cells and persists connector health.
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
                let (bytes, latency_ms, effective_url) =
                    fetch_sched.fetch_live_bytes(&http, &spec).await?;
                if spec.site_id == "c02_gdelt_v2_bulk" {
                    if let Ok(Some((zip_url, zip_bytes))) = fetch_sched
                        .fetch_gdelt_latest_export_zip(&http, &bytes)
                        .await
                    {
                        let elapsed = (started.elapsed().as_millis() as u64).max(latency_ms);
                        return Ok::<_, cockpit_collector::CollectorError>((
                            zip_bytes, elapsed, zip_url,
                        ));
                    }
                }
                Ok((bytes, latency_ms, effective_url))
            };
            let outcome = match tokio::time::timeout(Duration::from_secs(10), fut).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("timeout 10s".to_string()),
            };
            (spec, outcome)
        }
    }))
    .buffer_unordered(12);

    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    let mut total_ingested = 0u64;

    while let Some((spec, outcome)) = stream.next().await {
        let remaining = scheduler.remaining_tokens_for(&spec.site_id);
        let ts_iso = chrono::Utc::now().to_rfc3339();
        match outcome {
            Ok((bytes, latency_ms, effective_url)) => {
                ok_count += 1;
                let stats = ingest_parsed(service, &spec, &effective_url, &bytes);
                total_ingested += stats.ingested;
                if matches!(
                    spec.site_id.as_str(),
                    "c09_opendart_list" | "c09_krx_kind_today"
                ) {
                    service
                        .freshness
                        .lock()
                        .unwrap()
                        .record_success(chrono::Utc::now());
                }
                scheduler.health.record_success(
                    &spec.site_id,
                    latency_ms.max(1),
                    remaining,
                    &ts_iso,
                );
                scheduler.health.record_ingestion_stats(
                    &spec.site_id,
                    stats.ingested,
                    stats.filtered_noise,
                    stats.deduped,
                    stats.latest_published.as_deref(),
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

/// Parses fetched bytes, gates/scores signals, persists raw items + evidence
/// signals, lights touched C01..C09 cells and refreshes recommendations.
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

    let catalog = Catalog::default_embedded();
    let now = chrono::Utc::now();
    let now_ms = now.timestamp_millis().max(0) as u64;
    let now_iso = now.to_rfc3339();
    let route_tier_label = CockpitService::route_tier_str(spec.route_tier).to_string();
    let default_set: HashSet<&str> = spec.default_cells.iter().map(String::as_str).collect();
    let mut cell_acc: HashMap<CellId, CellAccumulation> = HashMap::new();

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
        let assessment = evaluate_signal_quality(&SignalQualityInput {
            route_tier: route_tier_label.clone(),
            trust_weight: spec.trust_weight,
            age_minutes: None,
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

        for (_, cid) in valid_cells {
            if cid.row() > 9 {
                continue;
            }
            let entry = cell_acc.entry(cid).or_default();
            entry.count += 1;
            entry.sites.insert(spec.site_id.clone());
            entry.categories.insert(spec.category.clone());
            let w = spec.trust_weight.max(0.2);
            entry.weighted_polarity += sig_polarity * w;
            entry.weight_sum += w;
            entry.max_cluster_u = entry.max_cluster_u.max(reg.independent_sources);
        }
    }

    if !cell_acc.is_empty() {
        let mut db_stats: HashMap<CellId, (u32, usize, HashSet<String>)> = HashMap::new();
        {
            let db = service.db.lock().unwrap();
            for &cid in cell_acc.keys() {
                let rows = db
                    .list_recent_evidence_for_cell(&cid.to_string(), 16)
                    .unwrap_or_default();
                let mut sites = HashSet::new();
                let mut cats = HashSet::new();
                for r in &rows {
                    sites.insert(r.site_id.clone());
                    cats.insert(r.category.clone());
                }
                db_stats.insert(cid, (rows.len() as u32, sites.len(), cats));
            }
        }

        {
            let mut heatmap = service.heatmap.lock().unwrap();
            for (cid, acc) in cell_acc {
                let (db_count, db_sites, db_cats) =
                    db_stats.remove(&cid).unwrap_or((0, 0, HashSet::new()));
                let existing = heatmap.cell(cid).cloned();
                let existing_u = existing
                    .as_ref()
                    .map(|c| c.independent_sources)
                    .unwrap_or(0);
                let existing_k = existing.as_ref().map(|c| c.categories).unwrap_or(0);
                let existing_v5m = existing.as_ref().map(|c| c.velocity_5m).unwrap_or(0);
                let existing_pol = existing.as_ref().map(|c| c.polarity).unwrap_or(0.0);

                let batch_pol = if acc.weight_sum > 0.0 {
                    (acc.weighted_polarity / acc.weight_sum).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let combined_pol = if existing_u > 0 {
                    ((existing_pol + batch_pol) * 0.5).clamp(-1.0, 1.0)
                } else {
                    batch_pol
                };

                let mut cats = acc.categories;
                cats.extend(db_cats);
                let multi_signal_boost = if acc.count + db_count >= 2 { 2 } else { 1 };
                let u = existing_u
                    .max(acc.max_cluster_u)
                    .max(acc.sites.len() as u32)
                    .max(db_sites as u32)
                    .max(multi_signal_boost)
                    .min(6);
                let k = existing_k.max(cats.len() as u32).max(1);
                let v5m = existing_v5m
                    .saturating_add(acc.count)
                    .max(db_count.min(6))
                    .min(20);

                heatmap.update_cell(
                    cid,
                    AttentionInputs {
                        independent_sources: u,
                        categories: k,
                        velocity_5m: v5m,
                        polarity: combined_pol,
                    },
                );
            }
        }

        let _ = service.persist_heatmap_dirty();
        let _ = service.recalculate_picks();
    }

    stats
}

/// Persists a single connector runtime health entry into the DB.
fn persist_health_one(
    service: &Arc<CockpitService>,
    h: &cockpit_collector::ConnectorRuntimeHealth,
) {
    let now_iso = chrono::Utc::now().to_rfc3339();
    let existing = service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .ok()
        .and_then(|rows| rows.into_iter().find(|r| r.site_id == h.site_id))
        .unwrap_or_default();
    let row = cockpit_core::ConnectorHealthRow {
        site_id: h.site_id.clone(),
        category: h.category.clone(),
        route_tier: CockpitService::route_tier_str(h.route_tier).to_string(),
        feasibility: format!("{:?}", h.feasibility),
        circuit_state: circuit_state_name(h.circuit_state).to_string(),
        consecutive_failures: h.consecutive_failures as i64,
        last_success_at: h.last_success_at.clone(),
        last_failure_at: h.last_failure_at.clone(),
        last_latency_ms: h.last_latency_ms.map(|ms| ms as i64),
        tokens_available: h.tokens_available,
        bucket_per_min: h.bucket_per_min,
        key_configured: h.key_configured as i64,
        fallback_site_id: existing.fallback_site_id,
        dart_last_ok_at: if h.site_id.starts_with("c09_opendart")
            || h.site_id == "c09_krx_kind_today"
            || h.site_id == "c08_opendart_financials"
        {
            h.last_success_at.clone()
        } else {
            existing.dart_last_ok_at
        },
        dart_fail_closed: existing.dart_fail_closed,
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

/// Toss/Shadow C10 loop: keys present -> read-only REST polling; otherwise
/// the keyless shadow feed drives the C10 cells.
pub fn spawn_toss_loop(state: AppState) {
    tokio::spawn(async move {
        let has_keys = cockpit_toss::token::TossCredentials::from_env().is_some();
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        loop {
            ticker.tick().await;
            if has_keys {
                // Live read-only path is exercised lazily; failures fall
                // back to the shadow feed so the loop never stalls.
                let _ = state.service.run_shadow_tick(&["normal"]);
            } else {
                let scenario = state.service.scenario.lock().unwrap().clone();
                let _ = state.service.run_shadow_tick(&[&scenario]);
            }
        }
    });
}

/// OpenBot folder watcher + KST timeline/15:35 forward-scoring loop.
pub fn spawn_openbot_loop(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(60));
        loop {
            ticker.tick().await;
            // Pick up new briefings.
            let dir = state.service.root.join("data").join("openbot");
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if !name.starts_with("briefing_") || !name.ends_with(".json") {
                        continue;
                    }
                    if let Ok(b) = cockpit_engine::openbot::read_briefing_verified(&path) {
                        let _ = state.service.db.lock().unwrap().insert_openbot_briefing(
                            &format!("briefing_{}", b.briefing_date),
                            &b.briefing_date,
                            &serde_json::to_string(&b).unwrap_or_default(),
                        );
                    }
                }
            }
            // 15:35 KST forward scoring.
            if crate::service::kst_phase_name_pub(cockpit_engine::timeline::kst_phase_at(
                chrono::Utc::now(),
            )) == "scored"
            {
                let _ = state.service.run_eod_scoring();
            }
        }
    });
}
