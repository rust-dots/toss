//! Wave 6B TDD integration tests for `cockpit-app` runtime wiring:
//! - (a) DART >60s fail-closed blocks BUY picks
//! - (b) `POST /api/pin {weight: 0.0}` drops cell attention and removes single-cause picks
//! - (c) File DB restart restores lit `Heatmap` cells and `w_pin`
//! - (d) `BootPaths` boots cleanly with 40 specs even when external `connectors/` is absent
//! - (e) `run_eod_scoring` with 0 picks does not fabricate picks and runs once per date idempotently
//! - Plus: Public KRX quote + ATR wiring, RiskOff blocking, same-hour 1H delta, playbook no-fake-0%,
//!   holding update/focus, connector health metadata, scorecard `hit`/daily_records, OpenBot hot-reload,
//!   15:10/15:20 pick lifecycle, and 4Hz `TickMessage` metadata & `watchlist_alert`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use cockpit_app::background::{compute_age_minutes, refresh_public_krx_quotes};
use cockpit_app::server::AppState;
use cockpit_app::service::{resolve_root, BootPaths, CockpitService};
use cockpit_core::{AttentionInputs, CellId, Db};
use cockpit_engine::openbot::{
    write_briefing_atomic, BriefingCandidate, OpenBotBriefing, SourceRef, BRIEFING_SCHEMA_VERSION,
};
use cockpit_toss::PublicQuoteClient;
use serde_json::Value;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cockpit_w6b_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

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

