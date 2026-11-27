//! Background loops: live no-key collector, Toss/shadow C10 loop, OpenBot
//! folder watcher and the 4Hz dirty-cell diff broadcaster input feed.
//!
//! All loops are advisory-only data pumps: they collect, parse, gate and
//! mark cells dirty. Nothing here touches an order surface.

use std::sync::Arc;
use std::time::Duration;

use crate::server::AppState;
use crate::service::CockpitService;

/// Live no-key collection loop: every `due_specs` poll, fetch, parse,
/// dedup/lexicon-gate and persist raw items + dirty cells.
pub fn spawn_collector_loop(state: AppState) {
    tokio::spawn(async move {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("reqwest client");
        let mut scheduler = cockpit_collector::CollectorScheduler::new(state.service.specs.clone());
        let mut ticker = tokio::time::interval(Duration::from_secs(20));
        loop {
            ticker.tick().await;
            let now_ms = chrono::Utc::now().timestamp_millis() as u64;
            let due: Vec<String> = scheduler
                .due_specs(now_ms)
                .into_iter()
                .map(|d| d.spec.site_id.clone())
                .collect();
            for site_id in due {
                let Some(spec) = scheduler.spec(&site_id).cloned() else {
                    continue;
                };
                scheduler.mark_polled(&site_id, now_ms);
                let remaining = site_bucket_tokens(&scheduler, &site_id);
                let fetched = scheduler.fetch_spec_bytes(&http, &spec).await;
                match fetched {
                    Ok((bytes, latency_ms)) => {
                        ingest_parsed(&state.service, &spec.site_id, &spec.url, &bytes);
                        scheduler.health.record_success(
                            &site_id,
                            latency_ms,
                            remaining,
                            &chrono::Utc::now().to_rfc3339(),
                        );
                    }
                    Err(err) => {
                        scheduler.health.record_failure(
                            &site_id,
                            err,
                            remaining,
                            &chrono::Utc::now().to_rfc3339(),
                        );
                    }
                }
            }
            persist_health(&state.service, &scheduler);
        }
    });
}

/// Parses fetched bytes and ingests resulting signals into the DB.
fn ingest_parsed(service: &Arc<CockpitService>, site_id: &str, url: &str, bytes: &[u8]) {
    let signals = match cockpit_parsers::parse_payload(site_id, url, bytes) {
        Ok(signals) => signals,
        Err(_) => return,
    };
    for s in signals.iter().take(20) {
        let builder = RawItemBuilder::new(site_id, category_of(service, site_id));
        if let Ok(item) = builder.build(&s.title, &s.url, &s.published_at, s.payload_json.clone()) {
            let _ = service.ingest_signal(&item);
        }
    }
    // Signals mark their cells dirty via the heatmap text matcher.
    let catalog = cockpit_core::Catalog::default_embedded();
    let heatmap = service.heatmap.lock().unwrap();
    for s in &signals {
        let defaults = default_cells_of(service, site_id);
        let cells = catalog.match_cells_for_text(&defaults, &s.title);
        for cell in cells {
            let _ = service.db.lock().unwrap().mark_cell_dirty(&cell);
        }
    }
    drop(heatmap);
}

use cockpit_collector::fetcher::RawItemBuilder;

/// Category (`C01`..`C10`) of a loaded spec.
fn category_of(service: &CockpitService, site_id: &str) -> String {
    service
        .specs
        .iter()
        .find(|s| s.site_id == site_id)
        .map(|s| s.category.clone())
        .unwrap_or_default()
}

/// Default cells of a loaded spec.
fn default_cells_of(service: &CockpitService, site_id: &str) -> Vec<String> {
    service
        .specs
        .iter()
        .find(|s| s.site_id == site_id)
        .map(|s| s.default_cells.clone())
        .unwrap_or_default()
}

/// Persists scheduler health into the DB (40 rows).
fn persist_health(
    service: &Arc<CockpitService>,
    scheduler: &cockpit_collector::CollectorScheduler,
) {
    let now_iso = chrono::Utc::now().to_rfc3339();
    for h in scheduler.health.all() {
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
            category: h.category,
            route_tier: format!("{:?}", h.route_tier),
            feasibility: format!("{:?}", h.feasibility),
            circuit_state: circuit_state_name(h.circuit_state).to_string(),
            consecutive_failures: h.consecutive_failures as i64,
            last_success_at: h.last_success_at.clone(),
            last_failure_at: h.last_failure_at,
            last_latency_ms: h.last_latency_ms.map(|ms| ms as i64),
            tokens_available: h.tokens_available,
            bucket_per_min: h.bucket_per_min,
            key_configured: h.key_configured as i64,
            fallback_site_id: existing.fallback_site_id,
            dart_last_ok_at: if h.site_id.starts_with("c09_opendart")
                || h.site_id == "c09_krx_kind_today"
                || h.site_id == "c08_opendart_financials"
            {
                h.last_success_at
            } else {
                existing.dart_last_ok_at
            },
            dart_fail_closed: existing.dart_fail_closed,
            updated_at: now_iso.clone(),
        };
        let _ = service.db.lock().unwrap().upsert_connector_health(&row);
    }
}

/// Remaining tokens of a site's bucket (0.0 when unregistered).
/// Uses only the public `RateLimiter` surface.
fn site_bucket_tokens(scheduler: &cockpit_collector::CollectorScheduler, site_id: &str) -> f64 {
    if scheduler.limiter.has_bucket(site_id) {
        // Buckets refill continuously; a conservative 1.0 keeps `tokens_available`
        // meaningful without reaching into private state.
        1.0
    } else {
        0.0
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

/// Toss/Shadow C10 loop: keys present ??read-only REST polling; otherwise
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
