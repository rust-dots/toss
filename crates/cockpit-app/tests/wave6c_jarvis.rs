//! Wave 6C integration tests for `breaking.rs` + `JarvisCommandBriefing`:
//! - `GET /api/breaking` contract & real `RawItem` domain join + `BUY_CANDIDATE` / `CRITICAL` `SELL_HELD`
//! - `GET /api/snapshot` top-level `jarvis_briefing` & `breaking_flashes`
//! - WS `/ws` `cockpit:tick` (`TickMessage`) `jarvis_briefing` & `breaking_flashes` (<= 8 cap)
//! - `RiskOff` and `15:10+` KST lock directives reflected in `/api/breaking` and `/api/snapshot`

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use cockpit_app::server::AppState;
use cockpit_app::service::CockpitService;
use cockpit_core::db::RawItem;
use cockpit_core::{AttentionInputs, CellId, RawItemSignalRow};
use cockpit_engine::JARVIS_READ_ONLY_NOTICE_KO;
use futures_util::StreamExt;
use serde_json::{json, Value};

fn kst_ts(iso: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(iso)
        .unwrap()
        .with_timezone(&Utc)
}

fn test_state(service: Arc<CockpitService>) -> AppState {
    let (tick_tx, _) = tokio::sync::broadcast::channel(256);
    AppState {
        service,
        tick_tx,
        tick_seq: Arc::new(AtomicU64::new(0)),
    }
}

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

async fn get(base: &str, path: &str) -> (u16, Value) {
    let res = reqwest::get(format!("{base}{path}")).await.unwrap();
    let status = res.status().as_u16();
    let json = res.json::<Value>().await.unwrap_or(Value::Null);
    (status, json)
}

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

