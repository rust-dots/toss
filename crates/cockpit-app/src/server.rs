//! Axum HTTP + WebSocket server for the cockpit app.
//!
//! Serves the 13-endpoint JSON contract consumed by
//! `scripts/verify_e2e_cockpit.mjs` and broadcasts 4Hz dirty-cell diff
//! ticks on `GET /ws`.
//!
//! **Zero order surface**: `ANY /api/orders` and `/api/orders/*` always
//! return HTTP 403 `{"ok":false,"error":"order_submission_disabled"}`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use cockpit_core::db::DirtyCellRow;
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::service::{CockpitService, BROADCAST_INTERVAL_MS};

/// Shared server state.
#[derive(Clone)]
pub struct AppState {
    /// The cockpit runtime service.
    pub service: Arc<CockpitService>,
    /// WS tick broadcaster (dirty-cell diffs).
    pub tick_tx: tokio::sync::broadcast::Sender<TickMessage>,
    /// Monotonic tick sequence.
    pub tick_seq: Arc<AtomicU64>,
}

/// One `cockpit:tick` WS message payload.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TickMessage {
    /// Constant `"cockpit:tick"`.
    #[serde(rename = "type")]
    pub msg_type: String,
    /// Monotonic tick sequence.
    pub tick_seq: u64,
    /// Epoch milliseconds.
    pub ts_ms: i64,
    /// KST market phase (`active`/...).
    pub kst_phase: &'static str,
    /// DART fail-closed switch state.
    pub dart_fail_closed: bool,
    /// Dirty cell ids drained this tick (the diff).
    pub dirty_cells: Vec<DirtyCellDto>,
    /// Watchlist alert summary (may be empty).
    pub watchlist_alert: Value,
    /// Picks reference (`{ date, count }`).
    pub picks_ref: Value,
}

/// One dirty cell in a tick.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DirtyCellDto {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Attention score in [0,1].
    pub attention_score: f64,
    /// Polarity in [-1,1].
    pub polarity: f64,
    /// Color class.
    pub color: String,
    /// Independent sources (`U`).
    pub independent_sources: i64,
    /// Distinct categories (`K`).
    pub categories: i64,
    /// Velocity 5m (`V5m`).
    pub velocity_5m: i64,
    /// Mine flag (`1` for C09-06/07).
    pub is_mine: i64,
    /// Pin weight.
    pub w_pin: f64,
}

/// Creates the WS broadcaster + background 4Hz dirty-cell diff loop.
pub fn spawn_broadcaster(state: AppState) {
    let tx = state.tick_tx.clone();
    let service = state.service.clone();
    let seq = state.tick_seq.clone();
    tokio::spawn(async move {
        let mut interval =
            tokio::time::interval(std::time::Duration::from_millis(BROADCAST_INTERVAL_MS));
        loop {
            interval.tick().await;
            let dtos: Vec<DirtyCellDto> = {
                let db = service.db.lock().unwrap();
                let dirty = match db.take_dirty_cells() {
                    Ok(rows) => rows,
                    Err(e) => {
                        tracing::warn!("take_dirty_cells failed: {e}");
                        continue;
                    }
                };
                if dirty.is_empty() {
                    continue;
                }
                let full_by_id: std::collections::HashMap<String, cockpit_core::FullCellStateRow> =
                    db.list_all_cell_states()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|c| (c.cell_id.clone(), c))
                        .collect();
                dirty
                    .iter()
                    .map(|row| dirty_cell_dto(full_by_id.get(&row.cell_id), row))
                    .collect()
            };
            let (age, fresh) = service.dart_state();
            let msg = TickMessage {
                msg_type: "cockpit:tick".to_string(),
                tick_seq: seq.fetch_add(1, Ordering::SeqCst),
                ts_ms: chrono::Utc::now().timestamp_millis(),
                kst_phase: service.kst_phase_name(),
                dart_fail_closed: !fresh,
                dirty_cells: dtos,
                watchlist_alert: json!([]),
                picks_ref: json!({
                    "date": crate::service::kst_today_compact(),
                    "count": service.db.lock().unwrap().list_rich_picks_for_date(&crate::service::kst_today_compact())
                        .map(|p| p.len())
                        .unwrap_or(0),
                }),
            };
            let _ = age;
            let _ = tx.send(msg);
        }
    });
}

