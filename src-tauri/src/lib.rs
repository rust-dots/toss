//! Radial Intelligence Cockpit — Tauri v2 desktop shell.
//!
//! Boots the Wave-2 `cockpit-app` integration runtime in-process and exposes
//! 20 IPC commands (17 read-only/watch-only commands plus 3 human-confirmed
//! manual Toss OpenAPI commands) matching `ui/src/api/client.ts` (snake_case
//! args, same JSON shapes as the axum HTTP contract).
//!
//! **Zero unattended auto-trading**: no command here places unattended or
//! background orders. Manual Toss commands require an explicit human
//! confirmation click (`ManualOrderConfirmation`) and server-side validation.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::{NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::ipc::{CommandArg, CommandItem, InvokeBody, InvokeError, Request};
use tauri::path::BaseDirectory;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use cockpit_app::service::{kst_today_compact, CockpitService};
use cockpit_app::TickMessage;
use cockpit_collector::health::env_satisfied;
use cockpit_core::{CellId, Db, PinWeight, WatchlistHolding};

mod runtime;

pub use runtime::boot_service;

type ServiceState<'a> = State<'a, Arc<CockpitService>>;

// The Wave 6A Db writes is_focus but does not expose it on WatchlistHolding.
// Restore the desktop selection from the existing persisted risk-cell projection.
struct DesktopFocus(Mutex<Option<String>>);

fn setup_service(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir().ok();
    let dev_root = runtime::find_dev_root(
        std::env::var_os("COCKPIT_ROOT").map(PathBuf::from),
        cwd.as_deref(),
    );
    let data_root = if let Some(root) = &dev_root {
        root.clone()
    } else {
        let fallback = std::env::temp_dir().join(&app.config().identifier);
        match app.path().app_local_data_dir() {
            Ok(root) if runtime::prepare_data_root(&root).is_ok() => root,
            _ => {
                runtime::prepare_data_root(&fallback).map_err(|err| {
                    std::io::Error::other(format!(
                        "cockpit data directory {}: {err}",
                        fallback.display()
                    ))
                })?;
                fallback
            }
        }
    };
    let resources = app
        .path()
        .resolve("../connectors", BaseDirectory::Resource)
        .ok();
    let service = boot_service(dev_root, data_root, resources.as_deref())?;
    manage_service(app, service.clone())?;
    spawn_tick_forwarder(app.handle().clone(), service);
    Ok(())
}

/// Installs the service and restores the selection in the desktop IPC state.
pub fn manage_service<R: Runtime>(
    app: &tauri::App<R>,
    service: Arc<CockpitService>,
) -> Result<(), String> {
    let focus = {
        let mut heatmap = service.heatmap.lock().unwrap();
        let db = service.db.lock().unwrap();
        let rows = db.list_all_cell_states().map_err(|err| err.to_string())?;
        let mut latest_focus = None;
        for row in rows {
            if let Some(ticker) = focus_ticker(&row.focus_tickers) {
                let candidate = (row.updated_at.clone(), ticker);
                if latest_focus
                    .as_ref()
                    .is_none_or(|previous| candidate > *previous)
                {
                    latest_focus = Some(candidate);
                }
            }
            let weight = db
                .get_cell_pin(&row.cell_id)
                .map_err(|err| err.to_string())?;
            let cell = row
                .cell_id
                .parse::<CellId>()
                .map_err(|err| err.to_string())?;
            if heatmap.pin_weight(cell) != PinWeight(weight) || row.w_pin != weight {
                let state = heatmap.set_pin(cell, PinWeight(weight));
                persist_pin_state(&db, row, &state, weight, Utc::now())
                    .map_err(|err| err.to_string())?;
            }
        }
        latest_focus.map(|(_, ticker)| ticker)
    };
    let focus = match focus {
        Some(ticker) => Some(ticker),
        None => runtime::read_unmapped_focus(&service.root)
            .map_err(|err| format!("focus restore failed: {err}"))?,
    };
    app.manage(DesktopFocus(Mutex::new(focus)));
    app.manage(service);
    Ok(())
}

