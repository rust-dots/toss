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

use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use cockpit_core::db::DirtyCellRow;
use cockpit_engine::breaking::{
    BreakingFlashVerdict, JarvisCommandBriefing, TICK_BREAKING_FLASHES_LIMIT,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

use crate::service::{CockpitService, ManualOrderServiceError, BROADCAST_INTERVAL_MS};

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

/// Optional query params for `GET /api/picks`.
#[derive(Debug, Deserialize, Default)]
struct PicksQuery {
    date: Option<String>,
}

/// Optional query params for `GET /api/sector-desk`.
#[derive(Debug, Deserialize, Default)]
struct SectorDeskQuery {
    sector: Option<String>,
}

/// Optional query params for `GET /api/toss/order-readiness` and
/// `GET /api/toss/sellable-quantity`.
#[derive(Debug, Deserialize, Default)]
struct TossSymbolQuery {
    symbol: Option<String>,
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
    /// Market quote mode (`"LIVE_TOSS"` | `"PUBLIC_KRX"` | `"SHADOW"`).
    pub market_data_mode: String,
    /// Whether DART freshness gate currently permits new `BUY` picks.
    pub dart_fresh: bool,
    /// Age of last DART/KIND success in seconds (when known).
    pub dart_age_sec: Option<i64>,
    /// DART fail-closed switch state.
    pub dart_fail_closed: bool,
    /// Monotonic revision of recommended picks.
    pub picks_revision: u64,
    /// Total ingested evidence signals (`raw_item_signals`).
    pub ingested_count: i64,
    /// Active picks count for today.
    pub picks_count: usize,
    /// Dirty cell ids drained this tick (the diff).
    pub dirty_cells: Vec<DirtyCellDto>,
    /// Watchlist alert summary (object when active, `[]` when calm).
    pub watchlist_alert: Value,
    /// Picks reference (`{ date, count }`).
    pub picks_ref: Value,
    /// JARVIS executive command briefing (read-only).
    pub jarvis_briefing: Option<JarvisCommandBriefing>,
    /// Top real-time breaking-news stock selection verdicts (up to 8).
    pub breaking_flashes: Vec<BreakingFlashVerdict>,
    /// Quiet-board connector summary. Set on dirty ticks only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connectors_summary: Option<Value>,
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
            let _ = service.sync_pick_lifecycle();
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
            let watchlist_alert = service.evaluate_and_persist_watchlist_alerts();
            let today = service.today_compact();
            let (picks_count, ingested_count) = {
                let db = service.db.lock().unwrap();
                let picks_count = db
                    .list_rich_picks_for_date(&today)
                    .map(|p| p.len())
                    .unwrap_or(0);
                let ingested_count = db.count_raw_item_signals().unwrap_or(0);
                (picks_count, ingested_count)
            };
            let market_data_mode = service.market_data_mode.lock().unwrap().clone();
            let picks_revision = service.picks_revision.load(Ordering::SeqCst);
            let (jarvis_briefing, mut breaking_flashes) = service.compute_breaking_and_jarvis();
            breaking_flashes.truncate(TICK_BREAKING_FLASHES_LIMIT);
            let msg = TickMessage {
                msg_type: "cockpit:tick".to_string(),
                tick_seq: seq.fetch_add(1, Ordering::SeqCst),
                ts_ms: service.now_utc().timestamp_millis(),
                kst_phase: service.kst_phase_name(),
                market_data_mode,
                dart_fresh: fresh,
                dart_age_sec: age,
                dart_fail_closed: !fresh,
                picks_revision,
                ingested_count,
                picks_count,
                dirty_cells: dtos,
                watchlist_alert,
                picks_ref: json!({
                    "date": today,
                    "count": picks_count,
                }),
                jarvis_briefing: Some(jarvis_briefing),
                breaking_flashes,
                connectors_summary: Some(service.connectors_summary_json()),
            };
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

/// Maps a [`ManualOrderServiceError`] into an Axum HTTP response.
fn manual_order_error_response(err: ManualOrderServiceError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(err.into_json_body())).into_response()
}

/// `GET /api/snapshot`.
async fn snapshot(State(state): State<AppState>) -> Response {
    Json(state.service.snapshot_json()).into_response()
}

/// `GET /api/picks`.
async fn picks(State(state): State<AppState>, Query(query): Query<PicksQuery>) -> Response {
    let _ = state.service.sync_pick_lifecycle();
    let today = state.service.today_compact();
    let date = query
        .date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&today);
    if date == today {
        let picks = state.service.picks_json_value();
        return Json(json!({ "ok": true, "pick_date": today, "picks": picks })).into_response();
    }
    let rows = state
        .service
        .db
        .lock()
        .unwrap()
        .list_rich_picks_for_date(date)
        .unwrap_or_default();
    let picks: Vec<Value> = rows
        .into_iter()
        .map(|p| {
            let trace_cells: Vec<&str> = p
                .evidence_cells
                .split(',')
                .filter(|s| !s.is_empty())
                .collect();
            json!({
                "id": p.id,
                "pick_date": p.pick_date,
                "rank_no": p.rank,
                "ticker": p.ticker,
                "name_ko": p.company_name,
                "jev_action": p.verdict,
                "trace_cells": trace_cells,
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
        .collect();
    Json(json!({ "ok": true, "pick_date": date, "picks": picks })).into_response()
}

/// `GET /api/situation/hourly`.
async fn situation_hourly(State(state): State<AppState>) -> Response {
    match state.service.hourly_situation_json() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `POST /api/situation/check`.
async fn situation_check(State(state): State<AppState>) -> Response {
    match state.service.run_hourly_situation_check() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/holdings/playbooks`.
async fn holdings_playbooks(State(state): State<AppState>) -> Response {
    match state.service.holding_playbooks_json() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/breaking`.
async fn breaking(State(state): State<AppState>) -> Response {
    Json(state.service.breaking_and_jarvis_json()).into_response()
}

/// `GET /api/sector-desk`.
async fn sector_desk(
    State(state): State<AppState>,
    Query(query): Query<SectorDeskQuery>,
) -> Response {
    match state.service.sector_desk_json(query.sector.as_deref()) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) if e == "invalid_sector" => error_json(StatusCode::BAD_REQUEST, &e),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/toss/order-readiness`.
async fn toss_order_readiness(
    State(state): State<AppState>,
    Query(query): Query<TossSymbolQuery>,
) -> Response {
    Json(
        state
            .service
            .toss_order_readiness_json(query.symbol.as_deref())
            .await,
    )
    .into_response()
}

/// `GET /api/toss/buying-power`.
async fn toss_buying_power(State(state): State<AppState>) -> Response {
    match state.service.toss_buying_power_json().await {
        Ok(payload) => Json(payload).into_response(),
        Err(err) => manual_order_error_response(err),
    }
}

/// `GET /api/toss/sellable-quantity`.
async fn toss_sellable_quantity(
    State(state): State<AppState>,
    Query(query): Query<TossSymbolQuery>,
) -> Response {
    match state
        .service
        .toss_sellable_quantity_json(query.symbol.as_deref())
        .await
    {
        Ok(payload) => Json(payload).into_response(),
        Err(err) => manual_order_error_response(err),
    }
}

/// `POST /api/toss/manual-orders`.
async fn toss_submit_manual_order(
    State(state): State<AppState>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Json(payload) = match body {
        Ok(json) => json,
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid_json"),
    };
    match state.service.submit_manual_order_json(&payload).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => manual_order_error_response(err),
    }
}

/// `POST /api/toss/manual-orders/:order_id/cancel`.
async fn toss_cancel_manual_order(
    State(state): State<AppState>,
    Path(order_id): Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Json(payload) = match body {
        Ok(json) => json,
        Err(JsonRejection::MissingJsonContentType(_)) => Json(json!({})),
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid_json"),
    };
    match state
        .service
        .cancel_manual_order_json(&order_id, &payload)
        .await
    {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => manual_order_error_response(err),
    }
}

/// `GET /api/cells/:cell_id/evidence`.
async fn cell_evidence(State(state): State<AppState>, Path(cell_id): Path<String>) -> Response {
    match state.service.cell_evidence_json(&cell_id) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) if e == "cell_not_found" => error_json(StatusCode::BAD_REQUEST, &e),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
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
    match state.service.apply_cell_pin(cell_id, weight) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) if matches!(e.as_str(), "cell_not_found" | "invalid_weight") => {
            error_json(StatusCode::BAD_REQUEST, &e)
        }
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `POST /api/focus-holding`.
async fn focus_holding(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let code = body
        .get("code")
        .or_else(|| body.get("ticker"))
        .or_else(|| body.get("tickers").and_then(|v| v.as_array()?.first()))
        .and_then(Value::as_str);
    match state.service.set_focus_holding_json(code) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/watchlist`.
async fn watchlist_get(State(state): State<AppState>) -> Response {
    match state.service.watchlist_json() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `POST /api/watchlist`.
async fn watchlist_post(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match state.service.upsert_holding_json(&body) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) if matches!(e.as_str(), "ticker_required" | "invalid_kind") => {
            error_json(StatusCode::BAD_REQUEST, &e)
        }
        Err(e) if e == "holding_not_found" => error_json(StatusCode::NOT_FOUND, &e),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `DELETE /api/watchlist/:id`.
async fn watchlist_delete(State(state): State<AppState>, Path(id): Path<i64>) -> Response {
    match state.service.remove_holding_json(id) {
        Ok(payload) => Json(payload).into_response(),
        Err(e) if e == "holding_not_found" => error_json(StatusCode::NOT_FOUND, &e),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/health/summary` from the in-memory connector cache.
async fn health_summary(State(state): State<AppState>) -> Json<Value> {
    Json(state.service.connectors_summary_json())
}

/// `GET /api/health/connectors`.
async fn health_connectors(State(state): State<AppState>) -> Response {
    match state.service.connector_health_json() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// `GET /api/scorecard`.
async fn scorecard(State(state): State<AppState>) -> Response {
    match state.service.forward_scorecard_json() {
        Ok(payload) => Json(payload).into_response(),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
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
        .route("/api/situation/hourly", get(situation_hourly))
        .route("/api/situation/check", post(situation_check))
        .route("/api/holdings/playbooks", get(holdings_playbooks))
        .route("/api/breaking", get(breaking))
        .route("/api/sector-desk", get(sector_desk))
        .route("/api/toss/order-readiness", get(toss_order_readiness))
        .route("/api/toss/buying-power", get(toss_buying_power))
        .route("/api/toss/sellable-quantity", get(toss_sellable_quantity))
        .route("/api/toss/manual-orders", post(toss_submit_manual_order))
        .route(
            "/api/toss/manual-orders/:order_id/cancel",
            post(toss_cancel_manual_order),
        )
        .route("/api/cells/:cell_id/evidence", get(cell_evidence))
        .route("/api/trace/:code", get(trace))
        .route("/api/pin", post(pin))
        .route("/api/focus-holding", post(focus_holding))
        .route("/api/watchlist", get(watchlist_get).post(watchlist_post))
        .route("/api/watchlist/:id", delete(watchlist_delete))
        .route("/api/health/connectors", get(health_connectors))
        .route("/api/health/summary", get(health_summary))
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
