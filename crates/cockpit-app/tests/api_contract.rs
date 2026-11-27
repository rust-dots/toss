//! Integration tests for the cockpit app API contract.
//!
//! Boots the full service (in-memory DB, embedded catalog, 40 connector
//! specs) against a bound axum server and exercises all 13 endpoints plus
//! the WS `cockpit:tick` dirty-cell contract.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use cockpit_app::server::AppState;
use cockpit_app::service::CockpitService;
use serde_json::Value;

/// Boots a test service + router.
fn test_state() -> AppState {
    let service = CockpitService::boot_in_memory().expect("service boot");
    let (tick_tx, _) = tokio::sync::broadcast::channel(256);
    AppState {
        service,
        tick_tx,
        tick_seq: Arc::new(AtomicU64::new(0)),
    }
}

/// Spawns the router on an ephemeral port; returns its base URL.
async fn spawn_server(state: AppState) -> String {
    cockpit_app::server::spawn_broadcaster_for_tests(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = cockpit_app::server::build_router(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

/// GET helper.
async fn get(base: &str, path: &str) -> (u16, Value) {
    let res = reqwest::get(format!("{base}{path}")).await.unwrap();
    let status = res.status().as_u16();
    let json = res.json::<Value>().await.unwrap_or(Value::Null);
    (status, json)
}

/// POST-JSON helper.
async fn post_json(base: &str, path: &str, body: Value) -> (u16, Value) {
    let client = reqwest::Client::new();
    let res = client
        .post(format!("{base}{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let json = res.json::<Value>().await.unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_contract_100_cells_40_connectors() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = get(&base, "/api/snapshot").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["cells"].as_array().unwrap().len(), 100);
    assert_eq!(json["connectors_summary"]["total"], 40);
    assert!(json["ts_ms"].as_i64().is_some());
    assert!(json["kst_phase"].as_str().is_some());
    assert!(json["dart_fail_closed"].is_boolean());
}

#[tokio::test(flavor = "multi_thread")]
async fn picks_contract_one_to_three_with_guides() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = get(&base, "/api/picks").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    let picks = json["picks"].as_array().unwrap();
    assert!(
        (1..=3).contains(&picks.len()),
        "picks len {} not in 1..=3",
        picks.len()
    );
    for p in picks {
        for field in [
            "trace_cells",
            "entry_price_guide",
            "take_profit_guide",
            "stop_loss_guide",
            "mine_cells_clear",
        ] {
            assert!(p.get(field).is_some(), "missing {field}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn trace_contract_005930_has_cause_and_flows() {
    let state = test_state();
    // Ensure at least one bullish cell is lit so flows exist.
    state.service.run_shadow_tick(&["semiconductor_surge"]).ok();
    let base = spawn_server(state).await;
    let (status, json) = get(&base, "/api/trace/005930").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["ticker"], "005930");
    assert!(!json["cause_cells"].as_array().unwrap().is_empty());
    assert!(!json["flows"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn pin_contract_set_and_invalid_weight_rejected() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = post_json(
        &base,
        "/api/pin",
        serde_json::json!({"cell_id": "C03-02", "weight": 2.0}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["w_pin"], 2.0);
    assert!(json["recalculated_picks_count"].is_u64());

    let (status, json) = post_json(
        &base,
        "/api/pin",
        serde_json::json!({"cell_id": "C03-02", "weight": 3.5}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(json["error"], "invalid_weight");

    let (status, json) = post_json(
        &base,
        "/api/pin",
        serde_json::json!({"cell_id": "C99-99", "weight": 1.0}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(json["error"], "cell_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_holding_contract() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = post_json(
        &base,
        "/api/focus-holding",
        serde_json::json!({"code": "005930"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["ticker"], "005930");
    assert!(json["risk_cells"].is_array());
    // code: null allowed.
    let (status, json) = post_json(
        &base,
        "/api/focus-holding",
        serde_json::json!({"code": null}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn watchlist_contract_post_get_delete() {
    let state = test_state();
    let base = spawn_server(state).await;
    // name_ko omitted ??auto lookup from the catalog.
    let (status, json) = post_json(
        &base,
        "/api/watchlist",
        serde_json::json!({"ticker": "005930", "kind": "HOLDING", "quantity": 10, "avg_price": 62000.0}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["ticker"], "005930");
    let id = json["id"].as_i64().unwrap();
    assert!(json["risk_cells"].is_array());
    assert!(json["alert_level"].is_string());

    let (status, json) = get(&base, "/api/watchlist").await;
    assert_eq!(status, 200);
    let holdings = json["holdings"].as_array().unwrap();
    assert!(holdings
        .iter()
        .any(|h| h["ticker"] == "005930" && h["kind"] == "HOLDING"));

    let (status, json) = post_json(
        &base,
        "/api/focus-holding",
        serde_json::json!({"code": "005930"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ticker"], "005930");

    let del_res = reqwest::Client::new()
        .delete(format!("{base}/api/watchlist/{id}"))
        .send()
        .await
        .unwrap();
    let status = del_res.status().as_u16();
    let json: Value = del_res.json().await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert_eq!(json["active"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn health_connectors_contract_40_rows() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = get(&base, "/api/health/connectors").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    let connectors = json["connectors"].as_array().unwrap();
    assert_eq!(connectors.len(), 40);
    for c in connectors.iter().take(3) {
        for field in [
            "circuit_state",
            "route_tier",
            "feasibility",
            "key_configured",
        ] {
            assert!(c.get(field).is_some(), "missing {field}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_trigger_and_scorecard_contract() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = post_json(
        &base,
        "/api/replay/trigger",
        serde_json::json!({"scenario": "semiconductor_surge"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert!(json["ingested_items"].is_u64());
    assert!(json["dirty_count"].is_u64());
    assert!(json["picks_count"].is_u64());

    // eod_score writes SCORED rows; scorecard reports them.
    let (status, json) = post_json(
        &base,
        "/api/replay/trigger",
        serde_json::json!({"scenario": "eod_score"}),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);

    let (status, json) = get(&base, "/api/scorecard").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    assert!(json["summary"]["total_scored"].as_i64().unwrap() >= 1);
    assert!(!json["daily_records"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn ws_tick_dirty_diff_below_100_within_5s() {
    use futures_util::StreamExt;
    let state = test_state();
    // Drain any boot-time dirty flags so the tick is a clean diff.
    let _ = state.service.db.lock().unwrap().take_dirty_cells();
    let base = spawn_server(state.clone()).await;
    let ws_url = format!("ws://{}/ws", base.trim_start_matches("http://"));

    let (mut ws, _resp) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    // Trigger the scenario; the 4Hz broadcaster must push a tick.
    let _ = post_json(
        &base,
        "/api/replay/trigger",
        serde_json::json!({"scenario": "semiconductor_surge"}),
    )
    .await;
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
        .await
        .expect("tick within 5s")
        .unwrap()
        .unwrap();
    let text = match msg {
        tokio_tungstenite::tungstenite::Message::Text(t) => t,
        other => panic!("expected text frame, got {other:?}"),
    };
    let tick: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(tick["type"], "cockpit:tick");
    assert!(tick["tick_seq"].as_u64().is_some());
    assert!(tick["ts_ms"].as_i64().is_some());
    assert!(tick["kst_phase"].as_str().is_some());
    assert!(tick["dart_fail_closed"].is_boolean());
    assert!(tick["watchlist_alert"].is_array() || tick["watchlist_alert"].is_object());
    assert!(tick["picks_ref"].is_object());
    let dirty = tick["dirty_cells"].as_array().unwrap();
    assert!(!dirty.is_empty(), "dirty diff must be non-empty");
    assert!(dirty.len() < 100, "dirty diff must be < 100 cells");
}

#[tokio::test(flavor = "multi_thread")]
async fn orders_are_structurally_forbidden() {
    let state = test_state();
    let base = spawn_server(state).await;
    let client = reqwest::Client::new();
    for method in ["GET", "POST", "DELETE"] {
        let res = match method {
            "GET" => client.get(format!("{base}/api/orders")).send().await,
            "POST" => {
                client
                    .post(format!("{base}/api/orders"))
                    .json(&serde_json::json!({"ticker": "005930"}))
                    .send()
                    .await
            }
            _ => client.delete(format!("{base}/api/orders")).send().await,
        }
        .unwrap();
        assert_eq!(res.status().as_u16(), 403, "{method} /api/orders");
        let json: Value = res.json().await.unwrap();
        assert_eq!(json["error"], "order_submission_disabled");
    }
    let res = client
        .post(format!("{base}/api/orders/123/modify"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn static_index_returns_html() {
    let state = test_state();
    let base = spawn_server(state).await;
    let res = reqwest::get(&base).await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let text = res.text().await.unwrap();
    assert!(text.contains("<html"), "index must be HTML");
}

#[tokio::test(flavor = "multi_thread")]
async fn service_boot_seeds_40_health_rows_and_100_cells() {
    let state = test_state();
    let health = state
        .service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .unwrap();
    assert_eq!(health.len(), 40);
    let cells = state
        .service
        .db
        .lock()
        .unwrap()
        .list_all_cell_states()
        .unwrap();
    assert_eq!(cells.len(), 100);
    // Boot cleared the initial dirty flags.
    let dirty = state.service.db.lock().unwrap().take_dirty_cells().unwrap();
    assert!(dirty.is_empty(), "boot must leave no dirty cells");
}
