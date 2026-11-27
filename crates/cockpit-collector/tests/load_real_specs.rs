use std::collections::BTreeSet;
use std::path::PathBuf;

use cockpit_collector::SpecLoader;

#[test]
fn loads_all_40_real_connector_specs_with_100_cell_coverage_and_zero_order_surface() {
    let connectors_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../connectors");
    let loader = SpecLoader::new(&connectors_dir);
    let specs = loader
        .load_all()
        .expect("all 40 connector specs in connectors/*.spec.json must load cleanly");

    assert_eq!(specs.len(), 40, "expected exactly 40 connector specs");

    let mut covered_cells = BTreeSet::new();
    for spec in &specs {
        let lower_url = spec.url.to_lowercase();
        assert!(
            !lower_url.contains("/orders")
                && !lower_url.contains("/conditional-orders")
                && !lower_url.contains("/modify")
                && !lower_url.contains("/cancel"),
            "Zero Order Surface violation in spec {}: {}",
            spec.site_id,
            spec.url
        );

        for cell in &spec.default_cells {
            covered_cells.insert(cell.clone());
        }
    }

    assert_eq!(
        covered_cells.len(),
        100,
        "expected all 100 cells C01-01..C10-10 to be covered, got {}",
        covered_cells.len()
    );
}