#[test]
fn a_dart_stale_over_60s_fail_closed_blocks_buy_picks() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let now = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(now));

    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C03-01".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.85,
            },
        );
        hm.update_cell(
            "C03-02".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.85,
            },
        );
    }
    service.persist_heatmap_dirty().unwrap();

    // Fresh DART (10s old) -> BUY picks generated.
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(now - Duration::seconds(10));
    let count_fresh = service.recalculate_picks().expect("recalculate fresh");
    assert!(
        count_fresh >= 1,
        "expected >= 1 BUY pick when DART is fresh"
    );
    assert_eq!(service.dart_state(), (Some(10), true));
    assert!(service
        .picks_json_value()
        .iter()
        .any(|p| p["jev_action"] == "BUY"));

    // Stale DART (61s old) -> Fail-Closed blocks all BUY picks and cleans stale DB rows.
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(now - Duration::seconds(61));
    let count_stale = service.recalculate_picks().expect("recalculate stale");
    assert_eq!(count_stale, 0, "stale DART >60s must block BUY picks");
    assert_eq!(service.dart_state(), (Some(61), false));
    assert!(
        service.picks_json_value().is_empty(),
        "stale picks must be cleaned from DB"
    );
    let snap = service.snapshot_json();
    assert_eq!(snap["dart_fresh"], false);
    assert_eq!(snap["dart_fail_closed"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn b_post_pin_zero_drops_cell_attention_and_removes_single_cause_pick() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let now = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(now));
    service.freshness.lock().unwrap().record_success(now);

    // Clear all cells and light only C03-02 so every active pick relies solely on C03-02.
    {
        let mut hm = service.heatmap.lock().unwrap();
        for id in CellId::all() {
            hm.update_cell(id, AttentionInputs::default());
        }
        hm.update_cell(
            "C03-02".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.85,
            },
        );
    }
    service.persist_heatmap_dirty().unwrap();
    let initial_count = service.recalculate_picks().expect("recalculate");
    assert!(initial_count >= 1, "C03-02 alone must generate >= 1 pick");

    let base = spawn_server(test_state(service.clone())).await;
    let (status, pin_resp) = post_json(
        &base,
        "/api/pin",
        serde_json::json!({ "cell_id": "C03-02", "weight": 0.0 }),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(pin_resp["ok"], true);
    assert_eq!(pin_resp["w_pin"], 0.0);
    assert_eq!(pin_resp["recalculated_picks_count"], 0);
    assert!(pin_resp["picks"].as_array().unwrap().is_empty());

    let c0302 = pin_resp["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["cell_id"] == "C03-02")
        .expect("C03-02 in response cells");
    assert_eq!(c0302["w_pin"], 0.0);
    assert_eq!(c0302["attention_score"], 0.0);

    let (status, picks_resp) = get(&base, "/api/picks").await;
    assert_eq!(status, 200);
    assert!(picks_resp["picks"].as_array().unwrap().is_empty());
}

#[test]
fn c_file_db_restart_restores_heatmap_lit_cells_and_w_pin() {
    let data_dir = unique_temp_dir("restart");
    let res_root = resolve_root();

    {
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: res_root.clone(),
            data_root: data_dir.clone(),
        })
        .expect("first boot");

        {
            let mut hm = service.heatmap.lock().unwrap();
            hm.update_cell(
                "C03-02".parse::<CellId>().unwrap(),
                AttentionInputs {
                    independent_sources: 5,
                    categories: 0,
                    velocity_5m: 0,
                    polarity: 0.8,
                },
            );
        }
        service.persist_heatmap_dirty().unwrap();
        service
            .apply_cell_pin("C03-02", 2.0)
            .expect("pin C03-02 to 2.0");
        service
            .apply_cell_pin("C01-01", 0.0)
            .expect("pin C01-01 to 0.0");

        let score_before = service
            .heatmap
            .lock()
            .unwrap()
            .cell("C03-02".parse().unwrap())
            .unwrap()
            .attention_score;
        assert!((score_before - 0.8).abs() < 1e-9);
    }

    // Re-boot against the same data_dir and verify lit cell + pin weights survive.
    {
        let rebooted = CockpitService::boot_with_paths(BootPaths {
            resource_root: res_root,
            data_root: data_dir.clone(),
        })
        .expect("second boot");

        let c0302 = rebooted
            .heatmap
            .lock()
            .unwrap()
            .cell("C03-02".parse().unwrap())
            .cloned()
            .expect("C03-02 present");
        assert!(
            (c0302.attention_score - 0.8).abs() < 1e-9,
            "restored attention_score expected 0.8, got {}",
            c0302.attention_score
        );
        assert_eq!(
            rebooted
                .heatmap
                .lock()
                .unwrap()
                .pin_weight("C03-02".parse().unwrap())
                .0,
            2.0
        );
        assert_eq!(
            rebooted
                .heatmap
                .lock()
                .unwrap()
                .pin_weight("C01-01".parse().unwrap())
                .0,
            0.0
        );

        let snap = rebooted.snapshot_json();
        let snap_c0302 = snap["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["cell_id"] == "C03-02")
            .unwrap();
        assert_eq!(snap_c0302["w_pin"], 2.0);
        assert!((snap_c0302["attention_score"].as_f64().unwrap() - 0.8).abs() < 1e-9);

        let situation = rebooted.run_hourly_situation_check().expect("1H check");
        assert!(situation["situation"]["cooled_cells"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    let _ = std::fs::remove_dir_all(data_dir);
}

#[test]
fn d_boot_paths_succeeds_without_external_connectors_directory() {
    let empty_res = unique_temp_dir("no_connectors_res");
    let empty_data = unique_temp_dir("no_connectors_data");
    // Verify .env in data_root takes priority over resource_root.
    std::fs::write(empty_res.join(".env"), "COCKPIT_W6B_DOTENV_TEST=from_res\n").unwrap();
    std::fs::write(
        empty_data.join(".env"),
        "COCKPIT_W6B_DOTENV_TEST=from_data\n",
    )
    .unwrap();

    let service = CockpitService::boot_with_paths(BootPaths {
        resource_root: empty_res.clone(),
        data_root: empty_data.clone(),
    })
    .expect("embedded specs boot without connectors/");

    assert_eq!(service.specs.len(), 40);
    assert_eq!(
        std::env::var("COCKPIT_W6B_DOTENV_TEST").ok().as_deref(),
        Some("from_data")
    );
    let snap = service.snapshot_json();
    assert_eq!(snap["cells"].as_array().unwrap().len(), 100);
    assert_eq!(snap["connectors_summary"]["total"], 40);

    let _ = std::fs::remove_dir_all(empty_res);
    let _ = std::fs::remove_dir_all(empty_data);
}

#[test]
fn e_eod_scoring_with_zero_picks_does_not_fabricate_picks_and_is_idempotent() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let scored_time = kst_ts("2026-11-27T15:36:00+09:00");
    service.set_clock_override(Some(scored_time));

    // Delete any existing picks for 20261127 so DB starts with 0 picks.
    service
        .db
        .lock()
        .unwrap()
        .delete_stale_picks_for_date("20261127", &[])
        .unwrap();
    assert!(service
        .db
        .lock()
        .unwrap()
        .list_rich_picks_for_date("20261127")
        .unwrap()
        .is_empty());

    let scored_first = service.run_eod_scoring().expect("eod scoring 0 picks");
    assert_eq!(scored_first, 0);
    assert!(
        service
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date("20261127")
            .unwrap()
            .is_empty(),
        "run_eod_scoring must never fabricate picks when 0 picks exist"
    );
    assert_eq!(
        service.eod_scored_date.lock().unwrap().as_deref(),
        Some("20261127")
    );

    // Even if a pick row is inserted later the same day, the second call is an idempotent no-op.
    service
        .db
        .lock()
        .unwrap()
        .upsert_recommended_pick(&cockpit_core::RecommendedPick {
            id: "pick_20261127_01".to_string(),
            pick_date: "20261127".to_string(),
            ticker: "005930".to_string(),
            company_name: "삼성전자".to_string(),
            verdict: "BUY".to_string(),
            rank: 1,
            evidence_cells: "C03-02".to_string(),
            reference_price_low: Some(72000.0),
            reference_price_high: Some(72000.0),
            score_history_json: "[]".to_string(),
        })
        .unwrap();

    let scored_second = service.run_eod_scoring().expect("eod scoring second call");
    assert_eq!(scored_second, 0, "must remain idempotent for same date");
    let rows = service
        .db
        .lock()
        .unwrap()
        .list_rich_picks_for_date("20261127")
        .unwrap();
    assert_eq!(rows[0].status, "PROPOSED");
}

#[tokio::test(flavor = "multi_thread")]
async fn public_krx_quotes_and_atr_protect_prices_from_shadow_overwrite() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let Ok(stream) = stream else { break };
            let mut reader = BufReader::new(stream);
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
            }
            let body = serde_json::json!({
                "chart": {
                    "result": [{
                        "meta": {
                            "regularMarketPrice": 179100.0,
                            "chartPreviousClose": 175000.0,
                            "regularMarketTime": 1764300000
                        },
                        "indicators": {
                            "quote": [{
                                "high": [182000.0, 181000.0, 182500.0, 183000.0],
                                "low": [175000.0, 174000.0, 175500.0, 176000.0],
                                "close": [178000.0, 179000.0, 179500.0, 179100.0],
                                "volume": [10000000, 11000000, 12000000, 13000000]
                            }]
                        }
                    }]
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = reader.get_mut().write_all(resp.as_bytes());
        }
    });

    let service = CockpitService::boot_in_memory().expect("boot");
    let client = PublicQuoteClient::with_base_url(format!("http://{addr}"));
    let updated = refresh_public_krx_quotes(&service, &client, &["005930".to_string()]).await;
    assert_eq!(updated, 1);
    assert_eq!(
        service.market_data_mode.lock().unwrap().as_str(),
        "PUBLIC_KRX"
    );
    assert!((service.prices.lock().unwrap()["005930"] - 179_100.0).abs() < 1e-6);
    assert!(service.atr_pcts.lock().unwrap()["005930"] > 0.025);

    // Shadow tick must not clobber real PUBLIC_KRX price with ~72,000 dummy price.
    service.run_shadow_tick(&["normal"]).unwrap();
    assert!((service.prices.lock().unwrap()["005930"] - 179_100.0).abs() < 1e-6);
}

