//! Verified-only provenance for cells `C01-01`..`C10-10`.
//!
//! Section 4.1 connectors can grant `VERIFIED_LIVE`. Section 4.2 feeds and
//! `c10_shadow_feed` never do. Compact Korean labels come from
//! [`cockpit_core::collection_error_label`].

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use cockpit_collector::spec::ConnectorSpec;
use cockpit_core::db::{ConnectorHealthRow, RawItemSignalRow};
use cockpit_core::{CellCollectionTruth, CellId, CollectionStatus};

/// Section 4.2 feeds. Fresh rows from these sites alone stay `ERROR`.
const SECTION_42: &[&str] = &[
    "c01_investing_kr_rss",
    "c01_yahoo_macro",
    "c03_yahoo_semi",
    "c04_yahoo_commodities",
    "c02_google_news_geo_rss",
    "c02_gdelt_v2_bulk",
    "c03_trendforce",
];

const SHADOW_SITE: &str = "c10_shadow_feed";

const DART_SITES: &[&str] = &["c09_opendart_list", "c08_opendart_financials"];

/// Inputs for one evaluation of all 100 cells.
pub struct CellTruthInput<'a> {
    /// Evaluation clock.
    pub now: DateTime<Utc>,
    /// Existing 60-second DART gate is fail-closed.
    pub dart_fail_closed: bool,
    /// Loaded connector specs.
    pub specs: &'a [ConnectorSpec],
    /// Current `connector_health` rows.
    pub health: &'a [ConnectorHealthRow],
    /// Recent `raw_item_signals` (newest first is fine).
    pub signals: &'a [RawItemSignalRow],
}

/// Evaluates every cell. Missing inputs produce `ERROR`, never a quiet success.
pub fn evaluate_cell_truth(input: &CellTruthInput<'_>) -> BTreeMap<String, CellCollectionTruth> {
    let health: HashMap<&str, &ConnectorHealthRow> = input
        .health
        .iter()
        .map(|row| (row.site_id.as_str(), row))
        .collect();
    let dart_cells = dart_cell_ids(input.specs);
    let mut out = BTreeMap::new();
    for id in CellId::all() {
        let cell_id = id.to_string();
        let truth = evaluate_one(&cell_id, input, &health, dart_cells.contains(&cell_id));
        out.insert(cell_id, truth);
    }
    out
}

fn dart_cell_ids(specs: &[ConnectorSpec]) -> HashSet<String> {
    let mut cells = HashSet::new();
    for spec in specs {
        if DART_SITES.contains(&spec.site_id.as_str()) {
            cells.extend(spec.default_cells.iter().cloned());
        }
    }
    cells
}

fn is_shadow(site_id: &str) -> bool {
    site_id == SHADOW_SITE
}

fn is_section_42(site_id: &str) -> bool {
    SECTION_42.contains(&site_id)
}

fn is_official(site_id: &str) -> bool {
    !is_shadow(site_id) && !is_section_42(site_id)
}

fn evaluate_one(
    cell_id: &str,
    input: &CellTruthInput<'_>,
    health: &HashMap<&str, &ConnectorHealthRow>,
    dart_cell: bool,
) -> CellCollectionTruth {
    let allowlist: Vec<&ConnectorSpec> = input
        .specs
        .iter()
        .filter(|spec| {
            is_official(&spec.site_id) && spec.default_cells.iter().any(|c| c == cell_id)
        })
        .collect();

    let mut passing: Vec<(&str, String)> = Vec::new();
    let mut saw_circuit_open = false;
    let mut saw_fetch_failed = false;
    let mut saw_stale_success = false;
    let mut saw_healthy_empty = false;

    let mut considered: Vec<&ConnectorSpec> = allowlist.clone();
    for spec in input.specs {
        if !is_official(&spec.site_id) {
            continue;
        }
        if considered.iter().any(|row| row.site_id == spec.site_id) {
            continue;
        }
        if signal_hits(input.signals, cell_id, &spec.site_id) {
            considered.push(spec);
        }
    }

    for spec in &considered {
        let Some(row) = health.get(spec.site_id.as_str()) else {
            continue;
        };
        if row.key_configured == 0 {
            continue;
        }
        let circuit = row.circuit_state.to_ascii_uppercase();
        if circuit == "OPEN" || circuit == "HALF_OPEN" {
            saw_circuit_open = true;
            continue;
        }
        if fetch_failed(row) {
            saw_fetch_failed = true;
            continue;
        }
        let stale_after = stale_after_secs(spec.poll_sec);
        let Some(success_at) = row.last_success_at.as_deref() else {
            saw_healthy_empty = true;
            continue;
        };
        if !within_window(input.now, success_at, stale_after) {
            saw_stale_success = true;
            continue;
        }
        if !fresh_record(input, cell_id, &spec.site_id, stale_after) {
            saw_healthy_empty = true;
            continue;
        }
        passing.push((spec.site_id.as_str(), success_at.to_string()));
    }

    if !passing.is_empty() {
        passing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let mut sources: Vec<String> = passing.iter().map(|(id, _)| (*id).to_string()).collect();
        sources.sort();
        sources.dedup();
        let newest = passing[0].1.clone();
        let truth = CellCollectionTruth::verified(cell_id, sources, newest);
        return apply_dart(truth, dart_cell, input.dart_fail_closed);
    }

    let code = if !allowlist.is_empty()
        && allowlist.iter().all(|spec| {
            health
                .get(spec.site_id.as_str())
                .map(|row| row.key_configured == 0)
                .unwrap_or(true)
        }) {
        "KEY_MISSING"
    } else if saw_circuit_open {
        "CIRCUIT_OPEN"
    } else if saw_fetch_failed {
        "FETCH_FAILED"
    } else if only_fresh_kind(input, cell_id, true) {
        "SYNTHETIC_ONLY"
    } else if only_fresh_kind(input, cell_id, false) {
        "UNOFFICIAL_ONLY"
    } else if saw_healthy_empty && !saw_stale_success {
        "NO_VERIFIED_RECORDS"
    } else if saw_stale_success {
        "STALE"
    } else {
        "NO_VERIFIED_RECORDS"
    };
    apply_dart(
        CellCollectionTruth::error(cell_id, code),
        dart_cell,
        input.dart_fail_closed,
    )
}

