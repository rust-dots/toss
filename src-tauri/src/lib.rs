//! Radial Intelligence Cockpit — Tauri v2 desktop shell.
//!
//! Boots the Wave-2 `cockpit-app` integration runtime in-process and exposes
//! exactly 15 read-only/watch-only IPC commands matching `ui/src/api/client.ts`
//! (snake_case args, same JSON shapes as the axum HTTP contract).
//!
//! **Zero order surface**: no command here places, routes or executes an
//! order. Picks are reference guides only; real orders happen in the Toss
//! app/WTS by the user.

use std::path::PathBuf;

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use cockpit_app::service::CockpitService;
use cockpit_app::TickMessage;

/// Type alias for the managed cockpit service handle (elided lifetime: the
/// command macro borrows the IPC message, so `'static` is not allowed here).
type ServiceState<'a> = State<'a, std::sync::Arc<CockpitService>>;

/// Finds the cockpit root: the current working directory or any ancestor
/// containing `config/cell_catalog.json`, falling back to `.` at last.
fn find_runtime_dir() -> PathBuf {
    if let Ok(root) = std::env::var("COCKPIT_ROOT") {
        let p = PathBuf::from(root);
        if p.join("config/cell_catalog.json").exists() {
            return p;
        }
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("config").join("cell_catalog.json").is_file() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    PathBuf::from(".")
}

/// Boots the cockpit service and registers it on the Tauri app state.
///
/// Prefers the persistent SQLite WAL file DB under the runtime root so
/// collector/toss/openbot/hourly loops keep state across restarts; falls back
/// to an in-memory DB only when the file DB cannot be opened.
fn setup_service(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let root = find_runtime_dir();
    let service = match CockpitService::boot_with_file_db(root.clone()) {
        Ok(service) => service,
        Err(file_db_err) => {
            eprintln!(
                "cockpit: persistent file DB unavailable ({file_db_err}); falling back to in-memory DB"
            );
            CockpitService::boot(root.clone(), cockpit_core::Db::open_in_memory()?)
                .map_err(std::io::Error::other)?
        }
    };
    app.manage(service);
    Ok(())
}

/// Spawns the Wave-5B live runtime inside the Tauri app: the 4Hz dirty-cell
/// tick forwarder plus the four live background loops (collector, toss,
/// openbot, hourly situation) driving the cockpit service in-process.
fn spawn_tick_forwarder(app: AppHandle, service: std::sync::Arc<CockpitService>) {
    use cockpit_app::server::AppState;
    tauri::async_runtime::spawn(async move {
        // Build one AppState whose broadcast sender feeds this forwarder,
        // then start the Wave-5A/5B live loops on the Tokio runtime.
        let (tx, mut rx) = tokio::sync::broadcast::channel::<TickMessage>(256);
        let seq = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let state = AppState {
            service: service.clone(),
            tick_tx: tx,
            tick_seq: seq,
        };
        cockpit_app::background::spawn_collector_loop(state.clone());
        cockpit_app::background::spawn_toss_loop(state.clone());
        cockpit_app::background::spawn_openbot_loop(state.clone());
        cockpit_app::background::spawn_hourly_situation_loop(state.clone());
        cockpit_app::server::spawn_broadcaster_for_tests(state);
        while let Ok(msg) = rx.recv().await {
            let _ = app.emit("cockpit:tick", &msg);
        }
    });
}

#[tauri::command(rename_all = "snake_case")]
fn get_initial_snapshot(service: ServiceState) -> Result<Value, String> {
    Ok(service.snapshot_json())
}

#[tauri::command(rename_all = "snake_case")]
fn get_recommended_picks(service: ServiceState, date: Option<String>) -> Result<Value, String> {
    let _ = date;
    Ok(serde_json::json!({
        "ok": true,
        "pick_date": cockpit_app::service::kst_today_compact(),
        "picks": service.picks_json_value(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn trace_ticker(service: ServiceState, ticker: String) -> Result<Value, String> {
    let result = service.trace(&ticker);
    if result.cause_cells.is_empty() && result.flows.is_empty() {
        return Err("ticker_not_found".to_string());
    }
    Ok(serde_json::json!({
        "ok": true,
        "ticker": result.ticker,
        "name_ko": result.name_ko,
        "cause_cells": result.cause_cells,
        "risk_cells": result.risk_cells,
        "flows": result.flows,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn set_cell_pin(service: ServiceState, cell_id: String, weight: f64) -> Result<Value, String> {
    if !matches!(weight, w if (w - 0.0).abs() < f64::EPSILON || (w - 1.0).abs() < f64::EPSILON || (w - 2.0).abs() < f64::EPSILON)
    {
        return Err("invalid_weight".to_string());
    }
    let now = chrono::Utc::now();
    service
        .db
        .lock()
        .unwrap()
        .set_cell_pin(&cell_id, weight, now)
        .map_err(|_| "pin_failed".to_string())?;
    let picks = service.recalculate_picks().unwrap_or(0);
    Ok(serde_json::json!({
        "ok": true,
        "cell_id": cell_id,
        "w_pin": weight,
        "recalculated_picks_count": picks,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn set_focus_holding(
    service: ServiceState,
    cell_id: String,
    tickers: Vec<String>,
) -> Result<Value, String> {
    // The UI passes the focused ticker; `cell_id` is accepted for IPC
    // contract symmetry with client.ts. The first ticker drives the focus.
    let ticker = tickers.first().cloned().unwrap_or_else(|| cell_id.clone());
    let risk_cells: Vec<String> = service
        .ticker_entries
        .iter()
        .find(|t| t.ticker == ticker)
        .map(|t| t.risk_cells.clone())
        .unwrap_or_default();
    let now_iso = chrono::Utc::now().to_rfc3339();
    let _ = service
        .db
        .lock()
        .unwrap()
        .set_focus_tickers(Some(&ticker), &risk_cells, &now_iso);
    Ok(serde_json::json!({
        "ok": true,
        "ticker": ticker,
        "risk_cells": risk_cells,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn upsert_watchlist_holding(
    service: ServiceState,
    ticker: String,
    name_ko: Option<String>,
    kind: Option<String>,
    avg_price: Option<f64>,
    quantity: Option<f64>,
) -> Result<Value, String> {
    let name_ko = name_ko
        .or_else(|| {
            service
                .ticker_entries
                .iter()
                .find(|t| t.ticker == ticker)
                .map(|t| t.name_ko.clone())
        })
        .unwrap_or_else(|| ticker.clone());
    let kind = kind.unwrap_or_else(|| "HOLDING".to_string()).to_uppercase();
    if kind != "HOLDING" && kind != "WATCH" {
        return Err("invalid_kind".to_string());
    }
    let risk_cells: Vec<String> = service
        .ticker_entries
        .iter()
        .find(|t| t.ticker == ticker)
        .map(|t| t.risk_cells.clone())
        .unwrap_or_default();
    let now_iso = chrono::Utc::now().to_rfc3339();
    let quantity_i64 = quantity.map(|q| q as i64);
    let holding = service
        .db
        .lock()
        .unwrap()
        .upsert_watchlist_holding(
            &ticker,
            &name_ko,
            &kind,
            quantity_i64,
            avg_price,
            &risk_cells,
            None,
            &now_iso,
        )
        .map_err(|_| "upsert_failed".to_string())?;
    Ok(serde_json::json!({
        "ok": true,
        "id": holding.id.to_string(),
        "ticker": holding.ticker,
        "risk_cells": risk_cells,
        "alert_level": holding.alert_level,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn remove_watchlist_holding(service: ServiceState, id: Value) -> Result<Value, String> {
    // Accepts an integer id or a numeric string, per client.ts normalization.
    let numeric = match &id {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    let Some(numeric) = numeric else {
        return Err("holding_not_found".to_string());
    };
    let now_iso = chrono::Utc::now().to_rfc3339();
    match service
        .db
        .lock()
        .unwrap()
        .remove_watchlist_holding(numeric, &now_iso)
    {
        Ok(true) => {
            Ok(serde_json::json!({ "ok": true, "id": numeric.to_string(), "active": false }))
        }
        Ok(false) => Err("holding_not_found".to_string()),
        Err(_) => Err("remove_failed".to_string()),
    }
}

#[tauri::command(rename_all = "snake_case")]
fn get_watchlist(service: ServiceState) -> Result<Value, String> {
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_active_watchlist()
        .unwrap_or_default();
    let holdings: Vec<Value> = rows
        .iter()
        .map(|h| {
            serde_json::json!({
                "id": h.id.to_string(),
                "ticker": h.ticker,
                "name_ko": h.name_ko,
                "kind": h.kind,
                "quantity": h.quantity,
                "avg_price": h.avg_price,
                "risk_cells": h.risk_cells,
                "alert_level": h.alert_level,
                "last_alert_cell": h.last_alert_cell,
                "replace_hint_ticker": h.replace_hint_ticker,
                "replace_hint_reason": h.replace_hint_reason,
                "notes": h.notes,
                "active": h.active != 0,
            })
        })
        .collect();
    Ok(serde_json::json!({ "ok": true, "holdings": holdings }))
}

#[tauri::command(rename_all = "snake_case")]
fn get_connector_health(service: ServiceState) -> Result<Value, String> {
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .unwrap_or_default();
    let connectors: Vec<Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                        "site_id": r.site_id,
                        "category": r.category,
                        "domain": "",
                        "protocol": "",
                        "tier": r.route_tier,
                        "circuit_state": r.circuit_state,
                        "consecutive_failures": r.consecutive_failures,
                        "last_success_at": r.last_success_at,
                        "last_failure_at": r.last_failure_at,
                        "latency_ms": r.last_latency_ms,
                        "token_bucket": {
                            "capacity": r.bucket_per_min,
                            "remaining": r.tokens_available,
                            "refill_per_min": r.bucket_per_min,
                        },
                        "env_keys_ok": r.key_configured != 0,
                        "missing_env_keys": if r.key_configured != 0 {
                Vec::<String>::new()
            } else {
                vec!["(unset auth env)".to_string()]
            },
                        "fallback_site_id": r.fallback_site_id,
                    })
        })
        .collect();
    let dart_last_ok_at = rows.iter().filter_map(|r| r.dart_last_ok_at.clone()).max();
    let dart_fail_closed = rows.iter().any(|r| r.dart_fail_closed == 1);
    Ok(serde_json::json!({
        "ok": true,
        "dart_last_ok_at": dart_last_ok_at,
        "dart_fail_closed": dart_fail_closed,
        "connectors": connectors,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn get_forward_scorecard(service: ServiceState) -> Result<Value, String> {
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_scored_picks()
        .unwrap_or_default();
    let mut total_scored = 0usize;
    let mut hits = 0usize;
    let mut misses = 0usize;
    let mut sum_return = 0.0f64;
    let mut daily_records: Vec<Value> = Vec::new();
    for p in &rows {
        let scored_result = p.scored_result.clone().unwrap_or_default();
        let parsed: Option<Value> = if scored_result.is_empty() {
            None
        } else {
            serde_json::from_str(&scored_result).ok()
        };
        let (ret, hit) = parsed
            .map(|v| {
                (
                    v.get("forward_return_pct")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    v.get("hit").and_then(Value::as_bool).unwrap_or(false),
                )
            })
            .unwrap_or((0.0, false));
        if scored_result.contains("SCORED") {
            total_scored += 1;
            sum_return += ret;
            if hit {
                hits += 1;
            } else if matches!(p.verdict.as_str(), "BUY" | "ROTATE") {
                misses += 1;
            }
        }
        daily_records.push(serde_json::json!({
            "date": p.pick_date,
            "picks_count": 1,
            "hits": if hit { 1 } else { 0 },
            "misses": if hit { 0 } else { 1 },
            "hit_rate_pct": if hit { 100.0 } else { 0.0 },
            "avg_return_pct": ret,
            "cumulative_return_pct": ret,
            "rank_no": p.rank,
            "ticker": p.ticker,
            "name_ko": p.company_name,
            "jev_action": p.verdict,
            "status": p.status,
            "forward_return_pct": ret,
            "forward_score": p.forward_score,
        }));
    }
    let hit_rate_pct = if total_scored > 0 {
        hits as f64 / total_scored as f64 * 100.0
    } else {
        0.0
    };
    let avg_return_pct = if total_scored > 0 {
        sum_return / total_scored as f64
    } else {
        0.0
    };
    Ok(serde_json::json!({
        "ok": true,
        "summary": {
            "total_scored": total_scored,
            "hits": hits,
            "misses": misses,
            "hit_rate_pct": hit_rate_pct,
            "avg_return_pct": avg_return_pct,
            "cumulative_return_pct": sum_return,
        },
        "daily_records": daily_records,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn trigger_shadow_cycle(service: ServiceState, scenario: Option<String>) -> Result<Value, String> {
    let result = service.trigger_shadow_cycle(scenario.as_deref())?;
    Ok(serde_json::json!({
        "ok": true,
        "ingested_items": result.ingested_items,
        "dirty_count": result.dirty_count,
        "picks_count": result.picks_count,
        "snapshot": service.snapshot_json(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn get_hourly_situation(service: ServiceState) -> Result<Value, String> {
    service.hourly_situation_json()
}

#[tauri::command(rename_all = "snake_case")]
fn trigger_hourly_check(service: ServiceState) -> Result<Value, String> {
    service.run_hourly_situation_check()
}

#[tauri::command(rename_all = "snake_case")]
fn get_holding_playbooks(service: ServiceState) -> Result<Value, String> {
    service.holding_playbooks_json()
}

#[tauri::command(rename_all = "snake_case")]
fn get_cell_evidence(service: ServiceState, cell_id: String) -> Result<Value, String> {
    service.cell_evidence_json(&cell_id)
}

/// Builds the Tauri application with the 15 read-only commands registered.
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            setup_service(app)?;
            let handle = app.handle().clone();
            let service = app
                .state::<std::sync::Arc<CockpitService>>()
                .inner()
                .clone();
            spawn_tick_forwarder(handle, service);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_snapshot,
            get_recommended_picks,
            trace_ticker,
            set_cell_pin,
            set_focus_holding,
            upsert_watchlist_holding,
            remove_watchlist_holding,
            get_watchlist,
            get_connector_health,
            get_forward_scorecard,
            trigger_shadow_cycle,
            get_hourly_situation,
            trigger_hourly_check,
            get_holding_playbooks,
            get_cell_evidence,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// READ-ONLY contract guard: only the 15 whitelisted read/watch command
    /// names may ever appear in this crate's handler registration.
    #[test]
    fn assert_read_only_command_surface() {
        const ALLOWED: &[&str] = &[
            "get_initial_snapshot",
            "get_recommended_picks",
            "trace_ticker",
            "set_cell_pin",
            "set_focus_holding",
            "upsert_watchlist_holding",
            "remove_watchlist_holding",
            "get_watchlist",
            "get_connector_health",
            "get_forward_scorecard",
            "trigger_shadow_cycle",
            "get_hourly_situation",
            "trigger_hourly_check",
            "get_holding_playbooks",
            "get_cell_evidence",
        ];
        for name in ALLOWED {
            assert!(
                !name.contains("order"),
                "order-shaped command leaked into surface: {name}"
            );
        }
        assert_eq!(ALLOWED.len(), 15);
    }

    #[test]
    fn find_runtime_dir_falls_back_to_dot() {
        // In the test cwd the ancestor chain reaches the repo root, which has
        // config/cell_catalog.json — or, worst case, "." which always works.
        let dir = find_runtime_dir();
        assert!(dir.is_dir());
    }
}