#[allow(clippy::too_many_arguments)]
fn seed_flash(
    service: &CockpitService,
    hash: &str,
    site_id: &str,
    domain: &str,
    category: &str,
    title: &str,
    cells: &[&str],
    hints: &[&str],
    polarity: f64,
    grade: &str,
    score: i64,
    published_at: &str,
) {
    let db = service.db.lock().unwrap();
    let url = format!("https://{domain}/article/{hash}");
    db.upsert_raw_item(&RawItem {
        id: hash.to_string(),
        site_id: site_id.to_string(),
        domain: domain.to_string(),
        title: title.to_string(),
        url: url.clone(),
        published_at: published_at.to_string(),
        category: category.to_string(),
        payload_json: "{}".to_string(),
    })
    .unwrap();
    db.upsert_raw_item_signal(&RawItemSignalRow {
        item_hash: hash.to_string(),
        site_id: site_id.to_string(),
        category: category.to_string(),
        route_tier: "T1_OFFICIAL_FEED".to_string(),
        title: title.to_string(),
        url,
        published_at: published_at.to_string(),
        cell_ids_json: serde_json::to_string(cells).unwrap(),
        ticker_hints_json: serde_json::to_string(hints).unwrap(),
        polarity,
        trust_weight: 0.92,
        quality_score: score,
        quality_grade: grade.to_string(),
        cluster_u: 3,
        ingested_at: published_at.to_string(),
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn api_breaking_and_snapshot_return_jarvis_briefing_and_flashes() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);

    // Register 카카오(035720) as held position.
    service
        .upsert_holding_json(&json!({
            "ticker": "035720",
            "kind": "HOLDING",
            "quantity": 12,
            "avg_price": 41000.0
        }))
        .unwrap();

    // Seed bullish contract flash for 한미반도체(042700) and dilution CB flash for held 카카오(035720).
    seed_flash(
        &service,
        "w6c-buy-042700",
        "c09_opendart_list",
        "dart.fss.or.kr",
        "C09",
        "한미반도체 대규모 HBM 공급계약 체결 공시",
        &["C09-02", "C03-07"],
        &["042700"],
        0.85,
        "A",
        93,
        "2026-11-27T01:20:00Z",
    );
    seed_flash(
        &service,
        "w6c-sell-035720",
        "c09_opendart_list",
        "dart.fss.or.kr",
        "C09",
        "카카오 전환사채(CB) 및 유상증자 발행 결정",
        &["C09-06"],
        &["035720"],
        -0.90,
        "A",
        96,
        "2026-11-27T01:25:00Z",
    );

    // Light C03-07 bullish and C09-06 mine on heatmap so picks and alerts align.
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C03-07".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.75,
            },
        );
        hm.update_cell(
            "C09-06".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 5,
                categories: 2,
                velocity_5m: 3,
                polarity: -0.90,
            },
        );
    }
    service.persist_heatmap_dirty().unwrap();
    service.recalculate_picks().unwrap();

    let base = spawn_server(test_state(service)).await;
    let (status, breaking) = get(&base, "/api/breaking").await;
    assert_eq!(status, 200);
    assert_eq!(breaking["ok"], true);

    let jb = &breaking["jarvis_briefing"];
    assert!(jb["generated_at"].as_str().is_some());
    assert_eq!(jb["kst_phase"], "active");
    assert!(jb["market_data_mode"].as_str().is_some());
    assert!(jb["regime"].as_str().is_some());
    assert!(!jb["world_headline_ko"].as_str().unwrap_or("").is_empty());
    assert!(!jb["buy_directive_ko"].as_str().unwrap_or("").is_empty());
    assert!(!jb["sell_directive_ko"].as_str().unwrap_or("").is_empty());
    assert_eq!(jb["read_only_notice_ko"], JARVIS_READ_ONLY_NOTICE_KO);
    assert!(jb["active_flash_count"].as_u64().unwrap() >= 2);
    assert!(jb["urgent_sell_tickers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t == "035720"));

    let flashes = breaking["breaking_flashes"].as_array().unwrap();
    assert_eq!(flashes.len(), 2);

    let cb_flash = flashes
        .iter()
        .find(|f| f["flash_id"] == "w6c-sell-035720")
        .expect("dilution flash present");
    assert_eq!(cb_flash["source_domain"], "dart.fss.or.kr");
    assert_eq!(cb_flash["urgency"], "CRITICAL");
    assert!(cb_flash["buy_candidates"].as_array().unwrap().is_empty());
    let sell_0 = &cb_flash["sell_avoid_candidates"][0];
    assert_eq!(sell_0["ticker"], "035720");
    assert_eq!(sell_0["action"], "SELL_HELD");
    assert_eq!(sell_0["is_direct_mention"], true);
    assert_eq!(sell_0["is_held"], true);
    assert_eq!(sell_0["is_mine"], true);
    assert!(sell_0["stop_loss_guide"].as_f64().is_some());

    let buy_flash = flashes
        .iter()
        .find(|f| f["flash_id"] == "w6c-buy-042700")
        .expect("contract flash present");
    let buy_0 = &buy_flash["buy_candidates"][0];
    assert_eq!(buy_0["ticker"], "042700");
    assert_eq!(buy_0["action"], "BUY_CANDIDATE");
    assert!(buy_0["entry_guide"].as_f64().is_some());
    assert!(buy_0["take_profit_guide"].as_f64().is_some());
    assert!(buy_0["stop_loss_guide"].as_f64().is_some());

    // `/api/snapshot` must include the same top-level `jarvis_briefing` & `breaking_flashes`.
    let (snap_status, snap) = get(&base, "/api/snapshot").await;
    assert_eq!(snap_status, 200);
    assert_eq!(
        snap["jarvis_briefing"]["read_only_notice_ko"],
        JARVIS_READ_ONLY_NOTICE_KO
    );
    assert_eq!(
        snap["jarvis_briefing"]["urgent_sell_tickers"],
        jb["urgent_sell_tickers"]
    );
    assert_eq!(
        snap["breaking_flashes"].as_array().unwrap().len(),
        flashes.len()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ws_tick_includes_jarvis_briefing_and_caps_breaking_flashes_at_8() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);

    // Seed 12 flashes so `/api/breaking` has 12 while WS tick caps at 8.
    for i in 0..12 {
        seed_flash(
            &service,
            &format!("w6c-ws-{i:02}"),
            "c03_trendforce",
            "trendforce.com",
            "C03",
            &format!("HBM DRAM 계약가 상승 속보 {i:02}"),
            &["C03-02"],
            &["005930"],
            0.60,
            "A",
            85,
            &format!("2026-11-27T01:{:02}:00Z", 10 + i),
        );
    }

    let _ = service.db.lock().unwrap().take_dirty_cells();
    let base = spawn_server(test_state(service)).await;
    let ws_url = format!("ws://{}/ws", base.trim_start_matches("http://"));

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let _ = post_json(
        &base,
        "/api/replay/trigger",
        json!({ "scenario": "semiconductor_surge" }),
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
    assert!(tick["jarvis_briefing"].is_object());
    assert_eq!(
        tick["jarvis_briefing"]["read_only_notice_ko"],
        JARVIS_READ_ONLY_NOTICE_KO
    );
    assert_eq!(tick["jarvis_briefing"]["active_flash_count"], 12);
    let tick_flashes = tick["breaking_flashes"].as_array().unwrap();
    assert_eq!(
        tick_flashes.len(),
        8,
        "WS tick must cap breaking_flashes at 8"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn risk_off_and_locked_phase_update_jarvis_briefing_directives() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let locked_time = kst_ts("2026-11-27T15:12:00+09:00");
    service.set_clock_override(Some(locked_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(locked_time);

    let base = spawn_server(test_state(service.clone())).await;
    let (status, locked_resp) = get(&base, "/api/breaking").await;
    assert_eq!(status, 200);
    assert_eq!(locked_resp["jarvis_briefing"]["kst_phase"], "locked");
    assert!(locked_resp["jarvis_briefing"]["top_buy_ticker"].is_null());
    assert!(locked_resp["jarvis_briefing"]["buy_directive_ko"]
        .as_str()
        .unwrap()
        .contains("15:10"));
    assert_eq!(
        locked_resp["jarvis_briefing"]["sell_directive_ko"],
        "보유종목 긴급 매도 경보 없음 — 유지 관찰"
    );

    // Trigger RiskOff during active hours -> top_buy_ticker must remain null & regime RISK_OFF.
    let active_time = kst_ts("2026-11-27T11:00:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C01-08".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 5,
                categories: 3,
                velocity_5m: 3,
                polarity: -0.85,
            },
        );
    }
    service.persist_heatmap_dirty().unwrap();
    let _ = service.run_hourly_situation_check().unwrap();

    let (status, risk_off_resp) = get(&base, "/api/breaking").await;
    assert_eq!(status, 200);
    assert_eq!(risk_off_resp["jarvis_briefing"]["regime"], "RISK_OFF");
    assert!(risk_off_resp["jarvis_briefing"]["top_buy_ticker"].is_null());
    assert!(risk_off_resp["jarvis_briefing"]["buy_directive_ko"]
        .as_str()
        .unwrap()
        .contains("RISK_OFF"));
}
