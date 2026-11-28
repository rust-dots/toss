//! Wave 8B integration tests for:
//! - `GET /api/sector-desk` & `snapshot.sector_desk` + `quote_snapshots` 3-month OHLCV wiring
//! - Human-confirmed Toss readiness / buying-power / sellable-quantity endpoints
//! - 5-layer manual order validation (`manual_confirmation_required`, `stale_confirmation`,
//!   `invalid_client_order_id`, format errors, DART fail-closed, per-ticker mine isolation,
//!   KRX equity/ETF tick grid, notional caps, `<= 3.0%` downside shield, `toss_keys_missing`)
//! - Full mock Toss OpenAPI roundtrip sharing ONE `TokenManager` across read-only and manual clients

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Path as AxumPath, Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get as axum_get, post as axum_post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use cockpit_app::background::refresh_public_krx_quotes;
use cockpit_app::server::AppState;
use cockpit_app::service::{CockpitService, MANUAL_ORDER_WINDOW_NOTICE_KO};
use cockpit_core::db::RawItem;
use cockpit_core::{AttentionInputs, CellId, RawItemSignalRow};
use cockpit_engine::jev::GateMode;
use cockpit_toss::PublicQuoteClient;
use serde_json::{json, Value};

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct EnvGuard {
    saved: Vec<(&'static str, Option<String>)>,
}

impl EnvGuard {
    fn set(vars: &[(&'static str, Option<&str>)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for (key, val) in vars {
            saved.push((*key, std::env::var(key).ok()));
            match val {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, prev) in self.saved.drain(..).rev() {
            match prev {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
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

#[allow(clippy::too_many_arguments)]
fn seed_signal(
    service: &CockpitService,
    hash: &str,
    site_id: &str,
    category: &str,
    title: &str,
    cells: &[&str],
    hints: &[&str],
    polarity: f64,
    published_at: &str,
) {
    let db = service.db.lock().unwrap();
    let url = format!("https://dart.fss.or.kr/dsaf001/main.do?rcpNo={hash}");
    db.upsert_raw_item(&RawItem {
        id: hash.to_string(),
        site_id: site_id.to_string(),
        domain: "dart.fss.or.kr".to_string(),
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
        route_tier: "T0_OFFICIAL_REST".to_string(),
        title: title.to_string(),
        url,
        published_at: published_at.to_string(),
        cell_ids_json: serde_json::to_string(cells).unwrap(),
        ticker_hints_json: serde_json::to_string(hints).unwrap(),
        polarity,
        trust_weight: 0.95,
        quality_score: 92,
        quality_grade: "A".to_string(),
        cluster_u: 3,
        ingested_at: published_at.to_string(),
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn sector_desk_endpoint_snapshot_and_public_krx_ohlcv_wiring() {
    let _env_guard = ENV_LOCK.lock().await;
    let _cleared = EnvGuard::set(&[
        ("TOSS_CLIENT_ID", None),
        ("TOSS_CLIENT_SECRET", None),
        ("TOSS_ACCOUNT_SEQ", None),
        ("TOSS_API_BASE_URL", None),
    ]);

    // Mock Yahoo chart endpoint with 22 bars so `PublicQuoteClient` fills 3mo OHLCV fields.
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
            let highs = vec![75_000.0; 22];
            let lows = vec![68_000.0; 22];
            let closes = vec![71_000.0; 22];
            let mut vols = vec![10_000_000u64; 21];
            vols.push(24_000_000u64);
            let body = json!({
                "chart": {
                    "result": [{
                        "meta": {
                            "regularMarketPrice": 72_000.0,
                            "regularMarketPreviousClose": 70_000.0,
                            "fiftyTwoWeekHigh": 95_000.0,
                            "fiftyTwoWeekLow": 58_000.0,
                            "regularMarketTime": 1_764_300_000
                        },
                        "indicators": {
                            "quote": [{
                                "high": highs,
                                "low": lows,
                                "close": closes,
                                "volume": vols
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
    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);

    let quote_client = PublicQuoteClient::with_base_url(format!("http://{addr}"));
    let refreshed =
        refresh_public_krx_quotes(&service, &quote_client, &["005930".to_string()]).await;
    assert_eq!(refreshed, 1);

    {
        let q_snaps = service.quote_snapshots.lock().unwrap();
        let snap = q_snaps.get("005930").expect("005930 quote_snapshot");
        assert!((snap.last_price - 72_000.0).abs() < 1e-6);
        assert!(snap.sma_20.is_some());
        assert!(snap.high_52w.is_some());
        assert!(snap.volume_ratio_20d.is_some_and(|v| v > 2.0));
        assert!(snap.atr_14.is_some());
        assert!(snap.atr_14_pct.is_some());
    }

    let base = spawn_server(test_state(service)).await;
    let (status, desk) = get(&base, "/api/sector-desk").await;
    assert_eq!(status, 200);
    assert_eq!(desk["ok"], true);
    assert_eq!(desk["sectors"].as_array().unwrap().len(), 9);
    assert!(desk["top_sector_id"].as_str().is_some());
    assert!(desk["active_sector_stocks"].is_array());
    assert!(desk["prime_value_volume_picks"].is_array());
    assert!(desk["sell_desk_alerts"].is_array());
    assert!(!desk["read_only_notice_ko"]
        .as_str()
        .unwrap_or("")
        .is_empty());

    // Lowercase/trimmed sector override works.
    let (status, c03) = get(&base, "/api/sector-desk?sector=%20c03%20").await;
    assert_eq!(status, 200);
    assert_eq!(c03["ok"], true);
    assert_eq!(c03["active_sector_id"], "C03");
    let samsung = c03["active_sector_stocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["ticker"] == "005930")
        .expect("005930 in C03");
    assert_eq!(samsung["highlight_tier"], "PRIME_VALUE_VOLUME");
    assert!(samsung["downside_shield"]["max_loss_pct"].as_f64().unwrap() <= 3.0);

    // Invalid sector query rejects with HTTP 400 invalid_sector.
    for bad in ["C10", "C99", "foo", ""] {
        let (status, err) = get(&base, &format!("/api/sector-desk?sector={bad}")).await;
        assert_eq!(status, 400, "sector={bad}");
        assert_eq!(err["ok"], false);
        assert_eq!(err["error"], "invalid_sector");
    }

    // `GET /api/snapshot` carries `sector_desk`.
    let (status, snap) = get(&base, "/api/snapshot").await;
    assert_eq!(status, 200);
    assert!(snap["sector_desk"].is_object());
    assert_eq!(snap["sector_desk"]["sectors"].as_array().unwrap().len(), 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_order_five_layer_validation_enforced_when_keys_missing() {
    let _env_guard = ENV_LOCK.lock().await;
    let _cleared = EnvGuard::set(&[
        ("TOSS_CLIENT_ID", None),
        ("TOSS_CLIENT_SECRET", None),
        ("TOSS_ACCOUNT_SEQ", None),
        ("TOSS_API_BASE_URL", None),
    ]);

    let service = CockpitService::boot_in_memory().expect("boot");
    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);
    let now_ms = active_time.timestamp_millis();

    // Seed predictable KRX prices: 005930 @ 70,000, 069500 ETF @ 30,000, 035720 @ 40,000.
    {
        let mut prices = service.prices.lock().unwrap();
        prices.insert("005930".to_string(), 70_000.0);
        prices.insert("069500".to_string(), 30_000.0);
        prices.insert("035720".to_string(), 40_000.0);
        prices.remove("123456");
    }

    // Seed per-ticker mine on 035720 (must NOT block 005930 BUY or 035720 SELL).
    seed_signal(
        &service,
        "w8b-mine-035720",
        "c09_opendart_list",
        "C09",
        "카카오 전환사채(CB) 및 대규모 유상증자 결정",
        &["C09-06"],
        &["035720"],
        -0.90,
        "2026-11-27T01:25:00Z",
    );
    {
        let mut hm = service.heatmap.lock().unwrap();
        hm.update_cell(
            "C09-06".parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: 4,
                categories: 2,
                velocity_5m: 3,
                polarity: -0.85,
            },
        );
    }

    let base = spawn_server(test_state(service.clone())).await;

    // Keyless readiness & account GETs.
    let (status, readiness) = get(&base, "/api/toss/order-readiness?symbol=005930").await;
    assert_eq!(status, 200);
    assert_eq!(readiness["ok"], true);
    assert_eq!(readiness["enabled"], false);
    assert_eq!(readiness["manual_only"], true);
    assert_eq!(readiness["window_notice_ko"], MANUAL_ORDER_WINDOW_NOTICE_KO);
    assert!(readiness["cash_buying_power"].is_null());
    assert!(readiness["sellable_quantity"].is_null());

    let (status, bp_err) = get(&base, "/api/toss/buying-power").await;
    assert_eq!(status, 503);
    assert_eq!(bp_err["error"], "toss_keys_missing");

    let (status, sq_bad) = get(&base, "/api/toss/sellable-quantity?symbol=BAD").await;
    assert_eq!(status, 400);
    assert_eq!(sq_bad["error"], "invalid_symbol");

    let (status, sq_err) = get(&base, "/api/toss/sellable-quantity?symbol=005930").await;
    assert_eq!(status, 503);
    assert_eq!(sq_err["error"], "toss_keys_missing");

    // Layer 1: Human witness rejections.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": false,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-001",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(err["error"], "manual_confirmation_required");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": "true",
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-001b",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(err["error"], "manual_confirmation_required");

    for skewed_ms in [now_ms - 31_000, now_ms + 6_000] {
        let (status, err) = post_json(
            &base,
            "/api/toss/manual-orders",
            json!({
                "user_confirmed": true,
                "confirmed_at_ms": skewed_ms,
                "client_order_id": "w8b-002",
                "symbol": "005930",
                "side": "BUY",
                "order_type": "LIMIT",
                "quantity": "1",
                "price": "70000"
            }),
        )
        .await;
        assert_eq!(status, 400);
        assert_eq!(err["error"], "stale_confirmation");
    }

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "bad id!",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(err["error"], "invalid_client_order_id");

    // Layer 2: Format validation + DART fail-closed + Per-ticker mine isolation.
    for (patch, expected) in [
        (json!({"symbol": "AAPL"}), "invalid_symbol"),
        (json!({"side": "SHORT"}), "invalid_side"),
        (json!({"order_type": "STOP"}), "invalid_order_type"),
        (json!({"time_in_force": "IOC"}), "invalid_time_in_force"),
        (json!({"quantity": "0"}), "invalid_quantity"),
    ] {
        let mut req = json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-fmt",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "time_in_force": "DAY",
            "quantity": "1",
            "price": "70000"
        });
        for (k, v) in patch.as_object().unwrap() {
            req[k] = v.clone();
        }
        let (status, err) = post_json(&base, "/api/toss/manual-orders", req).await;
        assert_eq!(status, 400, "expected {expected}");
        assert_eq!(err["error"], expected);
    }

    // DART fail-closed in Live mode blocks BUY with 409, never blocks SELL.
    *service.gate_mode.lock().unwrap() = GateMode::Live;
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time - Duration::seconds(65));
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-dart-buy",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(err["error"], "dart_fail_closed");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-dart-sell",
            "symbol": "005930",
            "side": "SELL",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(err["error"], "toss_keys_missing");

    // Restore DART freshness, verify per-ticker mine blocks 035720 BUY but not 035720 SELL or 005930 BUY.
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-mine-buy",
            "symbol": "035720",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "40000"
        }),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(err["error"], "mine_blocked");
    assert!(err["detail"].as_str().is_some_and(|s| !s.is_empty()));

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-mine-sell",
            "symbol": "035720",
            "side": "SELL",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "40000"
        }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(err["error"], "toss_keys_missing");

    // Layer 3: Tick grid, notional caps & <= 3.0% downside shield.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-tick-eq",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70050"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "tick_misaligned");

    // ETF 069500 is outside the KOSPI common universe, so the buy stops at 422.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-tick-etf",
            "symbol": "069500",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "30005"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "unsupported_instrument");

    // High value (>= 100M KRW) requires acknowledgement; > 3B KRW hard blocked.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-hv",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "2000",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "high_value_confirmation_required");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-max",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "50000",
            "price": "70000",
            "high_value_acknowledged": true
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "max_order_amount_exceeded");

    // Limit BUY exceeding <= 3.0% distance above stop_loss_ref rejects unless downside_acknowledged.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-shield-hi",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "75000"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "downside_shield_warning");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-shield-ok",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "75000",
            "downside_acknowledged": true
        }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(err["error"], "toss_keys_missing");

    // Unpriced ticker MARKET -> market_notional_unknown; LIMIT without downside_acknowledged -> downside_shield_unchecked.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-mkt-unk",
            "symbol": "000270",
            "side": "BUY",
            "order_type": "MARKET",
            "quantity": "1"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "market_notional_unknown");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-unpriced-lim",
            "symbol": "000270",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "10000"
        }),
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(err["error"], "downside_shield_unchecked");

    // Cancel Layer 1 & Layer 4.
    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders/ord-1/cancel",
        json!({
            "user_confirmed": false,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-cancel-1"
        }),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(err["error"], "manual_confirmation_required");

    let (status, err) = post_json(
        &base,
        "/api/toss/manual-orders/ord-1/cancel",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "w8b-cancel-2"
        }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(err["error"], "toss_keys_missing");
}

#[derive(Clone, Default)]
struct MockTossState {
    token_hits: Arc<AtomicUsize>,
    account_headers: Arc<Mutex<Vec<String>>>,
    auth_headers: Arc<Mutex<Vec<String>>>,
    posted_bodies: Arc<Mutex<Vec<Value>>>,
}

async fn mock_oauth_token(AxumState(state): AxumState<MockTossState>) -> Json<Value> {
    state.token_hits.fetch_add(1, Ordering::SeqCst);
    Json(json!({
        "access_token": "tok-shared-single",
        "token_type": "Bearer",
        "expires_in": 3600
    }))
}

fn record_auth(headers: &HeaderMap, state: &MockTossState, require_account: bool) {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        state.auth_headers.lock().unwrap().push(auth.to_string());
    }
    if require_account {
        let acct = headers
            .get("x-tossinvest-account")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        state.account_headers.lock().unwrap().push(acct);
    }
}

async fn mock_quotes(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
) -> Json<Value> {
    record_auth(&headers, &state, false);
    Json(json!({
        "result": [{
            "symbol": "005930",
            "timestamp": "2026-11-27T01:30:00Z",
            "lastPrice": "70500",
            "currency": "KRW"
        }]
    }))
}

async fn mock_stocks(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    record_auth(&headers, &state, false);
    let sym = q.get("symbols").cloned().unwrap_or_else(|| "005930".into());
    Json(json!({
        "result": [{
            "symbol": sym,
            "name": "삼성전자",
            "market": "KOSPI",
            "status": "ACTIVE",
            "securityType": "STOCK",
            "koreanMarketDetail": {
                "liquidationTrading": false,
                "nxtSupported": true,
                "krxTradingSuspended": false
            }
        }]
    }))
}

async fn mock_buying_power(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
) -> Json<Value> {
    record_auth(&headers, &state, true);
    Json(json!({
        "result": {
            "currency": "KRW",
            "cashBuyingPower": "9500000"
        }
    }))
}

async fn mock_sellable_quantity(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
) -> Json<Value> {
    record_auth(&headers, &state, true);
    Json(json!({
        "result": {
            "sellableQuantity": "25"
        }
    }))
}

async fn mock_create_order(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    record_auth(&headers, &state, true);
    state.posted_bodies.lock().unwrap().push(body.clone());
    let cid = body
        .get("clientOrderId")
        .and_then(Value::as_str)
        .unwrap_or("win-default");
    (
        StatusCode::OK,
        Json(json!({
            "result": {
                "orderId": "ord-mock-101",
                "clientOrderId": cid
            }
        })),
    )
}

async fn mock_cancel_order(
    AxumState(state): AxumState<MockTossState>,
    headers: HeaderMap,
    AxumPath(_id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    record_auth(&headers, &state, true);
    (
        StatusCode::OK,
        Json(json!({
            "result": {
                "orderId": "cancel-mock-202"
            }
        })),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn mock_toss_roundtrip_shares_single_token_and_account_header() {
    let _env_guard = ENV_LOCK.lock().await;

    let mock_state = MockTossState::default();
    let mock_router = Router::new()
        .route("/oauth2/token", axum_post(mock_oauth_token))
        .route("/api/v1/market-data/quotes", axum_get(mock_quotes))
        .route("/api/v1/stocks", axum_get(mock_stocks))
        .route("/api/v1/buying-power", axum_get(mock_buying_power))
        .route(
            "/api/v1/sellable-quantity",
            axum_get(mock_sellable_quantity),
        )
        .route("/api/v1/orders", axum_post(mock_create_order))
        .route("/api/v1/orders/:id/cancel", axum_post(mock_cancel_order))
        .with_state(mock_state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, mock_router).await.unwrap();
    });

    let mock_url = format!("http://{mock_addr}");
    let _env_vars = EnvGuard::set(&[
        ("TOSS_CLIENT_ID", Some("cid-mock")),
        ("TOSS_CLIENT_SECRET", Some("sec-mock")),
        ("TOSS_ACCOUNT_SEQ", Some("42")),
        ("TOSS_API_BASE_URL", Some(&mock_url)),
    ]);

    let service = CockpitService::boot_in_memory().expect("boot with toss env");
    assert_eq!(service.shares_single_toss_token_manager(), Some(true));

    let active_time = kst_ts("2026-11-27T10:30:00+09:00");
    service.set_clock_override(Some(active_time));
    service
        .freshness
        .lock()
        .unwrap()
        .record_success(active_time);
    service
        .prices
        .lock()
        .unwrap()
        .insert("005930".into(), 70_000.0);
    let now_ms = active_time.timestamp_millis();

    // Exercise read-only client first, then manual order HTTP routes via the same service.
    let client = service
        .toss_rest
        .lock()
        .unwrap()
        .clone()
        .expect("toss_rest");
    let quotes = client
        .fetch_multi_quotes_readonly(&["005930".to_string()])
        .await
        .expect("readonly quotes");
    assert!((quotes["005930"] - 70_500.0).abs() < 1e-6);

    let base = spawn_server(test_state(service)).await;

    let (status, readiness) = get(&base, "/api/toss/order-readiness?symbol=005930").await;
    assert_eq!(status, 200);
    assert_eq!(readiness["enabled"], true);
    assert_eq!(readiness["has_trading_scope"], true);
    assert_eq!(readiness["account_bound"], true);
    assert_eq!(readiness["cash_buying_power"], "9500000");
    assert_eq!(readiness["sellable_quantity"], "25");

    let (status, bp) = get(&base, "/api/toss/buying-power").await;
    assert_eq!(status, 200);
    assert_eq!(bp["currency"], "KRW");
    assert_eq!(bp["cash_buying_power"], "9500000");

    let (status, sq) = get(&base, "/api/toss/sellable-quantity?symbol=005930").await;
    assert_eq!(status, 200);
    assert_eq!(sq["symbol"], "005930");
    assert_eq!(sq["sellable_quantity"], "25");

    let (status, created) = post_json(
        &base,
        "/api/toss/manual-orders",
        json!({
            "userConfirmed": true,
            "confirmedAtMs": now_ms,
            "clientOrderId": "win-mock-001",
            "symbol": "005930",
            "side": "BUY",
            "orderType": "LIMIT",
            "timeInForce": "DAY",
            "quantity": "5",
            "price": "70000"
        }),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(created["ok"], true);
    assert_eq!(created["order_id"], "ord-mock-101");
    assert_eq!(created["client_order_id"], "win-mock-001");

    let (status, cancelled) = post_json(
        &base,
        "/api/toss/manual-orders/ord-mock-101/cancel",
        json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "win-mock-cancel-001"
        }),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(cancelled["ok"], true);
    assert_eq!(cancelled["order_id"], "cancel-mock-202");
    assert_eq!(cancelled["cancelled_order_id"], "ord-mock-101");

    assert_eq!(
        mock_state.token_hits.load(Ordering::SeqCst),
        1,
        "read-only and manual clients must share ONE token issuance"
    );
    let accts = mock_state.account_headers.lock().unwrap();
    assert!(!accts.is_empty());
    assert!(accts.iter().all(|a| a == "42"));
    let auths = mock_state.auth_headers.lock().unwrap();
    assert!(auths.iter().all(|a| a == "Bearer tok-shared-single"));
    let posted = mock_state.posted_bodies.lock().unwrap();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0]["clientOrderId"], "win-mock-001");
    assert_eq!(posted[0]["confirmHighValueOrder"], false);
}