/// Maps a DB dirty row + live `FullCellStateRow` to its WS DTO.
fn dirty_cell_dto(
    full: Option<&cockpit_core::FullCellStateRow>,
    row: &DirtyCellRow,
) -> DirtyCellDto {
    if let Some(full) = full {
        return DirtyCellDto {
            cell_id: full.cell_id.clone(),
            attention_score: full.attention_score,
            polarity: full.polarity,
            color: full.color.clone(),
            independent_sources: full.independent_sources,
            categories: full.categories,
            velocity_5m: full.velocity_5m,
            is_mine: full.is_mine,
            w_pin: full.w_pin,
        };
    }
    DirtyCellDto {
        cell_id: row.cell_id.clone(),
        attention_score: 0.0,
        polarity: 0.0,
        color: "dark_glass".to_string(),
        independent_sources: 0,
        categories: 0,
        velocity_5m: 0,
        is_mine: 0,
        w_pin: row.w_pin,
    }
}

/// Error body helper.
fn error_json(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "ok": false, "error": error }))).into_response()
}

/// `GET /api/snapshot`.
async fn snapshot(State(state): State<AppState>) -> Response {
    let service = &state.service;
    let cells: Vec<Value> = service
        .db
        .lock()
        .unwrap()
        .list_all_cell_states()
        .unwrap_or_default()
        .iter()
        .map(|c| {
            json!({
                "cell_id": c.cell_id,
                "attention_score": c.attention_score,
                "polarity": c.polarity,
                "color": c.color,
                "independent_sources": c.independent_sources,
                "categories": c.categories,
                "velocity_5m": c.velocity_5m,
                "updated_at": c.updated_at,
                "w_pin": c.w_pin,
                "dirty": c.dirty,
                "is_mine": c.is_mine,
                "focus_tickers": c.focus_tickers,
            })
        })
        .collect();
    let health = service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .unwrap_or_default();
    let tracker_health = summarize_health(&health);
    let (dart_age, dart_ok) = service.dart_state();
    let picks = service
        .db
        .lock()
        .unwrap()
        .list_rich_picks_for_date(&crate::service::kst_today_compact())
        .map(|p| picks_json(&p))
        .unwrap_or_default();
    let holdings = service
        .db
        .lock()
        .unwrap()
        .list_active_watchlist()
        .unwrap_or_default();
    Json(json!({
        "ok": true,
        "ts_ms": chrono::Utc::now().timestamp_millis(),
        "phase": service.kst_phase_name(),
        "kst_phase": service.kst_phase_name(),
        "dart_fresh_sec": dart_age,
        "dart_fail_closed": !dart_ok,
        "cells": cells,
        "picks": picks,
        "holdings": holdings_json(&holdings),
        "connectors_summary": tracker_health,
    }))
    .into_response()
}

/// Summarizes connector health into the snapshot counters.
fn summarize_health(rows: &[cockpit_core::ConnectorHealthRow]) -> Value {
    let total = rows.len();
    let ok = rows
        .iter()
        .filter(|r| r.circuit_state == "CLOSED" && r.key_configured == 1)
        .count();
    let waiting_key = rows.iter().filter(|r| r.key_configured == 0).count();
    let degraded = total.saturating_sub(ok + waiting_key);
    json!({ "total": total, "ok": ok, "degraded": degraded, "waiting_key": waiting_key })
}

/// `GET /api/picks`.
async fn picks(State(state): State<AppState>) -> Response {
    let date = crate::service::kst_today_compact();
    let rows = state
        .service
        .db
        .lock()
        .unwrap()
        .list_rich_picks_for_date(&date)
        .unwrap_or_default();
    Json(json!({ "ok": true, "pick_date": date, "picks": picks_json(&rows) })).into_response()
}

