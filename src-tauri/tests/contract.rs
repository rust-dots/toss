//! Desktop shell contract tests: manifest/config validation + icon assets.
//! All tests assert the READ-ONLY Zero Order Surface contract.

use std::path::Path;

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
        conf["app"]["windows"][0]["title"],
        "Radial Intelligence Cockpit (100% Read-Only)"
    );
    assert_eq!(conf["app"]["windows"][0]["width"], 1480);
    assert_eq!(conf["app"]["windows"][0]["height"], 920);
    assert_eq!(conf["app"]["security"]["capabilities"][0], "default");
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
/// an order surface; commands are only the 11 read/watch handlers (asserted
/// in the unit test `assert_read_only_command_surface`).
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