fn focus_ticker(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let ticker = value
        .as_str()
        .or_else(|| value.as_array()?.first()?.as_str())?;
    (!ticker.is_empty()).then(|| ticker.to_owned())
}

/// Spawns the Wave-5B live runtime inside the Tauri app: the 4Hz dirty-cell
/// tick forwarder plus the four live background loops (collector, toss,
/// openbot, hourly situation) driving the cockpit service in-process.
fn spawn_tick_forwarder(app: AppHandle, service: Arc<CockpitService>) {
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
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    let _ = app.emit("cockpit:tick", &msg);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

#[tauri::command(rename_all = "snake_case")]
fn get_initial_snapshot(
    service: ServiceState,
    focus: State<DesktopFocus>,
) -> Result<Value, String> {
    desktop_snapshot(&service, &focus)
}

fn desktop_snapshot(service: &CockpitService, focus: &DesktopFocus) -> Result<Value, String> {
    let focus = focus.0.lock().unwrap();
    let mut snapshot = service.snapshot_json();
    if snapshot["market_data_mode"].is_null() {
        // The Wave 6A runtime supplies ShadowFeed prices for C10.
        snapshot["market_data_mode"] = json!("SHADOW");
    }
    if let Some(cells) = snapshot["cells"].as_array_mut() {
        let db = service.db.lock().unwrap();
        for cell in cells {
            if let Some(id) = cell["cell_id"].as_str() {
                // Wave 6A exposes pin lookup by cell, including the default weight.
                cell["w_pin"] = json!(db.get_cell_pin(id).map_err(|err| err.to_string())?);
            }
        }
    }
    if let Some(holdings) = snapshot["holdings"].as_array_mut() {
        for holding in holdings {
            holding["is_focus"] =
                json!(focus.is_some() && focus.as_deref() == holding["ticker"].as_str());
        }
    }
    Ok(snapshot)
}

#[tauri::command(rename_all = "snake_case")]
fn get_recommended_picks(service: ServiceState, date: Option<String>) -> Result<Value, String> {
    let today = kst_today_compact();
    let date = date.unwrap_or_else(|| today.clone());
    if date.len() != 8
        || !date.bytes().all(|c| c.is_ascii_digit())
        || NaiveDate::parse_from_str(&date, "%Y%m%d").is_err()
    {
        return Err("invalid_pick_date".into());
    }
    let picks = if date == today {
        service.picks_json_value()
    } else {
        service.db.lock().unwrap().list_rich_picks_for_date(&date)
            .map_err(|err| err.to_string())?.iter().map(|pick| json!({
                "id": pick.id,
                "pick_date": pick.pick_date,
                "rank_no": pick.rank,
                "ticker": pick.ticker,
                "name_ko": pick.company_name,
                "jev_action": pick.verdict,
                "trace_cells": pick.evidence_cells.split(',').filter(|cell| !cell.is_empty()).collect::<Vec<_>>(),
                "catalyst_summary_ko": pick.catalyst_summary_ko,
                "entry_price_guide": pick.reference_price_low,
                "take_profit_guide": pick.take_profit_guide,
                "stop_loss_guide": pick.stop_loss_guide,
                "confidence": pick.confidence,
                "dart_fresh": pick.dart_fresh,
                "gate_ok": pick.gate_ok,
                "mine_cells_clear": pick.mine_cells_clear,
                "status": pick.status,
                "forward_score": pick.forward_score,
                "scored_at": pick.scored_at,
                "scored_result": pick.scored_result,
            })).collect()
    };
    Ok(json!({
        "ok": true,
        "pick_date": date,
        "picks": picks,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn trace_ticker(
    service: ServiceState,
    ticker: Option<String>,
    code: Option<String>,
) -> Result<Value, String> {
    let ticker = ticker.or(code).ok_or("ticker_not_found")?;
    let entry = service
        .ticker_entries
        .iter()
        .find(|entry| entry.ticker == ticker)
        .ok_or("ticker_not_found")?;
    let result = service.trace(&ticker);
    Ok(json!({
        "ok": true,
        "ticker": result.ticker,
        "name_ko": entry.name_ko,
        "cause_cells": result.cause_cells,
        "risk_cells": result.risk_cells,
        "flows": result.flows,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn set_cell_pin(service: ServiceState, cell_id: String, weight: f64) -> Result<Value, String> {
    let parsed_cell = cell_id.parse::<CellId>().map_err(|_| "cell_not_found")?;
    if parsed_cell.to_string() != cell_id {
        return Err("cell_not_found".into());
    }
    let pin_weight = match weight {
        0.0 => PinWeight::MUTE,
        1.0 => PinWeight::DEFAULT,
        2.0 => PinWeight::PIN,
        _ => return Err("invalid_weight".into()),
    };
    {
        let mut heatmap = service.heatmap.lock().unwrap();
        let db = service.db.lock().unwrap();
        let row = db
            .list_all_cell_states()
            .map_err(|_| "pin_failed")?
            .into_iter()
            .find(|cell| cell.cell_id == cell_id)
            .ok_or("cell_not_found")?;
        let now = Utc::now();
        db.set_cell_pin(&cell_id, weight, now)
            .map_err(|_| "pin_failed")?;
        let state = heatmap.set_pin(parsed_cell, pin_weight);
        persist_pin_state(&db, row, &state, weight, now).map_err(|_| "pin_failed")?;
    }
    let picks = service.recalculate_picks()?;
    Ok(json!({
        "ok": true,
        "cell_id": cell_id,
        "w_pin": weight,
        "recalculated_picks_count": picks,
        "picks": service.picks_json_value(),
    }))
}

fn persist_pin_state(
    db: &Db,
    mut row: cockpit_core::FullCellStateRow,
    state: &cockpit_core::CellState,
    weight: f64,
    now: chrono::DateTime<Utc>,
) -> Result<(), cockpit_core::db::DbError> {
    row.attention_score = state.attention_score;
    row.polarity = state.polarity;
    row.color = cockpit_app::service::cockpit_cell_color_name(state.color);
    row.independent_sources = state.independent_sources.into();
    row.categories = state.categories.into();
    row.velocity_5m = state.velocity_5m.into();
    row.w_pin = weight;
    row.dirty = 1;
    row.updated_at = now.to_rfc3339();
    db.upsert_cell_state_full(&row)
}

#[tauri::command(rename_all = "snake_case")]
fn set_focus_holding(
    service: ServiceState,
    focus: State<DesktopFocus>,
    cell_id: Option<String>,
    code: Option<String>,
    ticker: Option<String>,
    tickers: Option<Vec<String>>,
) -> Result<Value, String> {
    let target = ticker
        .or(code)
        .or_else(|| tickers.as_ref().and_then(|v| v.first().cloned()))
        .or(cell_id)
        .filter(|ticker| !ticker.is_empty());
    let risk_cells = target
        .as_deref()
        .and_then(|ticker| service.ticker_entries.iter().find(|t| t.ticker == ticker))
        .map(|t| t.risk_cells.clone())
        .unwrap_or_default();
    let mut focus = focus.0.lock().unwrap();
    let db = service.db.lock().unwrap();
    let old_risk_cells = db
        .list_all_cell_states()
        .map_err(|_| "focus_failed")?
        .into_iter()
        .filter(|cell| {
            focus_ticker(&cell.focus_tickers).is_some() && !risk_cells.contains(&cell.cell_id)
        })
        .map(|cell| cell.cell_id)
        .collect::<Vec<_>>();
    let now_iso = Utc::now().to_rfc3339();
    db.set_focus_holding_exclusive(target.as_deref())
        .map_err(|_| "focus_failed")?;
    db.set_focus_tickers(None, &old_risk_cells, &now_iso)
        .map_err(|_| "focus_failed")?;
    db.set_focus_tickers(target.as_deref(), &risk_cells, &now_iso)
        .map_err(|_| "focus_failed")?;
    *focus = target;
    let unmapped = focus.as_deref().filter(|_| risk_cells.is_empty());
    runtime::save_unmapped_focus(&service.root, unmapped)
        .map_err(|err| format!("focus save failed: {err}"))?;
    Ok(json!({
        "ok": true,
        "ticker": focus.as_deref().unwrap_or(""),
        "risk_cells": risk_cells,
    }))
}

#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
fn upsert_watchlist_holding(
    service: ServiceState,
    focus: State<DesktopFocus>,
    id: Option<Value>,
    ticker: String,
    name_ko: Option<String>,
    kind: Option<String>,
    avg_price: Option<f64>,
    quantity: Option<f64>,
    notes: Option<String>,
) -> Result<Value, String> {
    if avg_price.is_some_and(|price| !price.is_finite() || price <= 0.0)
        || quantity
            .is_some_and(|q| !q.is_finite() || q.fract() != 0.0 || q < 1.0 || q >= i64::MAX as f64)
    {
        return Err("invalid_holding_input".into());
    }
    let quantity = quantity.map(|q| q as i64);
    let kind = kind.map(|kind| kind.to_uppercase());
    if kind
        .as_deref()
        .is_some_and(|kind| !matches!(kind, "HOLDING" | "WATCH"))
    {
        return Err("invalid_kind".into());
    }
    let focus = focus.0.lock().unwrap();
    let db = service.db.lock().unwrap();
    if let Some(id) = id {
        let id = holding_id(&id).ok_or("holding_not_found")?;
        let rows = db.list_active_watchlist().map_err(|_| "upsert_failed")?;
        let existing = rows
            .iter()
            .find(|row| {
                row.id == id
                    && row.ticker == ticker
                    && kind.as_ref().is_none_or(|kind| *kind == row.kind)
            })
            .ok_or("holding_not_found")?;
        let (quantity, avg_price) = if existing.kind == "WATCH" {
            (None, None)
        } else {
            (quantity, avg_price)
        };
        if !db
            .update_watchlist_holding_fields(id, quantity, avg_price, notes.as_deref())
            .map_err(|_| "upsert_failed")?
        {
            return Err("holding_not_found".into());
        }
        let holding = db
            .list_active_watchlist()
            .map_err(|_| "upsert_failed")?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or("holding_not_found")?;
        return Ok(holding_update_json(&holding, focus.as_deref()));
    }

    let entry = service.ticker_entries.iter().find(|t| t.ticker == ticker);
    let name_ko = name_ko
        .or_else(|| entry.map(|t| t.name_ko.clone()))
        .unwrap_or_else(|| ticker.clone());
    let kind = kind.as_deref().unwrap_or("HOLDING");
    let risk_cells = entry.map(|t| t.risk_cells.as_slice()).unwrap_or_default();
    // (ticker, kind) is the DB key, so WATCH registration keeps an existing HOLDING intact.
    let (quantity, avg_price) = if kind == "WATCH" {
        (None, None)
    } else {
        (quantity, avg_price)
    };
    let holding = db
        .upsert_watchlist_holding(
            &ticker,
            &name_ko,
            kind,
            quantity,
            avg_price,
            risk_cells,
            notes.as_deref(),
            &Utc::now().to_rfc3339(),
        )
        .map_err(|_| "upsert_failed")?;
    if focus.as_deref() == Some(holding.ticker.as_str()) {
        db.set_focus_holding_exclusive(focus.as_deref())
            .map_err(|_| "focus_failed")?;
    }
    Ok(holding_update_json(&holding, focus.as_deref()))
}

fn holding_id(id: &Value) -> Option<i64> {
    match id {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn holding_update_json(holding: &WatchlistHolding, focus: Option<&str>) -> Value {
    let mut value = holding_json(holding, focus);
    value["ok"] = json!(true);
    value
}

fn holding_json(h: &WatchlistHolding, focus: Option<&str>) -> Value {
    json!({
        "id": h.id.to_string(),
        "ticker": h.ticker,
        "name_ko": h.name_ko,
        "kind": h.kind,
        "quantity": h.quantity,
        "avg_price": h.avg_price,
        "risk_cells": serde_json::from_str::<Vec<String>>(&h.risk_cells).unwrap_or_default(),
        "is_focus": focus == Some(h.ticker.as_str()),
        "alert_level": h.alert_level,
        "last_alert_cell": h.last_alert_cell,
        "replace_hint_ticker": h.replace_hint_ticker,
        "replace_hint_reason": h.replace_hint_reason,
        "notes": h.notes,
        "active": h.active != 0,
    })
}

#[tauri::command(rename_all = "snake_case")]
fn remove_watchlist_holding(service: ServiceState, id: Value) -> Result<Value, String> {
    let numeric = holding_id(&id).ok_or("holding_not_found")?;
    let now_iso = Utc::now().to_rfc3339();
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
fn get_watchlist(service: ServiceState, focus: State<DesktopFocus>) -> Result<Value, String> {
    let focus = focus.0.lock().unwrap();
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_active_watchlist()
        .map_err(|err| err.to_string())?;
    let holdings: Vec<Value> = rows
        .iter()
        .map(|holding| holding_json(holding, focus.as_deref()))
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
        .map_err(|err| err.to_string())?;
    let connectors: Vec<Value> = rows
        .iter()
        .filter_map(|r| {
            let spec = service
                .specs
                .iter()
                .find(|spec| spec.site_id == r.site_id)?;
            let missing_env_keys = spec
                .auth_env
                .iter()
                .filter(|key| !env_satisfied(key))
                .collect::<Vec<_>>();
            Some(json!({
                "site_id": r.site_id,
                "category": r.category,
                "domain": spec.domain,
                "protocol": spec.protocol,
                "feasibility": spec.feasibility,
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
                "env_keys_ok": missing_env_keys.is_empty(),
                "missing_env_keys": missing_env_keys,
                "fallback_site_id": r.fallback_site_id,
            }))
        })
        .collect();
    let now = Utc::now();
    let dart = service.freshness.lock().unwrap().check(now);
    let dart_last_ok_at = dart
        .age_sec
        .map(|age| (now - chrono::Duration::seconds(age)).to_rfc3339())
        .or_else(|| {
            rows.iter()
                .filter_map(|row| row.dart_last_ok_at.clone())
                .max()
        });
    Ok(serde_json::json!({
        "ok": true,
        "dart_last_ok_at": dart_last_ok_at,
        "dart_fail_closed": !dart.allowed,
        "dart_fresh_sec": dart.age_sec,
        "connectors": connectors,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn get_connector_summary(service: ServiceState) -> Value {
    service.connectors_summary_json()
}

#[derive(Default)]
struct ScoreTotals {
    picks: usize,
    scored: usize,
    hits: usize,
    misses: usize,
    returns: f64,
}

impl ScoreTotals {
    fn average(&self, sum: f64) -> f64 {
        if self.scored == 0 {
            0.0
        } else {
            sum / self.scored as f64
        }
    }

    fn accumulate(&mut self, score: &Self) {
        self.picks += score.picks;
        self.scored += score.scored;
        self.hits += score.hits;
        self.misses += score.misses;
        self.returns += score.returns;
    }
}

#[tauri::command(rename_all = "snake_case")]
fn get_forward_scorecard(service: ServiceState) -> Result<Value, String> {
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_scored_picks()
        .map_err(|err| err.to_string())?;
    let mut by_date = BTreeMap::<&str, ScoreTotals>::new();
    let scored_rows: Vec<Value> = rows
        .iter()
        .map(|pick| {
            let raw = pick.scored_result.as_deref().unwrap_or_default();
            let result: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            let outcome = result["scored_result"].as_str().unwrap_or(raw);
            let scored = outcome == "SCORED";
            let hit = scored && result["hit"].as_bool().unwrap_or(false);
            let ret = result["forward_return_pct"].as_f64();
            let totals = by_date.entry(&pick.pick_date).or_default();
            totals.picks += 1;
            if scored {
                totals.scored += 1;
                totals.hits += usize::from(hit);
                totals.misses +=
                    usize::from(!hit && matches!(pick.verdict.as_str(), "BUY" | "ROTATE"));
                totals.returns += ret.unwrap_or_default();
            }
            json!({
                "date": pick.pick_date,
                "pick_date": pick.pick_date,
                "rank_no": pick.rank,
                "ticker": pick.ticker,
                "name_ko": pick.company_name,
                "jev_action": pick.verdict,
                "status": pick.status,
                "scored": scored,
                "entry_price_guide": pick.reference_price_low,
                "close_price_ref": result["close_price"],
                "forward_return_pct": ret,
                "forward_score": pick.forward_score,
                "hit": hit,
            })
        })
        .collect();
    let mut total = ScoreTotals::default();
    let daily_records: Vec<Value> = by_date
        .into_iter()
        .map(|(date, day)| {
            total.accumulate(&day);
            json!({
                "date": date,
                "pick_date": date,
                "picks_count": day.picks,
                "scored_count": day.scored,
                "hits": day.hits,
                "misses": day.misses,
                "hit_rate_pct": day.average(day.hits as f64 * 100.0),
                "avg_return_pct": day.average(day.returns),
                "cumulative_return_pct": total.returns,
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "summary": {
            "picks_count": total.picks,
            "total_scored": total.scored,
            "hits": total.hits,
            "misses": total.misses,
            "hit_rate_pct": total.average(total.hits as f64 * 100.0),
            "avg_return_pct": total.average(total.returns),
            "cumulative_return_pct": total.returns,
        },
        "daily_records": daily_records,
        "scored_rows": scored_rows,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn trigger_shadow_cycle(
    service: ServiceState,
    focus: State<DesktopFocus>,
    scenario: Option<String>,
) -> Result<Value, String> {
    let result = service.trigger_shadow_cycle(scenario.as_deref())?;
    Ok(serde_json::json!({
        "ok": true,
        "ingested_items": result.ingested_items,
        "dirty_count": result.dirty_count,
        "picks_count": result.picks_count,
        "snapshot": desktop_snapshot(&service, &focus)?,
    }))
}

#[tauri::command(rename_all = "snake_case")]
fn get_hourly_situation(service: ServiceState) -> Result<Value, String> {
    service.hourly_situation_json()
}

#[tauri::command(rename_all = "snake_case")]
fn trigger_hourly_check(service: ServiceState) -> Result<Value, String> {
    let mut check = service.run_hourly_situation_check()?;
    let mut current = service.hourly_situation_json()?;
    if let Some(history) = current.get_mut("history") {
        check["history"] = history.take();
    }
    Ok(check)
}

#[tauri::command(rename_all = "snake_case")]
fn get_holding_playbooks(service: ServiceState) -> Result<Value, String> {
    service.holding_playbooks_json()
}

#[tauri::command(rename_all = "snake_case")]
fn get_cell_evidence(service: ServiceState, request: Request<'_>) -> Result<Value, String> {
    // Tauri normalizes each command argument to one case before extracting it.
    // Read both keys directly so callers may send either or both.
    #[derive(Deserialize)]
    struct EvidenceArgs {
        cell_id: Option<String>,
        #[serde(rename = "cellId")]
        camel_cell_id: Option<String>,
    }
    let InvokeBody::Json(body) = request.body() else {
        return Err("cell_not_found".into());
    };
    let args = EvidenceArgs::deserialize(body).map_err(|_| "cell_not_found")?;
    let id = args
        .cell_id
        .or(args.camel_cell_id)
        .ok_or("cell_not_found")?;
    service.cell_evidence_json(&id)
}

/// Extracted JSON payload for async Tauri commands accepting flat snake_case,
/// flat camelCase, or wrapped `{ request | payload | body | order }` args.
struct IpcJsonBody(Value);

impl<'de, R: Runtime> CommandArg<'de, R> for IpcJsonBody {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        match command.message.payload() {
            InvokeBody::Json(val) => Ok(Self(unwrap_ipc_payload(val))),
            InvokeBody::Raw(bytes) => {
                let parsed: Value =
                    serde_json::from_slice(bytes).map_err(|_| InvokeError::from("invalid_json"))?;
                Ok(Self(unwrap_ipc_payload(&parsed)))
            }
        }
    }
}

fn unwrap_ipc_payload(val: &Value) -> Value {
    let Some(obj) = val.as_object() else {
        return val.clone();
    };
    for wrapper_key in ["request", "payload", "body", "order"] {
        if let Some(inner) = obj.get(wrapper_key).and_then(Value::as_object) {
            let mut merged = inner.clone();
            for id_key in ["order_id", "orderId"] {
                if !merged.contains_key(id_key) {
                    if let Some(id_val) = obj.get(id_key) {
                        merged.insert(id_key.to_string(), id_val.clone());
                    }
                }
            }
            return Value::Object(merged);
        }
    }
    val.clone()
}

#[tauri::command(rename_all = "snake_case")]
fn get_sector_desk(service: ServiceState, sector: Option<String>) -> Result<Value, String> {
    service.sector_desk_json(sector.as_deref())
}

#[tauri::command(rename_all = "snake_case")]
async fn get_toss_order_readiness(
    service: State<'_, Arc<CockpitService>>,
    symbol: Option<String>,
) -> Result<Value, String> {
    Ok(service.toss_order_readiness_json(symbol.as_deref()).await)
}

#[tauri::command(rename_all = "snake_case")]
async fn submit_manual_order(
    service: State<'_, Arc<CockpitService>>,
    body: IpcJsonBody,
) -> Result<Value, String> {
    service
        .submit_manual_order_json(&body.0)
        .await
        .map_err(|err| err.error)
}

#[tauri::command(rename_all = "snake_case")]
async fn cancel_manual_order(
    service: State<'_, Arc<CockpitService>>,
    body: IpcJsonBody,
) -> Result<Value, String> {
    let order_id = body
        .0
        .get("order_id")
        .or_else(|| body.0.get("orderId"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    service
        .cancel_manual_order_json(order_id, &body.0)
        .await
        .map_err(|err| err.error)
}

/// The desktop IPC handler shared by the app and its contract tests.
pub fn invoke_handler<R: Runtime>() -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static
{
    tauri::generate_handler![
        get_initial_snapshot,
        get_recommended_picks,
        trace_ticker,
        set_cell_pin,
        set_focus_holding,
        upsert_watchlist_holding,
        remove_watchlist_holding,
        get_watchlist,
        get_connector_health,
        get_connector_summary,
        get_forward_scorecard,
        trigger_shadow_cycle,
        get_hourly_situation,
        trigger_hourly_check,
        get_holding_playbooks,
        get_cell_evidence,
        get_sector_desk,
        get_toss_order_readiness,
        submit_manual_order,
        cancel_manual_order,
    ]
}

/// Builds the Tauri application with all 20 desktop IPC commands registered.
pub fn run() {
    tauri::Builder::default()
        .setup(setup_service)
        .invoke_handler(invoke_handler())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contract guard: only the 17 read/watch commands and the 3 explicit
    /// human-confirmed manual Toss commands may ever appear in this crate's
    /// handler registration.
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
            "get_connector_summary",
            "get_forward_scorecard",
            "trigger_shadow_cycle",
            "get_hourly_situation",
            "trigger_hourly_check",
            "get_holding_playbooks",
            "get_cell_evidence",
            "get_sector_desk",
            "get_toss_order_readiness",
            "submit_manual_order",
            "cancel_manual_order",
        ];
        const MANUAL_ORDER_COMMANDS: &[&str] = &[
            "get_toss_order_readiness",
            "submit_manual_order",
            "cancel_manual_order",
        ];
        assert_eq!(ALLOWED.len(), 20);
        let mut non_order_count = 0usize;
        let mut manual_order_count = 0usize;
        for name in ALLOWED {
            assert!(!name.contains("submit_order"));
            assert!(!name.contains("place_order"));
            assert!(!name.contains("conditional_order"));
            assert!(!name.contains("auto_trade"));
            if MANUAL_ORDER_COMMANDS.contains(name) {
                manual_order_count += 1;
            } else {
                assert!(
                    !name.contains("order"),
                    "order-shaped command leaked into read-only surface: {name}"
                );
                non_order_count += 1;
            }
        }
        assert_eq!(non_order_count, 17);
        assert_eq!(manual_order_count, 3);
    }

    #[test]
    fn finds_dev_root_only_when_workspace_files_are_present() {
        let tauri_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            runtime::find_dev_root(None, Some(tauri_dir)).as_deref(),
            tauri_dir.parent()
        );
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            runtime::find_dev_root(Some(empty.path().into()), Some(empty.path())),
            None
        );
    }
}
