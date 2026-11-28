//! Desktop shell contract tests through the real Tauri IPC dispatcher.
//! All tests assert the READ-ONLY Zero Order Surface contract.

use std::path::Path;
use std::sync::Arc;

use chrono::{Duration, Utc};
use cockpit_app::service::{kst_today_compact, CockpitService};
use cockpit_collector::{health::env_satisfied, SpecLoader};
use cockpit_core::{AttentionInputs, CellId, RecommendedPick};
use radial_cockpit_tauri_lib::{boot_service, invoke_handler, manage_service};
use serde_json::{json, Value};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY,
};
use tauri::webview::InvokeRequest;
use tauri::{WebviewWindow, WebviewWindowBuilder};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn root_path(rel: &str) -> std::path::PathBuf {
    Path::new(ROOT).join(rel)
}

/// tauri.conf.json: product identity, window title/size, capabilities, and
/// frontendDist pointing at the Vite build output.
#[test]
fn tauri_conf_matches_contract() {
    let raw = std::fs::read_to_string(root_path("tauri.conf.json")).expect("tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(conf["productName"], "Radial Intelligence Cockpit");
    assert_eq!(conf["version"], "0.1.0");
    assert_eq!(conf["identifier"], "com.andong.radialcockpit");
    assert_eq!(conf["build"]["frontendDist"], "../ui/dist");
    assert_eq!(conf["build"]["devUrl"], "http://localhost:5173");
    assert_eq!(
        conf["build"]["beforeBuildCommand"]["script"],
        "npm --prefix ../ui run build"
    );
    assert_eq!(conf["build"]["beforeBuildCommand"]["cwd"], ".");
    assert_eq!(
        conf["bundle"]["resources"],
        json!(["../connectors/*.spec.json", "../config/*.json"])
    );
    assert_eq!(
        conf["app"]["windows"][0]["title"],
        "Radial Intelligence Cockpit — 토스 수동 집행 지원 상황실"
    );
    assert_eq!(conf["app"]["windows"][0]["width"], 1480);
    assert_eq!(conf["app"]["windows"][0]["height"], 920);
    assert_eq!(conf["app"]["security"]["capabilities"][0], "default");
}

#[cfg(feature = "custom-protocol")]
#[test]
fn default_build_embeds_the_frontend() {
    let context: tauri::Context<MockRuntime> = tauri::generate_context!();
    assert!(!tauri::is_dev());
    let index = context
        .assets()
        .get(&"index.html".into())
        .expect("embedded index.html");
    let html = std::str::from_utf8(&index).unwrap();
    assert!(html.contains("id=\"root\""));
    assert!(html.contains("/assets/"));
    let target = Path::new(env!("CARGO_BIN_EXE_radial-cockpit-tauri"))
        .parent()
        .unwrap();
    assert_eq!(
        SpecLoader::new(target.join("_up_/connectors"))
            .spec_files()
            .unwrap()
            .len(),
        40
    );
    assert!(target.join("_up_/config/cell_catalog.json").is_file());
}

struct Desktop {
    window: WebviewWindow<MockRuntime>,
    app: tauri::App<MockRuntime>,
    service: Arc<CockpitService>,
    data: tempfile::TempDir,
}

impl Desktop {
    fn new() -> Self {
        Self::start(tempfile::tempdir().unwrap())
    }

    fn start(data: tempfile::TempDir) -> Self {
        let service = boot_service(None, data.path().into(), None).unwrap();
        let app = mock_builder()
            .invoke_handler(invoke_handler())
            .build(mock_context(noop_assets()))
            .unwrap();
        manage_service(&app, service.clone()).unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        Self {
            window,
            app,
            service,
            data,
        }
    }

    fn restart(self) -> Self {
        let Self {
            window,
            app,
            service,
            data,
        } = self;
        drop((window, app, service));
        Self::start(data)
    }

    fn invoke(&self, command: &str, args: Value) -> Result<Value, Value> {
        get_ipc_response(
            &self.window,
            InvokeRequest {
                cmd: command.into(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize().unwrap())
    }

    fn call(&self, command: &str, args: Value) -> Value {
        self.invoke(command, args)
            .unwrap_or_else(|err| panic!("{command}: {err}"))
    }
}

#[test]
fn trace_and_cell_evidence_accept_both_ipc_keys() {
    let desktop = Desktop::new();
    let by_code = desktop.call("trace_ticker", json!({"code": "005930"}));
    let by_ticker = desktop.call(
        "trace_ticker",
        json!({"ticker": "005930", "code": "unknown"}),
    );
    assert_eq!(by_code, by_ticker);
    assert_eq!(by_code["ticker"], "005930");
    assert!(!by_code["name_ko"].as_str().unwrap().is_empty());
    {
        *desktop.service.heatmap.lock().unwrap() = Default::default();
    }
    let idle = desktop.call("trace_ticker", json!({"code": "005930"}));
    assert_eq!(idle["ok"], true);
    assert_eq!(idle["cause_cells"], json!([]));
    assert_eq!(
        desktop.invoke("trace_ticker", json!({"code": "unknown"})),
        Err(json!("ticker_not_found"))
    );
    let snake = desktop.call("get_cell_evidence", json!({"cell_id": "C01-01"}));
    let camel = desktop.call("get_cell_evidence", json!({"cellId": "C01-01"}));
    assert_eq!(snake, camel);
    assert_eq!(snake["cell_id"], "C01-01");
    assert!(snake["evidence"].is_array());
    assert_eq!(
        desktop.invoke("get_cell_evidence", json!({"cellId": "C01-11"})),
        Err(json!("cell_not_found"))
    );
}

#[test]
fn pin_changes_live_attention_and_snapshot_immediately() {
    let desktop = Desktop::new();
    let cell_id = "C01-01";
    let cell: CellId = cell_id.parse().unwrap();
    let original = desktop.service.heatmap.lock().unwrap().update_cell(
        cell,
        AttentionInputs {
            independent_sources: 1,
            categories: 1,
            velocity_5m: 1,
            polarity: 0.1,
        },
    );
    let pin = desktop.call("set_cell_pin", json!({"cell_id": cell_id, "weight": 2}));
    assert_eq!(pin["w_pin"], 2.0);
    assert!(pin["picks"].is_array());
    let snapshot = desktop.call("get_initial_snapshot", json!({}));
    assert_eq!(snapshot["market_data_mode"], "SHADOW");
    let cells = snapshot["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 100);
    let pinned = cells.iter().find(|row| row["cell_id"] == cell_id).unwrap();
    assert_eq!(pinned["attention_score"], original.attention_score * 2.0);
    assert_eq!(pinned["w_pin"], 2.0);
    let muted = desktop.call("set_cell_pin", json!({"cell_id": cell_id, "weight": 0}));
    assert_eq!(muted["w_pin"], 0.0);
    assert_eq!(
        desktop
            .service
            .heatmap
            .lock()
            .unwrap()
            .cell(cell)
            .unwrap()
            .attention_score,
        0.0
    );
    assert_eq!(
        desktop.invoke("set_cell_pin", json!({"cell_id": cell_id, "weight": 1.5})),
        Err(json!("invalid_weight"))
    );
    assert_eq!(
        desktop.invoke("set_cell_pin", json!({"cell_id": "C11-01", "weight": 2})),
        Err(json!("cell_not_found"))
    );
}

#[test]
fn desktop_restart_restores_pins_and_both_kinds_of_focus() {
    let desktop = Desktop::new();
    let cell_id = "C10-03";
    desktop.call("set_cell_pin", json!({"cell_id": cell_id, "weight": 0}));
    desktop.call("upsert_watchlist_holding", json!({"ticker": "005930"}));
    desktop.call("set_focus_holding", json!({"ticker": "005930"}));
    let desktop = desktop.restart();
    assert_eq!(
        desktop.call("get_watchlist", json!({}))["holdings"][0]["is_focus"],
        true
    );
    assert_eq!(
        desktop
            .service
            .heatmap
            .lock()
            .unwrap()
            .pin_weight(cell_id.parse().unwrap())
            .0,
        0.0
    );

    desktop.call("upsert_watchlist_holding", json!({"ticker": "123456"}));
    assert_eq!(
        desktop.call("set_focus_holding", json!({"ticker": "123456"}))["risk_cells"],
        json!([])
    );
    let desktop = desktop.restart();
    let watchlist = desktop.call("get_watchlist", json!({}));
    assert!(watchlist["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["is_focus"] == (row["ticker"] == "123456")));
    desktop.call("set_focus_holding", json!({}));
    let desktop = desktop.restart();
    assert!(desktop.call("get_watchlist", json!({}))["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["is_focus"] == false));
}

#[test]
fn holdings_inline_edits_validate_inputs_and_keep_watch_rows_separate() {
    let desktop = Desktop::new();
    let created = desktop.call("upsert_watchlist_holding", json!({
        "ticker": "005930", "kind": "HOLDING", "quantity": 2, "avg_price": 60000, "notes": "initial"
    }));
    let id = created["id"].as_str().unwrap();
    assert_eq!(created["quantity"], 2);
    assert_eq!(created["notes"], "initial");
    assert_eq!(created["is_focus"], false);
    assert!(created["risk_cells"].is_array());
    for invalid in [
        json!({"quantity": 1.5}),
        json!({"quantity": 0}),
        json!({"quantity": 1e22}),
        json!({"avg_price": -1}),
        json!({"avg_price": 0}),
    ] {
        let mut invalid = invalid;
        invalid["ticker"] = json!("005930");
        invalid["id"] = json!(id);
        assert_eq!(
            desktop.invoke("upsert_watchlist_holding", invalid),
            Err(json!("invalid_holding_input"))
        );
    }
    let focus = desktop.call("set_focus_holding", json!({"code": "005930"}));
    assert_eq!(focus["ticker"], "005930");
    assert!(!focus["risk_cells"].as_array().unwrap().is_empty());
    let edit = desktop.call(
        "upsert_watchlist_holding",
        json!({
            "id": id.parse::<i64>().unwrap(), "ticker": "005930", "quantity": 5, "notes": "edited"
        }),
    );
    assert_eq!(edit["id"], id);
    assert_eq!(edit["kind"], "HOLDING");
    assert_eq!(edit["quantity"], 5);
    assert_eq!(edit["avg_price"], 60000.0);
    assert_eq!(edit["notes"], "edited");
    assert_eq!(edit["is_focus"], true);
    assert!(edit["name_ko"].is_string() && edit["alert_level"].is_string());
    let watch = desktop.call(
        "upsert_watchlist_holding",
        json!({"ticker": "005930", "kind": "WATCH", "quantity": 1, "avg_price": 10}),
    );
    assert_ne!(watch["id"], id);
    assert_eq!(watch["quantity"], Value::Null);
    assert_eq!(
        desktop.invoke(
            "upsert_watchlist_holding",
            json!({"id": id, "ticker": "005930", "kind": "WATCH", "quantity": 9})
        ),
        Err(json!("holding_not_found"))
    );
    let holdings = desktop.call("get_watchlist", json!({}));
    let held = holdings["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == id)
        .unwrap();
    assert_eq!(held["quantity"], 5);
    assert_eq!(held["is_focus"], true);

    desktop.call(
        "upsert_watchlist_holding",
        json!({"ticker": "000660", "kind": "WATCH"}),
    );
    assert_eq!(
        desktop.call(
            "set_focus_holding",
            json!({"cell_id": "005930", "tickers": ["000660"]})
        )["ticker"],
        "000660"
    );
    let holdings = desktop.call("get_watchlist", json!({}));
    assert!(holdings["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["is_focus"] == (row["ticker"] == "000660")));
    let cleared = desktop.call("set_focus_holding", json!({"ticker": ""}));
    assert_eq!(cleared["ticker"], "");
    assert_eq!(cleared["risk_cells"], json!([]));
    assert!(desktop.call("get_watchlist", json!({}))["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["is_focus"] == false));
    assert_eq!(
        desktop.call("remove_watchlist_holding", json!({"id": id}))["active"],
        false
    );
}

#[test]
fn dated_picks_and_scorecard_use_persisted_rows() {
    let desktop = Desktop::new();
    let db = desktop.service.db.lock().unwrap();
    let fixtures = [
        ("20251126", "005930", 1, "BUY", "SCORED", true, 4.0),
        ("20251126", "000660", 2, "ROTATE", "SCORED", false, -2.0),
        ("20251126", "373220", 3, "BUY", "NO_PRICE", false, 0.0),
        ("20251127", "005930", 1, "BUY", "SCORED", true, 6.0),
    ];
    for (date, ticker, rank, verdict, outcome, hit, ret) in fixtures {
        let id = format!("{date}-{ticker}");
        db.upsert_recommended_pick(&RecommendedPick {
            id: id.clone(),
            pick_date: date.into(),
            ticker: ticker.into(),
            company_name: ticker.into(),
            verdict: verdict.into(),
            rank,
            evidence_cells: "C01-01,C02-02".into(),
            reference_price_low: Some(100.0),
            reference_price_high: None,
            score_history_json: "[]".into(),
        })
        .unwrap();
        let result = json!({"scored_result": outcome, "hit": hit, "forward_return_pct": ret});
        db.update_pick_status_and_score(
            &id,
            "SCORED",
            Some(0.0),
            Some("2025-11-27T06:35:00Z"),
            Some(&result.to_string()),
        )
        .unwrap();
    }
    drop(db);
    let today = desktop.call("get_recommended_picks", json!({}));
    assert_eq!(today["pick_date"], kst_today_compact());
    let historical = desktop.call("get_recommended_picks", json!({"date": "20251126"}));
    assert_eq!(historical["pick_date"], "20251126");
    assert_eq!(historical["picks"].as_array().unwrap().len(), 2);
    assert_eq!(
        historical["picks"][0]["trace_cells"],
        json!(["C01-01", "C02-02"])
    );
    assert_eq!(
        desktop.call("get_recommended_picks", json!({"date": "20250101"}))["picks"],
        json!([])
    );
    for date in ["2025-11-26", "20250229", "2025116"] {
        assert_eq!(
            desktop.invoke("get_recommended_picks", json!({"date": date})),
            Err(json!("invalid_pick_date"))
        );
    }

    let card = desktop.call("get_forward_scorecard", json!({}));
    let daily = card["daily_records"].as_array().unwrap();
    assert_eq!(daily.len(), 2);
    assert_eq!(daily[0]["date"], "20251126");
    assert_eq!(daily[0]["picks_count"], 3);
    assert_eq!(daily[0]["scored_count"], 2);
    assert_eq!(daily[0]["hits"], 1);
    assert_eq!(daily[0]["misses"], 1);
    assert_eq!(daily[0]["hit_rate_pct"], 50.0);
    assert_eq!(daily[0]["avg_return_pct"], 1.0);
    assert_eq!(daily[0]["cumulative_return_pct"], 2.0);
    let rows = card["scored_rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row["hit"].is_boolean()));
    assert!(
        !rows.iter().find(|row| row["ticker"] == "373220").unwrap()["scored"]
            .as_bool()
            .unwrap()
    );
    let summary = &card["summary"];
    for (key, daily_key) in [
        ("picks_count", "picks_count"),
        ("total_scored", "scored_count"),
        ("hits", "hits"),
        ("misses", "misses"),
    ] {
        assert_eq!(
            summary[key],
            daily
                .iter()
                .map(|day| day[daily_key].as_u64().unwrap())
                .sum::<u64>()
        );
    }
    assert_eq!(
        summary["hits"],
        rows.iter().filter(|row| row["hit"] == true).count()
    );
    assert_eq!(summary["avg_return_pct"], 8.0 / 3.0);
    assert_eq!(summary["cumulative_return_pct"], 8.0);
    assert_eq!(
        daily[1]["cumulative_return_pct"],
        summary["cumulative_return_pct"]
    );
}

#[test]
fn connector_health_uses_specs_and_the_live_gate() {
    let desktop = Desktop::new();
    desktop
        .service
        .freshness
        .lock()
        .unwrap()
        .record_success(Utc::now() - Duration::seconds(61));
    let health = desktop.call("get_connector_health", json!({}));
    assert_eq!(health["dart_fail_closed"], true);
    assert!(health["dart_fresh_sec"].as_i64().unwrap() >= 61);
    let rows = health["connectors"].as_array().unwrap();
    assert_eq!(rows.len(), 40);
    for spec in &desktop.service.specs {
        let row = rows
            .iter()
            .find(|row| row["site_id"] == spec.site_id)
            .unwrap();
        assert_eq!(row["domain"], spec.domain);
        assert_eq!(row["protocol"], json!(spec.protocol));
        assert_eq!(row["feasibility"], json!(spec.feasibility));
        assert_eq!(
            row["missing_env_keys"],
            json!(spec
                .auth_env
                .iter()
                .filter(|key| !env_satisfied(key))
                .collect::<Vec<_>>())
        );
    }
    desktop
        .service
        .freshness
        .lock()
        .unwrap()
        .record_success(Utc::now());
    assert_eq!(
        desktop.call("get_connector_health", json!({}))["dart_fail_closed"],
        false
    );
}

#[test]
fn get_connector_summary_reports_the_quiet_board_cache() {
    let desktop = Desktop::new();
    let summary = desktop.call("get_connector_summary", json!({}));
    assert_eq!(summary["total"], 40);
    let ok = summary["ok"].as_u64().unwrap();
    let degraded = summary["degraded"].as_u64().unwrap();
    let waiting_key = summary["waiting_key"].as_u64().unwrap();
    assert_eq!(ok + degraded + waiting_key, 40);
    assert!(summary["verified_live_ok"].as_u64().unwrap() <= ok);
    assert_eq!(summary["error_count"], 0);
    assert_eq!(summary["open_circuit_count"], 0);
    assert_eq!(summary["error_sites_omitted"], 0);
    let windows = summary["by_window"].as_object().unwrap();
    assert_eq!(windows.len(), 10);
    for index in 1..=10 {
        assert!(windows.contains_key(&format!("C{index:02}")));
    }
    assert_eq!(windows["C10"]["status"], "quote");
    assert!(summary.get("last_error").is_none());
}

#[test]
fn hourly_check_keeps_history_and_other_read_only_handlers_are_registered() {
    let desktop = Desktop::new();
    assert_eq!(
        desktop.call("trigger_shadow_cycle", json!({"scenario": "normal"}))["snapshot"]
            ["market_data_mode"],
        "SHADOW"
    );
    desktop.call("trigger_hourly_check", json!({}));
    let checked = desktop.call("trigger_hourly_check", json!({}));
    let current = desktop.call("get_hourly_situation", json!({}));
    assert_eq!(checked["history"], current["history"]);
    assert!(checked["history"].as_array().unwrap().len() >= 2);
    desktop.call(
        "upsert_watchlist_holding",
        json!({"ticker": "005930", "kind": "WATCH"}),
    );
    let playbooks = desktop.call("get_holding_playbooks", json!({}));
    assert!(playbooks["playbooks"][0]["read_only_notice_ko"].is_string());
    assert!(desktop.invoke("submit_order", json!({})).is_err());
}

#[test]
fn standalone_boot_provisions_specs_and_persists_a_file_db() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("standalone");
    let service = boot_service(None, root.clone(), None).unwrap();
    assert_eq!(service.root, root);
    assert_eq!(service.specs.len(), 40);
    let path = root.join("data/cockpit.db");
    assert_eq!(service.db.lock().unwrap().path(), Some(path.as_path()));
    assert!(path.is_file());
    let loader = SpecLoader::new(root.join("connectors"));
    assert_eq!(
        loader.load_all().unwrap(),
        SpecLoader::load_embedded().unwrap()
    );
    drop(service);
    std::fs::remove_file(root.join("connectors/c01_binance_ws.spec.json")).unwrap();

    let resource = data.path().join("resources/connectors");
    std::fs::create_dir_all(&resource).unwrap();
    let mut bundled_spec = SpecLoader::load_embedded()
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    bundled_spec.limitations.push("bundle fixture".into());
    std::fs::write(
        resource.join("c01_binance_ws.spec.json"),
        serde_json::to_vec(&bundled_spec).unwrap(),
    )
    .unwrap();
    let restarted = boot_service(None, root, Some(&resource)).unwrap();
    assert_eq!(restarted.specs.len(), 40);
    assert!(restarted.specs.contains(&bundled_spec));

    let bad_root = data.path().join("bad-root");
    std::fs::write(&bad_root, "a file is not a data directory").unwrap();
    let error = boot_service(None, bad_root, None).err().unwrap();
    assert!(error.to_string().contains("cockpit boot failed"));
}

/// capabilities/default.json: Tauri v2 schema, main window only, core-only
/// permissions (no shell/fs/http plugin surface).
#[test]
fn capabilities_default_is_core_only() {
    let raw = std::fs::read_to_string(root_path("capabilities/default.json")).expect("capability");
    let cap: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
    assert_eq!(cap["identifier"], "default");
    assert_eq!(cap["windows"][0], "main");
    let perms = cap["permissions"].as_array().expect("permissions array");
    for p in perms {
        let s = p.as_str().unwrap_or_default();
        assert!(
            s.starts_with("core:"),
            "non-core permission leaked into capability: {s}"
        );
    }
    assert!(perms.contains(&serde_json::json!("core:default")));
}

/// Icon assets: both PNGs carry a valid signature and RGBA bit depth
/// (8-bit color type 6 = RGBA 32-bit), and the ICO is a real binary.
#[test]
fn icons_are_valid_rgba_assets() {
    for name in ["32x32.png", "128x128.png"] {
        let bytes = std::fs::read(root_path("icons").join(name)).expect(name);
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{name} not a PNG");
        // IHDR: width, height, bit depth, color type
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let depth = bytes[24];
        let color_type = bytes[25];
        assert_eq!(
            (w, h),
            match name {
                "32x32.png" => (32, 32),
                _ => (128, 128),
            }
        );
        assert_eq!(depth, 8, "{name} bit depth");
        assert_eq!(color_type, 6, "{name} must be RGBA (color type 6)");
    }
    // icon.ico: ICONDIR (reserved=0, type=1, count>=1) + real payload.
    let ico = std::fs::read(root_path("icons/icon.ico")).expect("icon.ico");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert_eq!((reserved, icon_type), (0, 1), "not an ICO binary");
    assert!(count >= 1, "ICO has no image entries");
    let offset = u32::from_le_bytes([ico[18], ico[19], ico[20], ico[21]]);
    let size = u32::from_le_bytes([ico[14], ico[15], ico[16], ico[17]]);
    assert!(
        offset as usize + size as usize <= ico.len(),
        "ICO entry out of bounds"
    );
}

/// Zero Order Surface guard: tauri.conf.json and capabilities never declare
/// an order surface; commands are only the 17 read/watch handlers plus the 3
/// explicit human-confirmed manual Toss commands (asserted in the unit test
/// `assert_read_only_command_surface`).
#[test]
fn no_order_surface_in_manifests() {
    let conf = std::fs::read_to_string(root_path("tauri.conf.json")).unwrap();
    assert!(
        !conf.contains("order"),
        "order surface leaked into tauri.conf.json"
    );
    let cap = std::fs::read_to_string(root_path("capabilities/default.json")).unwrap();
    assert!(
        !cap.contains("order"),
        "order surface leaked into capabilities"
    );
}

#[test]
fn wave8_sector_desk_and_manual_toss_ipc_contracts() {
    let desktop = Desktop::new();
    let now_ms = desktop.service.now_utc().timestamp_millis();

    let snapshot = desktop.call("get_initial_snapshot", json!({}));
    assert!(snapshot["sector_desk"].is_object());
    assert_eq!(
        snapshot["sector_desk"]["sectors"].as_array().unwrap().len(),
        9
    );

    let desk = desktop.call("get_sector_desk", json!({}));
    assert_eq!(desk["ok"], true);
    assert_eq!(desk["sectors"].as_array().unwrap().len(), 9);
    assert!(desk["top_sector_id"].as_str().is_some());
    assert!(desk["active_sector_stocks"].is_array());
    assert!(!desk["read_only_notice_ko"]
        .as_str()
        .unwrap_or("")
        .is_empty());

    let desk_c03 = desktop.call("get_sector_desk", json!({"sector": "c03"}));
    assert_eq!(desk_c03["ok"], true);
    assert_eq!(desk_c03["active_sector_id"], "C03");
    assert_eq!(
        desktop.invoke("get_sector_desk", json!({"sector": "C99"})),
        Err(json!("invalid_sector"))
    );

    let readiness = desktop.call("get_toss_order_readiness", json!({"symbol": "005930"}));
    assert_eq!(readiness["ok"], true);
    assert_eq!(readiness["manual_only"], true);
    assert_eq!(
        readiness["window_notice_ko"],
        "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다."
    );
    if std::env::var("TOSS_CLIENT_ID")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        assert_eq!(readiness["enabled"], false);
        let summary = desktop.call("get_account_summary", json!({}));
        assert_eq!(summary["ok"], true);
        assert_eq!(summary["connected"], false);
        assert!(summary["positions"].as_array().unwrap().is_empty());
        assert!(summary.get("client_id").is_none());
        assert!(summary.get("client_secret").is_none());
        assert_eq!(
            desktop.invoke(
                "save_toss_credentials",
                json!({
                    "client_id": "",
                    "client_secret": "unused",
                    "account_seq": 1
                })
            ),
            Err(json!("invalid_credentials"))
        );
    }

    assert_eq!(
        desktop.invoke(
            "submit_manual_order",
            json!({
                "user_confirmed": false,
                "confirmed_at_ms": now_ms,
                "client_order_id": "tauri-test-001",
                "symbol": "005930",
                "side": "BUY",
                "order_type": "LIMIT",
                "time_in_force": "DAY",
                "quantity": "1",
                "price": "70000"
            })
        ),
        Err(json!("manual_confirmation_required"))
    );

    assert_eq!(
        desktop.invoke(
            "submit_manual_order",
            json!({
                "user_confirmed": true,
                "confirmed_at_ms": now_ms,
                "client_order_id": "tauri-test-002",
                "symbol": "005930",
                "side": "BUY",
                "order_type": "LIMIT",
                "time_in_force": "DAY",
                "quantity": "1",
                "price": "70050"
            })
        ),
        Err(json!("tick_misaligned"))
    );

    if std::env::var("TOSS_CLIENT_ID")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        let valid_px = desktop
            .service
            .prices
            .lock()
            .unwrap()
            .get("005930")
            .copied()
            .map(|p| ((p as u64) / 100) * 100)
            .filter(|&p| p > 0)
            .unwrap_or(70_000);
        assert_eq!(
            desktop.invoke(
                "submit_manual_order",
                json!({
                    "user_confirmed": true,
                    "confirmed_at_ms": now_ms,
                    "client_order_id": "tauri-test-003",
                    "symbol": "005930",
                    "side": "BUY",
                    "order_type": "LIMIT",
                    "time_in_force": "DAY",
                    "quantity": "1",
                    "price": valid_px.to_string(),
                    "downside_acknowledged": true
                })
            ),
            Err(json!("toss_keys_missing"))
        );
        assert_eq!(
            desktop.invoke(
                "cancel_manual_order",
                json!({
                    "order_id": "ord-1",
                    "user_confirmed": false,
                    "confirmed_at_ms": now_ms,
                    "client_order_id": "tauri-cancel-001"
                })
            ),
            Err(json!("manual_confirmation_required"))
        );
        assert_eq!(
            desktop.invoke(
                "cancel_manual_order",
                json!({
                    "order_id": "ord-1",
                    "user_confirmed": true,
                    "confirmed_at_ms": now_ms,
                    "client_order_id": "tauri-cancel-002"
                })
            ),
            Err(json!("toss_keys_missing"))
        );
    }
}