/// Maps rich pick rows to the API JSON contract.
fn picks_json(rows: &[cockpit_core::RichRecommendedPick]) -> Vec<Value> {
    rows.iter()
        .map(|p| {
            json!({
                "id": p.id,
                "pick_date": p.pick_date,
                "rank_no": p.rank,
                "ticker": p.ticker,
                "name_ko": p.company_name,
                "jev_action": p.verdict,
                "trace_cells": p.evidence_cells.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
                "catalyst_summary_ko": p.catalyst_summary_ko,
                "entry_price_guide": p.reference_price_low,
                "take_profit_guide": p.take_profit_guide,
                "stop_loss_guide": p.stop_loss_guide,
                "confidence": p.confidence,
                "dart_fresh": p.dart_fresh,
                "gate_ok": p.gate_ok,
                "mine_cells_clear": p.mine_cells_clear,
                "status": p.status,
                "forward_score": p.forward_score,
                "scored_at": p.scored_at,
                "scored_result": p.scored_result,
            })
        })
        .collect()
}

/// `GET /api/trace/:code`.
async fn trace(State(state): State<AppState>, Path(code): Path<String>) -> Response {
    let result = state.service.trace(&code);
    if result.cause_cells.is_empty() && result.flows.is_empty() {
        return error_json(StatusCode::NOT_FOUND, "ticker_not_found");
    }
    Json(json!({
        "ok": true,
        "ticker": result.ticker,
        "name_ko": result.name_ko,
        "cause_cells": result.cause_cells,
        "risk_cells": result.risk_cells,
        "flows": result.flows,
    }))
    .into_response()
}

/// `POST /api/pin`.
async fn pin(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(cell_id) = body.get("cell_id").and_then(Value::as_str) else {
        return error_json(StatusCode::BAD_REQUEST, "cell_not_found");
    };
    let Some(weight) = body.get("weight").and_then(Value::as_f64) else {
        return error_json(StatusCode::BAD_REQUEST, "invalid_weight");
    };
    if !matches!(weight, w if (w - 0.0).abs() < f64::EPSILON || (w - 1.0).abs() < f64::EPSILON || (w - 2.0).abs() < f64::EPSILON)
    {
        return error_json(StatusCode::BAD_REQUEST, "invalid_weight");
    }
    let known = state
        .service
        .db
        .lock()
        .unwrap()
        .get_cell_state(cell_id)
        .ok()
        .flatten()
        .is_some();
    if !known {
        return error_json(StatusCode::BAD_REQUEST, "cell_not_found");
    }
    let now = chrono::Utc::now();
    if state
        .service
        .db
        .lock()
        .unwrap()
        .set_cell_pin(cell_id, weight, now)
        .is_err()
    {
        return error_json(StatusCode::INTERNAL_SERVER_ERROR, "pin_failed");
    }
    let picks = state.service.recalculate_picks().unwrap_or(0);
    Json(json!({
        "ok": true,
        "cell_id": cell_id,
        "w_pin": weight,
        "recalculated_picks_count": picks,
    }))
    .into_response()
}

/// `POST /api/focus-holding`.
async fn focus_holding(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let code = body
        .get("code")
        .or_else(|| body.get("ticker"))
        .or_else(|| body.get("tickers").and_then(|v| v.as_array()?.first()))
        .and_then(Value::as_str);
    let risk_cells: Vec<String> = code
        .and_then(|c| state.service.ticker_entries.iter().find(|t| t.ticker == c))
        .map(|t| t.risk_cells.clone())
        .unwrap_or_default();
    if let Some(code) = code {
        let now_iso = chrono::Utc::now().to_rfc3339();
        let _ =
            state
                .service
                .db
                .lock()
                .unwrap()
                .set_focus_tickers(Some(code), &risk_cells, &now_iso);
    }
    let ticker = code.unwrap_or("");
    Json(json!({
        "ok": true,
        "ticker": ticker,
        "risk_cells": risk_cells,
    }))
    .into_response()
}

/// `GET /api/watchlist`.
async fn watchlist_get(State(state): State<AppState>) -> Response {
    let rows = state
        .service
        .db
        .lock()
        .unwrap()
        .list_active_watchlist()
        .unwrap_or_default();
    Json(json!({ "ok": true, "holdings": holdings_json(&rows) })).into_response()
}

/// Maps watchlist rows to the API JSON contract.
fn holdings_json(rows: &[cockpit_core::WatchlistHolding]) -> Vec<Value> {
    rows.iter()
        .map(|h| {
            json!({
                "id": h.id,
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
                "active": h.active,
            })
        })
        .collect()
}