fn apply_dart(
    truth: CellCollectionTruth,
    dart_cell: bool,
    dart_fail_closed: bool,
) -> CellCollectionTruth {
    if !dart_cell || !dart_fail_closed {
        return truth;
    }
    let keep = matches!(
        truth.error_reason_code.as_deref(),
        Some("KEY_MISSING" | "CIRCUIT_OPEN" | "FETCH_FAILED")
    );
    if truth.collection_status == CollectionStatus::VerifiedLive || !keep {
        CellCollectionTruth::error(&truth.cell_id, "STALE")
    } else {
        truth
    }
}

fn fetch_failed(row: &ConnectorHealthRow) -> bool {
    if row.consecutive_failures > 0 {
        return true;
    }
    match (
        row.last_failure_at.as_deref(),
        row.last_success_at.as_deref(),
    ) {
        (Some(failure), Some(success)) => failure > success,
        (Some(_), None) => true,
        _ => false,
    }
}

fn stale_after_secs(poll_sec: f64) -> i64 {
    let scaled = if poll_sec.is_finite() && poll_sec > 0.0 {
        poll_sec * 3.0
    } else {
        0.0
    };
    scaled.max(900.0).ceil() as i64
}

fn within_window(now: DateTime<Utc>, stamp: &str, window_secs: i64) -> bool {
    let Ok(parsed) = DateTime::parse_from_rfc3339(stamp) else {
        return false;
    };
    let age = now
        .signed_duration_since(parsed.with_timezone(&Utc))
        .num_seconds();
    age >= 0 && age <= window_secs
}

fn signal_hits(signals: &[RawItemSignalRow], cell_id: &str, site_id: &str) -> bool {
    let needle = format!("\"{cell_id}\"");
    signals.iter().any(|row| {
        row.site_id == site_id
            && row.quality_grade != "REJECT"
            && row.cell_ids_json.contains(&needle)
    })
}

fn fresh_record(
    input: &CellTruthInput<'_>,
    cell_id: &str,
    site_id: &str,
    window_secs: i64,
) -> bool {
    let needle = format!("\"{cell_id}\"");
    input.signals.iter().any(|row| {
        row.site_id == site_id
            && row.quality_grade != "REJECT"
            && row.cell_ids_json.contains(&needle)
            && within_window(input.now, &row.ingested_at, window_secs)
    })
}

/// `shadow == true` means the only fresh rows are the shadow feed.
fn only_fresh_kind(input: &CellTruthInput<'_>, cell_id: &str, shadow: bool) -> bool {
    let needle = format!("\"{cell_id}\"");
    let mut saw = false;
    for row in input.signals {
        if row.quality_grade == "REJECT" || !row.cell_ids_json.contains(&needle) {
            continue;
        }
        let window = input
            .specs
            .iter()
            .find(|spec| spec.site_id == row.site_id)
            .map(|spec| stale_after_secs(spec.poll_sec))
            .unwrap_or(900);
        if !within_window(input.now, &row.ingested_at, window) {
            continue;
        }
        saw = true;
        let matches = if shadow {
            is_shadow(&row.site_id)
        } else {
            is_section_42(&row.site_id)
        };
        if !matches {
            return false;
        }
    }
    saw
}
