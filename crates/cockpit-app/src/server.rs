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
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use cockpit_core::db::DirtyCellRow;
use cockpit_core::CellCollectionTruth;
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

/// Optional query params for `GET /api/v1/account/summary`.
#[derive(Debug, Deserialize, Default)]
struct AccountSummaryQuery {
    refresh: Option<String>,
}

fn account_summary_force(refresh: Option<&str>) -> bool {
    matches!(
        refresh
            .map(str::trim)
            .map(|value| value.to_ascii_lowercase())
            .as_deref(),
        Some("1") | Some("true")
    )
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
    /// `VERIFIED_LIVE` or `ERROR`.
    pub collection_status: cockpit_core::CollectionStatus,
    /// Compact Korean label.
    pub collection_error: Option<String>,
    /// Machine reason code.
    pub error_reason_code: Option<String>,
    /// Sources that verified the cell.
    pub verified_sources: Vec<String>,
    /// RFC3339 stamp of the newest verifying source.
    pub last_verified_at: Option<String>,
    /// Alias of `error_reason_code`.
    pub collection_reason_code: Option<String>,
    /// Alias of `collection_error`.
    pub collection_reason_ko: Option<String>,
    /// Whole seconds since `last_verified_at`.
    pub freshness_sec: Option<i64>,
    /// First verified source, if any.
    pub connector_id: Option<String>,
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
            let truths = service.cell_truths_snapshot();
            let now = service.now_utc();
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
                    .map(|row| {
                        let truth = truths.get(&row.cell_id).cloned().unwrap_or_else(|| {
                            CellCollectionTruth::error(&row.cell_id, "NO_VERIFIED_RECORDS")
                        });
                        dirty_cell_dto(full_by_id.get(&row.cell_id), row, &truth, now)
                    })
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

fn freshness_sec(truth: &CellCollectionTruth, now: DateTime<Utc>) -> Option<i64> {
    let stamp = truth.last_verified_at.as_deref()?;
    let at = DateTime::parse_from_rfc3339(stamp)
        .ok()?
        .with_timezone(&Utc);
    Some(now.signed_duration_since(at).num_seconds().max(0))
}

/// Maps a DB dirty row + live `FullCellStateRow` to its WS DTO.
fn dirty_cell_dto(
    full: Option<&cockpit_core::FullCellStateRow>,
    row: &DirtyCellRow,
    truth: &CellCollectionTruth,
    now: DateTime<Utc>,
) -> DirtyCellDto {
    let (
        cell_id,
        attention_score,
        polarity,
        color,
        independent_sources,
        categories,
        velocity_5m,
        is_mine,
        w_pin,
    ) = if let Some(full) = full {
        (
            full.cell_id.clone(),
            full.attention_score,
            full.polarity,
            full.color.clone(),
            full.independent_sources,
            full.categories,
            full.velocity_5m,
            full.is_mine,
            full.w_pin,
        )
    } else {
        (
            row.cell_id.clone(),
            0.0,
            0.0,
            "dark_glass".to_string(),
            0,
            0,
            0,
            0,
            row.w_pin,
        )
    };
    DirtyCellDto {
        cell_id,
        attention_score,
        polarity,
        color,
        independent_sources,
        categories,
        velocity_5m,
        is_mine,
        w_pin,
        collection_status: truth.collection_status,
        collection_error: truth.collection_error.clone(),
        error_reason_code: truth.error_reason_code.clone(),
        verified_sources: truth.verified_sources.clone(),
        last_verified_at: truth.last_verified_at.clone(),
        collection_reason_code: truth.error_reason_code.clone(),
        collection_reason_ko: truth.collection_error.clone(),
        freshness_sec: freshness_sec(truth, now),
        connector_id: truth.verified_sources.first().cloned(),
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
    let picks = state.service.historical_picks_json(date);
    Json(json!({ "ok": true, "pick_date": date, "picks": picks })).into_response()
}

/// `GET /api/v1/flow`.
async fn global_flow(State(state): State<AppState>) -> Response {
    Json(state.service.global_flow_json()).into_response()
}

/// `GET /api/v1/account/summary`.
async fn account_summary(
    State(state): State<AppState>,
    Query(query): Query<AccountSummaryQuery>,
) -> Response {
    let body = state
        .service
        .account_summary_json(account_summary_force(query.refresh.as_deref()))
        .await;
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `POST /api/v1/toss/credentials`.
async fn save_toss_credentials(
    State(state): State<AppState>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Json(payload) = match body {
        Ok(json) => json,
        Err(_) => return error_json(StatusCode::BAD_REQUEST, "invalid_json"),
    };
    match state.service.save_toss_credentials_json(&payload).await {
        Ok(resp) => Json(resp).into_response(),
        Err(err) => manual_order_error_response(err),
    }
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

/// `GET /api/toss/quote-board`. Read-only prices. Does not submit an order.
async fn toss_quote_board(
    State(state): State<AppState>,
    Query(query): Query<TossSymbolQuery>,
) -> Response {
    Json(
        state
            .service
            .toss_quote_board_json(query.symbol.as_deref())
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
        .route("/api/v1/flow", get(global_flow))
        .route("/api/v1/account/summary", get(account_summary))
        .route("/api/v1/toss/credentials", post(save_toss_credentials))
        .route("/api/picks", get(picks))
        .route("/api/situation/hourly", get(situation_hourly))
        .route("/api/situation/check", post(situation_check))
        .route("/api/holdings/playbooks", get(holdings_playbooks))
        .route("/api/breaking", get(breaking))
        .route("/api/sector-desk", get(sector_desk))
        .route("/api/toss/order-readiness", get(toss_order_readiness))
        .route("/api/toss/quote-board", get(toss_quote_board))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_cell_dto_carries_collection_truth() {
        let row = DirtyCellRow {
            cell_id: "C10-03".to_string(),
            w_pin: 1.0,
            focus_tickers: "[]".to_string(),
            is_mine: 0,
            updated_at: "2026-11-28T00:00:00Z".to_string(),
        };
        let error = CellCollectionTruth::error("C10-03", "TOSS_IP_NOT_ALLOWED");
        let now = Utc::now();
        let dto = dirty_cell_dto(None, &row, &error, now);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["collection_status"], "ERROR");
        assert_eq!(json["error_reason_code"], "TOSS_IP_NOT_ALLOWED");
        assert_eq!(json["collection_reason_code"], "TOSS_IP_NOT_ALLOWED");
        assert_eq!(json["collection_error"], "IP차단");
        assert_eq!(json["collection_reason_ko"], "IP차단");
        assert!(json["freshness_sec"].is_null());
        assert!(json["connector_id"].is_null());
        assert_eq!(json["verified_sources"].as_array().unwrap().len(), 0);

        let stamp = now.to_rfc3339();
        let live = CellCollectionTruth::verified("C10-01", vec!["public_krx".into()], stamp);
        let live_row = DirtyCellRow {
            cell_id: "C10-01".to_string(),
            ..row
        };
        let dto = dirty_cell_dto(None, &live_row, &live, now);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["collection_status"], "VERIFIED_LIVE");
        assert_eq!(json["connector_id"], "public_krx");
        assert_eq!(json["verified_sources"][0], "public_krx");
        let freshness = json["freshness_sec"].as_i64().unwrap();
        assert!((0..5).contains(&freshness), "{freshness}");
        assert!(json["error_reason_code"].is_null());
        assert!(json["collection_reason_code"].is_null());
        assert!(json["collection_error"].is_null());
        assert!(json["collection_reason_ko"].is_null());
    }

    #[test]
    fn account_summary_force_accepts_only_one_and_true() {
        assert!(account_summary_force(Some("1")));
        assert!(account_summary_force(Some("true")));
        assert!(account_summary_force(Some(" TRUE ")));
        assert!(!account_summary_force(Some("0")));
        assert!(!account_summary_force(None));
    }
}