/// `POST /api/watchlist`.
async fn watchlist_post(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let Some(ticker) = body.get("ticker").and_then(Value::as_str) else {
        return error_json(StatusCode::BAD_REQUEST, "ticker_required");
    };
    let name_ko = body
        .get("name_ko")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            state
                .service
                .ticker_entries
                .iter()
                .find(|t| t.ticker == ticker)
                .map(|t| t.name_ko.clone())
        })
        .unwrap_or_else(|| ticker.to_string());
    let kind = body
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("WATCH")
        .to_uppercase();
    if kind != "HOLDING" && kind != "WATCH" {
        return error_json(StatusCode::BAD_REQUEST, "invalid_kind");
    }
    let quantity = body.get("quantity").and_then(Value::as_i64);
    let avg_price = body.get("avg_price").and_then(Value::as_f64);
    let notes = body.get("notes").and_then(Value::as_str);
    let risk_cells: Vec<String> = state
        .service
        .ticker_entries
        .iter()
        .find(|t| t.ticker == ticker)
        .map(|t| t.risk_cells.clone())
        .unwrap_or_default();
    let now_iso = chrono::Utc::now().to_rfc3339();
    let holding = state.service.db.lock().unwrap().upsert_watchlist_holding(
        ticker,
        &name_ko,
        &kind,
        quantity,
        avg_price,
        &risk_cells,
        notes,
        &now_iso,
    );
    match holding {
        Ok(h) => Json(json!({
            "ok": true,
            "id": h.id,
            "ticker": h.ticker,
            "risk_cells": risk_cells,
            "alert_level": h.alert_level,
        }))
        .into_response(),
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "upsert_failed"),
    }
}

/// `DELETE /api/watchlist/:id`.
async fn watchlist_delete(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    let now_iso = chrono::Utc::now().to_rfc3339();
    match state
        .service
        .db
        .lock()
        .unwrap()
        .remove_watchlist_holding(id, &now_iso)
    {
        Ok(true) => Json(json!({ "ok": true, "id": id, "active": 0 })).into_response(),
        Ok(false) => error_json(StatusCode::NOT_FOUND, "holding_not_found"),
        Err(_) => error_json(StatusCode::INTERNAL_SERVER_ERROR, "remove_failed"),
    }
}

/// `GET /api/health/connectors`.
async fn health_connectors(State(state): State<AppState>) -> Response {
    let rows = state
        .service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .unwrap_or_default();
    let connectors: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "site_id": r.site_id,
                "category": r.category,
                "route_tier": r.route_tier,
                "feasibility": r.feasibility,
                "circuit_state": r.circuit_state,
                "consecutive_failures": r.consecutive_failures,
                "last_success_at": r.last_success_at,
                "last_failure_at": r.last_failure_at,
                "last_latency_ms": r.last_latency_ms,
                "tokens_available": r.tokens_available,
                "bucket_per_min": r.bucket_per_min,
                "key_configured": r.key_configured,
                "fallback_site_id": r.fallback_site_id,
            })
        })
        .collect();
    let dart_last_ok_at = rows.iter().filter_map(|r| r.dart_last_ok_at.clone()).max();
    let dart_fail_closed = rows.iter().any(|r| r.dart_fail_closed == 1);
    Json(json!({
        "ok": true,
        "dart_last_ok_at": dart_last_ok_at,
        "dart_fail_closed": dart_fail_closed,
        "connectors": connectors,
    }))
    .into_response()
}

