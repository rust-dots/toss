//! Minimal boot smoke test (isolated to localize the hang).

#[test]
fn boot_smoke() {
    let service = cockpit_app::service::CockpitService::boot_in_memory().expect("boot");
    let health = service.db.lock().unwrap().list_connector_health().unwrap();
    assert_eq!(health.len(), 40);
}

#[test]
fn resolve_root_smoke() {
    let root = cockpit_app::service::resolve_root();
    assert!(root.join("connectors").is_dir() || root.join("config").is_dir());
}
