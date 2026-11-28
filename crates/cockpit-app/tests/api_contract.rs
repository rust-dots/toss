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
    assert_eq!(tick["connectors_summary"]["total"], 40);
    let summary = &tick["connectors_summary"];
    assert_eq!(
        summary["ok"].as_u64().unwrap()
            + summary["degraded"].as_u64().unwrap()
            + summary["waiting_key"].as_u64().unwrap(),
        40
    );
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

    // Wave 8 read-only sector desk & human-confirmed readiness stay operational beside 403 legacy mask.
    let (status, desk) = get(&base, "/api/sector-desk").await;
    assert_eq!(status, 200);
    assert_eq!(desk["ok"], true);
    let (status, readiness) = get(&base, "/api/toss/order-readiness").await;
    assert_eq!(status, 200);
    assert_eq!(readiness["ok"], true);
    assert_eq!(readiness["manual_only"], true);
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
async fn health_summary_reads_the_memory_cache() {
    let state = test_state();
    let base = spawn_server(state).await;
    let (status, json) = get(&base, "/api/health/summary").await;
    assert_eq!(status, 200);
    assert_eq!(json["total"], 40);
    let ok = json["ok"].as_u64().unwrap();
    let degraded = json["degraded"].as_u64().unwrap();
    let waiting_key = json["waiting_key"].as_u64().unwrap();
    assert_eq!(ok + degraded + waiting_key, 40);
    assert!(json["verified_live_ok"].as_u64().unwrap() <= ok);
    assert_eq!(json["error_count"], 0);
    assert_eq!(json["open_circuit_count"], 0);
    assert_eq!(json["error_sites_omitted"], 0);
    let windows = json["by_window"].as_object().unwrap();
    assert_eq!(windows.len(), 10);
    for index in 1..=10 {
        assert!(windows.contains_key(&format!("C{index:02}")));
    }
    assert_eq!(windows["C10"]["status"], "quote");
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

#[tokio::test(flavor = "multi_thread")]
async fn hourly_situation_check_and_get_contract() {
    let state = test_state();
    let base = spawn_server(state).await;

    let (status, initial) = get(&base, "/api/situation/hourly").await;
    assert_eq!(status, 200);
    assert_eq!(initial["ok"], true);
    assert!(initial["latest"].is_null());
    assert!(initial["history"].as_array().unwrap().is_empty());

    let (status, checked) = post_json(&base, "/api/situation/check", serde_json::json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(checked["ok"], true);
    assert!(checked["situation"].is_object());
    assert!(checked["latest"].is_object());
    assert!(!checked["history"].as_array().unwrap().is_empty());

    let (status, fetched) = get(&base, "/api/situation/hourly").await;
    assert_eq!(status, 200);
    assert_eq!(fetched["ok"], true);
    assert!(fetched["latest"].is_object());
    assert!(!fetched["history"].as_array().unwrap().is_empty());
    let first = &fetched["history"][0];
    assert!(first["checked_at"].is_string());
    assert!(first["regime"].is_string());
    assert!(first["regime_changed"].is_boolean());
}

#[tokio::test(flavor = "multi_thread")]
async fn holdings_playbooks_contract() {
    let state = test_state();
    let base = spawn_server(state).await;

    let (status, created) = post_json(
        &base,
        "/api/watchlist",
        serde_json::json!({
            "ticker": "005930",
            "kind": "HOLDING",
            "quantity": 10,
            "avg_price": 62000.0
        }),
    )
    .await;
    assert_eq!(status, 200);
    let holding_id = created["id"].as_i64().unwrap();

    let (status, json) = get(&base, "/api/holdings/playbooks").await;
    assert_eq!(status, 200);
    assert_eq!(json["ok"], true);
    let playbooks = json["playbooks"].as_array().unwrap();
    let pb = playbooks
        .iter()
        .find(|p| p["ticker"] == "005930")
        .expect("005930 playbook present");
    assert!(pb["action"].is_string());
    assert!(pb["urgency"].is_string());
    assert!(!pb["action_steps_ko"].as_array().unwrap().is_empty());
    assert!(!pb["hourly_situation_impact_ko"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(!pb["invalidation_triggers_ko"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!pb["read_only_notice_ko"].as_str().unwrap_or("").is_empty());

    let del_res = reqwest::Client::new()
        .delete(format!("{base}/api/watchlist/{holding_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(del_res.status().as_u16(), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn cell_evidence_contract_valid_and_invalid() {
    let state = test_state();
    state
        .service
        .db
        .lock()
        .unwrap()
        .upsert_raw_item_signal(&cockpit_core::RawItemSignalRow {
            item_hash: "test_hash_c03_02".to_string(),
            site_id: "c03_semiconductor_feed".to_string(),
            category: "C03".to_string(),
            route_tier: "T1_OFFICIAL_FEED".to_string(),
            title: "삼성전자 HBM 공급 확대".to_string(),
            url: "https://example.com/hbm".to_string(),
            published_at: "2026-11-28T00:00:00Z".to_string(),
            cell_ids_json: "[\"C03-02\"]".to_string(),
            ticker_hints_json: "[\"005930\"]".to_string(),
            polarity: 0.85,
            trust_weight: 0.9,
            quality_score: 88,
            quality_grade: "A".to_string(),
            cluster_u: 2,
            ingested_at: "2026-11-28T00:00:00Z".to_string(),
        })
        .unwrap();
    let base = spawn_server(state).await;

    let (status, ok_json) = get(&base, "/api/cells/C03-02/evidence").await;
    assert_eq!(status, 200);
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["cell_id"], "C03-02");
    assert!(!ok_json["title_ko"].as_str().unwrap_or("").is_empty());
    assert!(!ok_json["evidence"].as_array().unwrap().is_empty());

    let (status, err_json) = get(&base, "/api/cells/INVALID/evidence").await;
    assert_eq!(status, 400);
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["error"], "cell_not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn snapshot_and_picks_quality_contract() {
    let state = test_state();
    let base = spawn_server(state).await;

    let (status, snap) = get(&base, "/api/snapshot").await;
    assert_eq!(status, 200);
    assert!(snap["live_items_ingested"].is_i64());
    assert!(snap["quality_summary"].is_object());
    assert!(snap["playbooks"].is_array());
    assert!(snap.get("hourly_situation").is_some());

    let picks = snap["picks"].as_array().unwrap();
    assert!(!picks.is_empty());
    for p in picks {
        for field in [
            "quality_score",
            "quality_grade",
            "independent_sources_u",
            "cross_window_k",
            "official_source_backed",
            "evidence_items",
        ] {
            assert!(p.get(field).is_some(), "missing pick field {field}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hourly_regime_shift_and_macro_shock_replay_contract() {
    let state = test_state();
    let base = spawn_server(state).await;

    for scenario in ["hourly_regime_shift", "macro_shock"] {
        let (status, json) = post_json(
            &base,
            "/api/replay/trigger",
            serde_json::json!({ "scenario": scenario }),
        )
        .await;
        assert_eq!(status, 200, "scenario {scenario} failed");
        assert_eq!(json["ok"], true);
        assert!(json["picks_count"].is_u64());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shadow_tick_preserves_live_c01_c09_cells() {
    let state = test_state();
    let cell_id: cockpit_core::CellId = "C03-02".parse().unwrap();
    {
        let mut heatmap = state.service.heatmap.lock().unwrap();
        heatmap.update_cell(
            cell_id,
            cockpit_core::AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 7,
                polarity: 0.75,
            },
        );
    }
    state.service.persist_heatmap_dirty().unwrap();

    let before_score = state
        .service
        .heatmap
        .lock()
        .unwrap()
        .cell(cell_id)
        .expect("C03-02 present")
        .attention_score;
    assert!(
        before_score >= 0.30,
        "C03-02 must be lit (>= 0.30) before shadow tick, got {before_score}"
    );

    state
        .service
        .run_shadow_tick(&["normal"])
        .expect("normal shadow tick");

    let after_score = state
        .service
        .heatmap
        .lock()
        .unwrap()
        .cell(cell_id)
        .expect("C03-02 still present")
        .attention_score;
    assert!(
        after_score >= 0.30,
        "C03-02 must remain lit (>= 0.30) after shadow tick, got {after_score}"
    );
    assert!(
        (after_score - before_score).abs() < f64::EPSILON,
        "C03-02 attention_score should be preserved ({before_score} vs {after_score})"
    );

    let db_row = state
        .service
        .db
        .lock()
        .unwrap()
        .list_all_cell_states()
        .unwrap()
        .into_iter()
        .find(|c| c.cell_id == "C03-02")
        .expect("C03-02 in DB");
    assert!(
        db_row.attention_score >= 0.30,
        "persisted C03-02 must remain lit (>= 0.30), got {}",
        db_row.attention_score
    );

    // Also verify boot seeded initial token buckets (`tokens_available == bucket_per_min`).
    let health = state
        .service
        .db
        .lock()
        .unwrap()
        .list_connector_health()
        .unwrap();
    assert!(
        health
            .iter()
            .all(|h| (h.tokens_available - h.bucket_per_min).abs() < f64::EPSILON),
        "boot must seed tokens_available == bucket_per_min for all 40 connectors"
    );
    assert!(
        health.iter().any(|h| h.tokens_available > 0.0),
        "positive-bucket connectors must have non-zero initial tokens_available"
    );
}