/// `GET /api/scorecard`.
async fn scorecard(State(state): State<AppState>) -> Response {
    let rows = state
        .service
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
        let (ret, hit, close) = parsed
            .map(|v| {
                (
                    v.get("forward_return_pct")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    v.get("hit").and_then(Value::as_bool).unwrap_or(false),
                    v.get("close_price").and_then(Value::as_f64).unwrap_or(0.0),
                )
            })
            .unwrap_or((0.0, false, 0.0));
        if scored_result.contains("SCORED") {
            total_scored += 1;
            sum_return += ret;
            if hit {
                hits += 1;
            } else if matches!(p.verdict.as_str(), "BUY" | "ROTATE") {
                misses += 1;
            }
        }
        daily_records.push(json!({
            "pick_date": p.pick_date,
            "rank_no": p.rank,
            "ticker": p.ticker,
            "name_ko": p.company_name,
            "jev_action": p.verdict,
            "status": p.status,
            "entry_price_guide": p.reference_price_low,
            "close_price_ref": close,
            "forward_return_pct": ret,
            "forward_score": p.forward_score,
            "hit": hit,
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
    Json(json!({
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
    .into_response()
}

/// `POST /api/replay/trigger`.
async fn replay_trigger(State(state): State<AppState>, body: Option<Json<Value>>) -> Response {
    let scenario = body.map(|Json(v)| v).and_then(|v| {
        v.get("scenario")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    match state.service.trigger_shadow_cycle(scenario.as_deref()) {
        Ok(result) => Json(json!({
            "ok": true,
            "ingested_items": result.ingested_items,
            "dirty_count": result.dirty_count,
            "picks_count": result.picks_count,
        }))
        .into_response(),
        Err(e) => error_json(StatusCode::BAD_REQUEST, &e),
    }
}

/// `ANY /api/orders` + `/api/orders/*rest`: structural order-surface block.
async fn orders_forbidden() -> Response {
    error_json(StatusCode::FORBIDDEN, "order_submission_disabled")
}

/// `GET /ws`: WebSocket upgrade.
async fn ws_handler(State(state): State<AppState>, upgrade: WebSocketUpgrade) -> Response {
    let rx = state.tick_tx.subscribe();
    upgrade.on_upgrade(move |socket| async move { ws_loop(socket, rx).await })
}

/// Forwards broadcast ticks to one WS client.
async fn ws_loop(mut socket: WebSocket, mut rx: tokio::sync::broadcast::Receiver<TickMessage>) {
    loop {
        match rx.recv().await {
            Ok(msg) => match serde_json::to_string(&msg) {
                Ok(text) => {
                    if socket.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            },
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Builds the full router (state injected).
pub fn build_router(state: AppState) -> Router {
    let mut app = Router::new()
        .route("/api/snapshot", get(snapshot))
        .route("/api/picks", get(picks))
        .route("/api/trace/:code", get(trace))
        .route("/api/pin", post(pin))
        .route("/api/focus-holding", post(focus_holding))
        .route("/api/watchlist", get(watchlist_get).post(watchlist_post))
        .route("/api/watchlist/:id", delete(watchlist_delete))
        .route("/api/health/connectors", get(health_connectors))
        .route("/api/scorecard", get(scorecard))
        .route("/api/replay/trigger", post(replay_trigger))
        .route("/api/shadow-cycle/run", post(replay_trigger))
        .route("/ws", get(ws_handler))
        .route("/api/orders", any(orders_forbidden))
        .route("/api/orders/*rest", any(orders_forbidden))
        .layer(CorsLayer::permissive())
        .with_state(state.clone());
    // Static UI when `ui/dist` exists.
    let dist = state.service.root.join("ui").join("dist");
    if dist.is_dir() {
        let serve = ServeDir::new(&dist).not_found_service(ServeFile::new(dist.join("index.html")));
        app = app.fallback_service(serve);
    } else {
        app = app.fallback_service(get(ui_fallback));
    }
    app
}

/// Placeholder index when `ui/dist` is missing (E2E step 10 needs HTML).
async fn ui_fallback() -> Response {
    (
        StatusCode::OK,
        [("content-type", "text/html; charset=utf-8")],
        "<!DOCTYPE html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>Cockpit</title></head><body><div id=\"app\"></div></body></html>",
    )
        .into_response()
}

/// Binds `addr` and serves the router + 4Hz broadcaster until shutdown.
pub async fn serve(state: AppState, addr: std::net::SocketAddr) -> Result<(), std::io::Error> {
    spawn_broadcaster(state.clone());
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("cockpit server listening on http://{addr}");
    axum::serve(listener, build_router(state)).await
}

/// Test hook: spawns only the 4Hz broadcaster (tests run their own HTTP
/// listener on an ephemeral port).
#[doc(hidden)]
pub fn spawn_broadcaster_for_tests(state: AppState) {
    spawn_broadcaster(state);
}