#[test]
fn risk_off_regime_blocks_buy_and_hourly_check_preserves_prev_hour_diff() {
    let service = CockpitService::boot_in_memory().expect("boot");
    let h1 = kst_ts("2026-11-27T10:10:00+09:00");
    let h2 = kst_ts("2026-11-27T11:10:00+09:00");
    let h2_again = kst_ts("2026-11-27T11:25:00+09:00");

    service.set_clock_override(Some(h1));
    service.freshness.lock().unwrap().record_success(h1);
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C03-02".parse().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.8,
            },
        );
    }
    service.run_hourly_situation_check().unwrap();

    // Advance to next hour and light C04-01.
    service.set_clock_override(Some(h2));
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C04-01".parse().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 2,
                velocity_5m: 2,
                polarity: 0.7,
            },
        );
    }
    let check1 = service.run_hourly_situation_check().unwrap();
    assert!(check1["history"].as_array().unwrap().len() >= 2);
    assert!(check1["situation"]["newly_lit"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["cell_id"] == "C04-01"));

    // Duplicate click in the same KST hour must still compare against h1 so C04-01 stays newly_lit.
    service.set_clock_override(Some(h2_again));
    let check2 = service.run_hourly_situation_check().unwrap();
    assert!(check2["situation"]["newly_lit"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["cell_id"] == "C04-01"));

    // Trigger RiskOff via system-risk cell C01-08 <= -0.50 -> blocks BUY generation.
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C01-08".parse().unwrap(),
            AttentionInputs {
                independent_sources: 5,
                categories: 3,
                velocity_5m: 3,
                polarity: -0.85,
            },
        );
    }
    service.freshness.lock().unwrap().record_success(h2_again);
    let risk_off = service.run_hourly_situation_check().unwrap();
    assert_eq!(risk_off["situation"]["regime"], "RISK_OFF");
    assert_eq!(service.recalculate_picks().unwrap(), 0);
    assert!(service.picks_json_value().is_empty());
}

#[test]
fn holdings_playbook_no_fake_zero_pnl_eod_alert_and_scorecard_and_openbot() {
    let data_dir = unique_temp_dir("full_w6b");
    let openbot_dir = data_dir.join("openbot");
    std::fs::create_dir_all(&openbot_dir).unwrap();

    let service = CockpitService::boot_with_paths(BootPaths {
        resource_root: resolve_root(),
        data_root: data_dir.clone(),
    })
    .expect("boot");

    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);

    // 1) Upsert HOLDING for an unpriced custom ticker -> pnl_pct must be Null (never 0.0%).
    let h_unpriced = service
        .upsert_holding_json(&serde_json::json!({
            "ticker": "999888",
            "name_ko": "테스트종목",
            "kind": "HOLDING",
            "quantity": 10,
            "avg_price": 50_000.0,
            "notes": "초기 메모"
        }))
        .unwrap();
    let unpriced_id = h_unpriced["id"].as_i64().unwrap();
    let pbs = service.holding_playbooks_json().unwrap();
    let pb = pbs["playbooks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ticker"] == "999888")
        .unwrap();
    assert!(pb["current_price_ref"].is_null());
    assert!(pb["pnl_pct"].is_null(), "must not fabricate 0.0% pnl_pct");

    // 2) Edit by id preserves fields; WATCH insert protects existing HOLDING avg_price/quantity.
    let h_samsung = service
        .upsert_holding_json(&serde_json::json!({
            "ticker": "005930",
            "kind": "HOLDING",
            "quantity": 10,
            "avg_price": 71_000.0,
            "notes": "보유중"
        }))
        .unwrap();
    let s_id = h_samsung["id"].as_i64().unwrap();
    service
        .upsert_holding_json(&serde_json::json!({
            "id": s_id,
            "quantity": 15,
            "notes": "추매 완료"
        }))
        .unwrap();
    service
        .upsert_holding_json(&serde_json::json!({
            "ticker": "005930",
            "kind": "WATCH",
            "notes": "관심 병행"
        }))
        .unwrap();
    service
        .set_focus_holding_json(Some("005930"))
        .expect("focus holding");
    let wl = service.watchlist_json().unwrap();
    let samsung_holding = wl["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["ticker"] == "005930" && h["kind"] == "HOLDING")
        .unwrap();
    assert_eq!(samsung_holding["quantity"], 15);
    assert_eq!(samsung_holding["avg_price"], 71_000.0);
    assert_eq!(samsung_holding["notes"], "추매 완료");
    assert_eq!(samsung_holding["is_focus"], true);

    // 3) EOD 15:18 window triggers alert on HOLDING.
    service.set_clock_override(Some(kst_ts("2026-11-27T15:18:00+09:00")));
    let alert = service.evaluate_and_persist_watchlist_alerts();
    assert!(alert.is_object(), "15:18 alert must be object: {alert}");
    let _ = service.remove_holding_json(unpriced_id);

    // 4) OpenBot briefing hot-reload.
    service.set_clock_override(Some(active_time));
    let briefing = OpenBotBriefing {
        schema_version: BRIEFING_SCHEMA_VERSION.to_string(),
        briefing_date: "20261127".to_string(),
        generated_at_kst: "2026-11-27T07:30:00+09:00".to_string(),
        generated_seq: 2,
        candidates: vec![BriefingCandidate {
            ticker: "005930".to_string(),
            name_ko: "삼성전자".to_string(),
            thesis_ko: "OpenBot 핫리로드 테스트".to_string(),
            catalyst_cells: vec!["C03-02".to_string()],
            entry_price_guide: 72_000.0,
            take_profit_guide: 76_000.0,
            stop_loss_guide: 69_500.0,
            confidence: 0.91,
            source_refs: vec![SourceRef {
                site_id: "dart".to_string(),
                rcept_no: None,
                title: "단일판매".to_string(),
            }],
        }],
        rejected: vec![],
        risk_flags: vec![],
        summary_ko: Some("핫리로드 완료".to_string()),
        deepseek_used: false,
        payload_sha256: String::new(),
    };
    write_briefing_atomic(&openbot_dir, &briefing).unwrap();
    assert!(service.reload_openbot_briefings().unwrap());
    assert!(service.briefing.lock().unwrap().is_some());

    // 5) 15:10 LOCKED & 15:20 EXPIRED lifecycle transitions.
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C03-02".parse().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 3,
                velocity_5m: 3,
                polarity: 0.8,
            },
        );
    }
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);
    assert!(service.recalculate_picks().unwrap() >= 1);

    service.set_clock_override(Some(kst_ts("2026-11-27T15:12:00+09:00")));
    service.sync_pick_lifecycle().unwrap();
    assert!(service
        .picks_json_value()
        .iter()
        .all(|p| p["status"] == "LOCKED"));

    service.set_clock_override(Some(kst_ts("2026-11-27T15:22:00+09:00")));
    service.sync_pick_lifecycle().unwrap();
    assert!(service
        .picks_json_value()
        .iter()
        .all(|p| p["status"] == "EXPIRED"));

    // 6) Connector health fields + scorecard `hit` + age_minutes parsing.
    let health = service.connector_health_json().unwrap();
    let opendart = health["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["site_id"] == "c09_opendart_list")
        .unwrap();
    assert!(opendart["domain"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(opendart["protocol"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(opendart["feasibility"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    assert!(opendart["missing_env_keys"].is_array());

    service.set_clock_override(Some(kst_ts("2026-11-27T15:36:00+09:00")));
    let _ = service.run_eod_scoring().unwrap();
    let sc = service.forward_scorecard_json().unwrap();
    assert!(sc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["hit"].is_boolean()));
    assert!(sc["daily_records"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d.get("hits").is_some()
            && d.get("misses").is_some()
            && d.get("scored_count").is_some()));

    assert_eq!(
        compute_age_minutes("2026-11-27T01:00:00Z", kst_ts("2026-11-27T10:30:00+09:00")),
        Some(30)
    );

    let _ = Db::open_in_memory(); // silence unused import if needed
    let _ = std::fs::remove_dir_all(data_dir);
}
