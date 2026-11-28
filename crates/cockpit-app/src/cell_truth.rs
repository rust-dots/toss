//! Verified-only provenance for cells `C01-01`..`C10-10`.
//!
//! A healthy-fresh verified sensor grants `VERIFIED_LIVE` inside 900 seconds
//! even when the cell has zero headlines. `c10_shadow_feed` and
//! `c02_google_news_geo_rss` stay unverified fallbacks. Compact Korean labels
//! come from [`cockpit_core::collection_error_label`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use cockpit_collector::spec::ConnectorSpec;
use cockpit_core::db::{ConnectorHealthRow, RawItemSignalRow};
use cockpit_core::{CellCollectionTruth, CellId, CollectionStatus};

/// Unverified fallbacks. Fresh rows from these sites never grant `VERIFIED_LIVE`.
const UNVERIFIED_FALLBACK: &[&str] = &["c10_shadow_feed", "c02_google_news_geo_rss"];

const SHADOW_SITE: &str = "c10_shadow_feed";
const UNOFFICIAL_SITE: &str = "c02_google_news_geo_rss";

const DART_SITES: &[&str] = &["c09_opendart_list", "c08_opendart_financials"];

/// Text feeds whose runtime path is `ingest_parsed` → `match_cells_for_text`.
/// One healthy-fresh sensor covers every `C01`–`C09` cell and no `C10` cell.
const MULTI_SECTOR: &[&str] = &[
    "c09_krx_kind_today",
    "c03_sec_edgar",
    "c02_korea_gov_press",
    "c08_kr_policy_press",
    "c09_einfomax_rss",
    "c09_hankyung_rss",
    "c09_mk_rss",
    "c09_edaily_rss",
    "c02_ustr_rss",
    "c02_whitehouse_rss",
    "c02_bbc_world_rss",
    "c02_aljazeera_rss",
    "c01_investing_kr_rss",
    "c02_gdelt_v2_bulk",
    "c03_trendforce",
    "c01_yahoo_macro",
    "c03_yahoo_semi",
    "c04_yahoo_commodities",
];

const QUOTE_CELLS: &[&str] = &["C10-01", "C10-02", "C10-07", "C10-09"];
const FLOW_CELLS: &[&str] = &["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"];
const TOSS_REST_SITE: &str = "c10_toss_openapi_rest";
const PUBLIC_SOURCE: &str = "public_krx";

/// Fixed freshness window for a verified grant. Not `poll_sec * 3`.
const HEALTHY_FRESH_SECS: i64 = 900;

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
    /// `LIVE_TOSS`, `PUBLIC_KRX`, `PUBLIC_DELAYED`, or `SHADOW`.
    pub market_data_mode: &'a str,
    /// Last public KRX quote map was non-empty and at most 900 seconds old.
    pub public_quote_fresh: bool,
    /// A public quote timestamp exists and is older than 900 seconds.
    pub public_quote_stale: bool,
    /// `c10_toss_openapi_rest` is healthy-fresh.
    pub toss_quote_fresh: bool,
    /// Flow cells whose Toss read succeeded on the last live quote round.
    pub toss_flow_ok: &'a BTreeSet<String>,
    /// `toss_ip_not_allowed` or `toss_auth_failed` after the latest token failure.
    pub toss_auth_block: Option<&'a str>,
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

/// Same 900-second predicate the cell grant uses for one health row.
pub(crate) fn connector_is_healthy_fresh(row: &ConnectorHealthRow, now: DateTime<Utc>) -> bool {
    is_healthy_fresh(row, now)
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

fn is_verified_sensor(site_id: &str) -> bool {
    !UNVERIFIED_FALLBACK.contains(&site_id)
}

fn is_multi_sector(site_id: &str) -> bool {
    MULTI_SECTOR.contains(&site_id)
}

fn is_c10(cell_id: &str) -> bool {
    cell_id.starts_with("C10-")
}

fn evaluate_one(
    cell_id: &str,
    input: &CellTruthInput<'_>,
    health: &HashMap<&str, &ConnectorHealthRow>,
    dart_cell: bool,
) -> CellCollectionTruth {
    let _market_mode = input.market_data_mode;
    if is_c10(cell_id) {
        return evaluate_c10(cell_id, input, health);
    }

    let direct = direct_specs(input, cell_id);
    let mut covering = direct.clone();
    for spec in input.specs {
        if !is_verified_sensor(&spec.site_id) || !is_multi_sector(&spec.site_id) {
            continue;
        }
        if covering.iter().any(|row| row.site_id == spec.site_id) {
            continue;
        }
        covering.push(spec);
    }

    let mut passing: Vec<(&str, String)> = Vec::new();
    let mut saw_circuit_open = false;
    let mut saw_fetch_failed = false;
    let mut saw_stale_success = false;

    for spec in &covering {
        let Some(row) = health.get(spec.site_id.as_str()) else {
            continue;
        };
        if row.key_configured == 0 {
            continue;
        }
        if circuit_blocked(row) {
            saw_circuit_open = true;
            continue;
        }
        if fetch_failed(row) {
            saw_fetch_failed = true;
            continue;
        }
        let Some(success_at) = row.last_success_at.as_deref() else {
            continue;
        };
        if within_fresh(input.now, success_at) {
            passing.push((spec.site_id.as_str(), success_at.to_string()));
        } else if is_older_than_fresh(input.now, success_at) {
            saw_stale_success = true;
        }
    }

    if !passing.is_empty() {
        passing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let mut sources: Vec<String> = passing.iter().map(|(id, _)| (*id).to_string()).collect();
        sources.sort();
        sources.dedup();
        let newest = passing[0].1.clone();
        let truth = CellCollectionTruth::verified(cell_id, sources, newest);
        return apply_dart(truth, dart_cell, input.dart_fail_closed, &passing);
    }

    let code = if key_missing(&direct, health, input.now) {
        "KEY_MISSING"
    } else if saw_circuit_open {
        "CIRCUIT_OPEN"
    } else if saw_fetch_failed {
        "FETCH_FAILED"
    } else if saw_stale_success {
        "STALE"
    } else {
        fallback_only(input, cell_id).unwrap_or("NO_VERIFIED_RECORDS")
    };
    apply_dart(
        CellCollectionTruth::error(cell_id, code),
        dart_cell,
        input.dart_fail_closed,
        &[],
    )
}

fn evaluate_c10(
    cell_id: &str,
    input: &CellTruthInput<'_>,
    health: &HashMap<&str, &ConnectorHealthRow>,
) -> CellCollectionTruth {
    if cell_id == "C10-08" {
        return CellCollectionTruth::error(cell_id, "NO_VERIFIED_RECORDS");
    }
    if QUOTE_CELLS.contains(&cell_id) {
        return evaluate_quote_cell(cell_id, input, health);
    }
    if FLOW_CELLS.contains(&cell_id) {
        return evaluate_flow_cell(cell_id, input, health);
    }
    CellCollectionTruth::error(cell_id, "NO_VERIFIED_RECORDS")
}

fn evaluate_quote_cell(
    cell_id: &str,
    input: &CellTruthInput<'_>,
    health: &HashMap<&str, &ConnectorHealthRow>,
) -> CellCollectionTruth {
    let mut sources = Vec::new();
    let mut stamps = Vec::new();
    if input.public_quote_fresh {
        sources.push(PUBLIC_SOURCE.to_string());
        stamps.push(input.now.to_rfc3339());
    }
    if input.toss_quote_fresh {
        sources.push(TOSS_REST_SITE.to_string());
        if let Some(stamp) = health
            .get(TOSS_REST_SITE)
            .and_then(|row| row.last_success_at.clone())
        {
            stamps.push(stamp);
        } else {
            stamps.push(input.now.to_rfc3339());
        }
    }
    if !sources.is_empty() {
        sources.sort();
        sources.dedup();
        let newest = newest_stamp(input.now, &stamps);
        return CellCollectionTruth::verified(cell_id, sources, newest);
    }
    let toss_stale = health
        .get(TOSS_REST_SITE)
        .and_then(|row| row.last_success_at.as_deref())
        .is_some_and(|stamp| is_older_than_fresh(input.now, stamp));
    let code = if input.public_quote_stale || toss_stale {
        "STALE"
    } else {
        "NO_VERIFIED_RECORDS"
    };
    CellCollectionTruth::error(cell_id, code)
}

fn evaluate_flow_cell(
    cell_id: &str,
    input: &CellTruthInput<'_>,
    health: &HashMap<&str, &ConnectorHealthRow>,
) -> CellCollectionTruth {
    if input.toss_quote_fresh && input.toss_flow_ok.contains(cell_id) {
        let stamp = health
            .get(TOSS_REST_SITE)
            .and_then(|row| row.last_success_at.clone())
            .unwrap_or_else(|| input.now.to_rfc3339());
        return CellCollectionTruth::verified(cell_id, vec![TOSS_REST_SITE.to_string()], stamp);
    }
    if input.toss_quote_fresh {
        return CellCollectionTruth::error(cell_id, "FETCH_FAILED");
    }
    let code = match input.toss_auth_block {
        Some("toss_ip_not_allowed") => "TOSS_IP_NOT_ALLOWED",
        Some("toss_auth_failed") => "AUTH_REQUIRED",
        _ if !toss_keys_present(health) => "KEY_MISSING",
        _ => {
            let stale = health
                .get(TOSS_REST_SITE)
                .and_then(|row| row.last_success_at.as_deref())
                .is_some_and(|stamp| is_older_than_fresh(input.now, stamp));
            if stale {
                "STALE"
            } else {
                "NO_VERIFIED_RECORDS"
            }
        }
    };
    CellCollectionTruth::error(cell_id, code)
}

fn toss_keys_present(health: &HashMap<&str, &ConnectorHealthRow>) -> bool {
    ["c10_toss_openapi_rest", "c10_toss_openapi_ws"]
        .iter()
        .any(|site| health.get(site).is_some_and(|row| row.key_configured == 1))
}

fn direct_specs<'a>(input: &'a CellTruthInput<'_>, cell_id: &str) -> Vec<&'a ConnectorSpec> {
    input
        .specs
        .iter()
        .filter(|spec| {
            is_verified_sensor(&spec.site_id)
                && spec.default_cells.iter().any(|cell| cell == cell_id)
        })
        .collect()
}

fn key_missing(
    direct: &[&ConnectorSpec],
    health: &HashMap<&str, &ConnectorHealthRow>,
    now: DateTime<Utc>,
) -> bool {
    if direct.is_empty() {
        return false;
    }
    let all_unconfigured = direct.iter().all(|spec| unconfigured(spec, health));
    let free_pending = direct.iter().any(|spec| merely_pending(spec, health, now));
    all_unconfigured && !free_pending
}

fn unconfigured(spec: &ConnectorSpec, health: &HashMap<&str, &ConnectorHealthRow>) -> bool {
    health
        .get(spec.site_id.as_str())
        .map(|row| row.key_configured == 0)
        .unwrap_or(true)
}

fn merely_pending(
    spec: &ConnectorSpec,
    health: &HashMap<&str, &ConnectorHealthRow>,
    now: DateTime<Utc>,
) -> bool {
    if !free_sensor(spec) {
        return false;
    }
    match health.get(spec.site_id.as_str()) {
        None => true,
        Some(row) => {
            row.key_configured == 1
                && !circuit_blocked(row)
                && !fetch_failed(row)
                && !is_healthy_fresh(row, now)
                && !row
                    .last_success_at
                    .as_deref()
                    .is_some_and(|stamp| is_older_than_fresh(now, stamp))
        }
    }
}

fn free_sensor(spec: &ConnectorSpec) -> bool {
    spec.auth_env
        .iter()
        .all(|name| name == "BROWSER_UA" || name == "SEC_USER_AGENT")
}

fn apply_dart(
    truth: CellCollectionTruth,
    dart_cell: bool,
    dart_fail_closed: bool,
    healthy: &[(&str, String)],
) -> CellCollectionTruth {
    if !dart_cell || !dart_fail_closed {
        return truth;
    }
    if truth.collection_status == CollectionStatus::VerifiedLive {
        let covered_outside_dart = healthy
            .iter()
            .any(|(site_id, _)| !DART_SITES.contains(site_id));
        if covered_outside_dart {
            return truth;
        }
        return CellCollectionTruth::error(&truth.cell_id, "STALE");
    }
    let keep = matches!(
        truth.error_reason_code.as_deref(),
        Some("KEY_MISSING" | "CIRCUIT_OPEN" | "FETCH_FAILED")
    );
    if keep {
        truth
    } else {
        CellCollectionTruth::error(&truth.cell_id, "STALE")
    }
}

fn circuit_blocked(row: &ConnectorHealthRow) -> bool {
    let circuit = row.circuit_state.to_ascii_uppercase();
    circuit == "OPEN" || circuit == "HALF_OPEN"
}

fn is_healthy_fresh(row: &ConnectorHealthRow, now: DateTime<Utc>) -> bool {
    if row.key_configured != 1 || circuit_blocked(row) || fetch_failed(row) {
        return false;
    }
    row.last_success_at
        .as_deref()
        .is_some_and(|stamp| within_fresh(now, stamp))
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

fn within_fresh(now: DateTime<Utc>, stamp: &str) -> bool {
    matches!(success_age(now, stamp), Some(age) if (0..=HEALTHY_FRESH_SECS).contains(&age))
}

fn is_older_than_fresh(now: DateTime<Utc>, stamp: &str) -> bool {
    matches!(success_age(now, stamp), Some(age) if age > HEALTHY_FRESH_SECS)
}

fn success_age(now: DateTime<Utc>, stamp: &str) -> Option<i64> {
    let parsed = DateTime::parse_from_rfc3339(stamp).ok()?;
    Some(
        now.signed_duration_since(parsed.with_timezone(&Utc))
            .num_seconds(),
    )
}

fn newest_stamp(now: DateTime<Utc>, stamps: &[String]) -> String {
    let mut best: Option<(DateTime<Utc>, &str)> = None;
    for stamp in stamps {
        let Some(age_anchor) = DateTime::parse_from_rfc3339(stamp).ok() else {
            continue;
        };
        let at = age_anchor.with_timezone(&Utc);
        let replace = best
            .as_ref()
            .map(|(current, _)| at > *current)
            .unwrap_or(true);
        if replace {
            best = Some((at, stamp));
        }
    }
    best.map(|(_, stamp)| stamp.to_string())
        .unwrap_or_else(|| now.to_rfc3339())
}

/// `Some` when every fresh signal for the cell is an unverified fallback.
fn fallback_only(input: &CellTruthInput<'_>, cell_id: &str) -> Option<&'static str> {
    let needle = format!("\"{cell_id}\"");
    let mut saw_shadow = false;
    let mut saw_unofficial = false;
    let mut saw_other = false;
    for row in input.signals {
        if row.quality_grade == "REJECT" || !row.cell_ids_json.contains(&needle) {
            continue;
        }
        if !within_fresh(input.now, &row.ingested_at) {
            continue;
        }
        if row.site_id == SHADOW_SITE {
            saw_shadow = true;
        } else if row.site_id == UNOFFICIAL_SITE {
            saw_unofficial = true;
        } else {
            saw_other = true;
        }
    }
    if saw_other || (!saw_shadow && !saw_unofficial) {
        return None;
    }
    if saw_shadow {
        Some("SYNTHETIC_ONLY")
    } else {
        Some("UNOFFICIAL_ONLY")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use chrono::{Duration, Utc};
    use cockpit_collector::spec::{ConnectorSpec, Extractors, Feasibility, Protocol, RouteTier};
    use cockpit_core::db::{ConnectorHealthRow, RawItemSignalRow};
    use cockpit_core::CollectionStatus;

    use super::{evaluate_cell_truth, CellTruthInput};

    struct Fixture {
        specs: Vec<ConnectorSpec>,
        health: Vec<ConnectorHealthRow>,
        signals: Vec<RawItemSignalRow>,
        public_quote_fresh: bool,
        public_quote_stale: bool,
        toss_quote_fresh: bool,
        toss_flow_ok: BTreeSet<String>,
        toss_auth_block: Option<String>,
        dart_fail_closed: bool,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                specs: Vec::new(),
                health: Vec::new(),
                signals: Vec::new(),
                public_quote_fresh: false,
                public_quote_stale: false,
                toss_quote_fresh: false,
                toss_flow_ok: BTreeSet::new(),
                toss_auth_block: None,
                dart_fail_closed: false,
            }
        }

        fn eval(&self) -> std::collections::BTreeMap<String, cockpit_core::CellCollectionTruth> {
            let now = Utc::now();
            evaluate_cell_truth(&CellTruthInput {
                now,
                dart_fail_closed: self.dart_fail_closed,
                specs: &self.specs,
                health: &self.health,
                signals: &self.signals,
                market_data_mode: "SHADOW",
                public_quote_fresh: self.public_quote_fresh,
                public_quote_stale: self.public_quote_stale,
                toss_quote_fresh: self.toss_quote_fresh,
                toss_flow_ok: &self.toss_flow_ok,
                toss_auth_block: self.toss_auth_block.as_deref(),
            })
        }
    }

    fn spec(site_id: &str, cells: &[&str]) -> ConnectorSpec {
        ConnectorSpec {
            site_id: site_id.to_string(),
            category: "C09".to_string(),
            domain: "example.test".to_string(),
            protocol: Protocol::Rss,
            route_tier: RouteTier::T1OfficialFeed,
            feasibility: Feasibility::ReadyNoKey,
            method: "GET".to_string(),
            url: "https://example.test/feed".to_string(),
            poll_sec: 60.0,
            trust_weight: 0.5,
            auth_env: Vec::new(),
            extractors: Extractors::default(),
            default_cells: cells.iter().map(|cell| (*cell).to_string()).collect(),
            token_bucket_per_min: 30.0,
            headers: HashMap::new(),
            limitations: Vec::new(),
            probe_override_url: None,
        }
    }

    fn health(site_id: &str, key: i64, age_secs: Option<i64>) -> ConnectorHealthRow {
        let now = Utc::now();
        ConnectorHealthRow {
            site_id: site_id.to_string(),
            key_configured: key,
            circuit_state: "CLOSED".to_string(),
            consecutive_failures: 0,
            last_success_at: age_secs.map(|age| (now - Duration::seconds(age)).to_rfc3339()),
            ..ConnectorHealthRow::default()
        }
    }

    fn signal(site_id: &str, cell_id: &str) -> RawItemSignalRow {
        let now = Utc::now().to_rfc3339();
        RawItemSignalRow {
            item_hash: format!("{site_id}-{cell_id}"),
            site_id: site_id.to_string(),
            category: "C02".to_string(),
            route_tier: "T3_FALLBACK".to_string(),
            title: "headline".to_string(),
            url: "https://example.test".to_string(),
            published_at: now.clone(),
            cell_ids_json: format!("[\"{cell_id}\"]"),
            ticker_hints_json: "[]".to_string(),
            polarity: 0.0,
            trust_weight: 0.2,
            quality_score: 40,
            quality_grade: "C".to_string(),
            cluster_u: 1,
            ingested_at: now,
        }
    }

    fn c01_c09(
        map: &std::collections::BTreeMap<String, cockpit_core::CellCollectionTruth>,
    ) -> impl Iterator<Item = &cockpit_core::CellCollectionTruth> {
        map.iter()
            .filter(|(cell_id, _)| !cell_id.starts_with("C10-"))
            .map(|(_, truth)| truth)
    }

    #[test]
    fn quiet_multi_sector_sensor_verifies_c01_through_c09_without_headlines() {
        let mut fixture = Fixture::new();
        fixture.specs.push(spec("c09_hankyung_rss", &["C09-01"]));
        fixture.specs.push(spec("c04_eia_api", &["C04-01"]));
        fixture.specs.push(spec("c05_customs_10d", &["C05-01"]));
        fixture.health.push(health("c09_hankyung_rss", 1, Some(10)));
        fixture.health.push(health("c04_eia_api", 0, None));
        fixture.health.push(health("c05_customs_10d", 0, None));
        let map = fixture.eval();
        for truth in c01_c09(&map) {
            assert_eq!(truth.collection_status, CollectionStatus::VerifiedLive);
            assert!(truth.error_reason_code.is_none(), "{}", truth.cell_id);
            assert!(truth
                .verified_sources
                .iter()
                .any(|id| id == "c09_hankyung_rss"));
        }
    }

    #[test]
    fn multi_sector_success_older_than_900_seconds_is_stale() {
        let mut fixture = Fixture::new();
        fixture.specs.push(spec("c02_ustr_rss", &["C02-01"]));
        fixture.health.push(health("c02_ustr_rss", 1, Some(901)));
        let map = fixture.eval();
        for truth in c01_c09(&map) {
            assert_eq!(truth.collection_status, CollectionStatus::Error);
            assert_eq!(truth.error_reason_code.as_deref(), Some("STALE"));
        }
    }

    #[test]
    fn no_health_success_keeps_c01_through_c09_in_error() {
        let mut fixture = Fixture::new();
        fixture.specs.push(spec("c09_hankyung_rss", &["C09-01"]));
        fixture.health.push(health("c09_hankyung_rss", 1, None));
        let map = fixture.eval();
        for truth in c01_c09(&map) {
            assert_eq!(truth.collection_status, CollectionStatus::Error);
        }
    }

    #[test]
    fn yahoo_macro_healthy_fresh_covers_c01_through_c09() {
        let mut fixture = Fixture::new();
        fixture.specs.push(spec("c01_yahoo_macro", &["C01-01"]));
        fixture.health.push(health("c01_yahoo_macro", 1, Some(5)));
        let map = fixture.eval();
        for truth in c01_c09(&map) {
            assert_eq!(
                truth.collection_status,
                CollectionStatus::VerifiedLive,
                "{}",
                truth.cell_id
            );
        }
    }

    #[test]
    fn fallback_signals_alone_stay_error() {
        let mut fixture = Fixture::new();
        fixture
            .specs
            .push(spec("c02_google_news_geo_rss", &["C02-01"]));
        fixture.specs.push(spec("c10_shadow_feed", &["C10-01"]));
        for index in 1..=9 {
            let cell = format!("C0{index}-01");
            fixture
                .signals
                .push(signal("c02_google_news_geo_rss", &cell));
            fixture.signals.push(signal("c10_shadow_feed", &cell));
        }
        let map = fixture.eval();
        for truth in c01_c09(&map) {
            assert_eq!(truth.collection_status, CollectionStatus::Error);
        }
        assert_eq!(
            map["C02-01"].error_reason_code.as_deref(),
            Some("SYNTHETIC_ONLY")
        );
        assert_eq!(
            map["C01-02"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
        let google_only = {
            let mut only = Fixture::new();
            only.signals
                .push(signal("c02_google_news_geo_rss", "C02-01"));
            only.eval()
        };
        assert_eq!(
            google_only["C02-01"].error_reason_code.as_deref(),
            Some("UNOFFICIAL_ONLY")
        );
    }

    #[test]
    fn public_krx_verifies_quote_cells_and_leaves_flow_cells_key_missing() {
        let mut fixture = Fixture::new();
        fixture.public_quote_fresh = true;
        let map = fixture.eval();
        for cell in ["C10-01", "C10-02", "C10-07", "C10-09"] {
            let truth = &map[cell];
            assert_eq!(truth.collection_status, CollectionStatus::VerifiedLive);
            assert_eq!(truth.verified_sources, vec!["public_krx".to_string()]);
            assert!(truth
                .verified_sources
                .iter()
                .all(|site| site != "c10_shadow_feed"));
        }
        for cell in ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"] {
            assert_eq!(map[cell].error_reason_code.as_deref(), Some("KEY_MISSING"));
        }
        assert_eq!(
            map["C10-08"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
    }

    #[test]
    fn toss_flow_ok_verifies_flow_cells_even_when_quiet() {
        let mut fixture = Fixture::new();
        fixture.toss_quote_fresh = true;
        fixture
            .health
            .push(health("c10_toss_openapi_rest", 1, Some(10)));
        for cell in ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"] {
            fixture.toss_flow_ok.insert(cell.to_string());
        }
        let map = fixture.eval();
        for cell in ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"] {
            assert_eq!(map[cell].collection_status, CollectionStatus::VerifiedLive);
            assert!(map[cell].error_reason_code.is_none());
        }
    }

    #[test]
    fn missing_orderbook_read_is_fetch_failed_while_quote_cell_stays_live() {
        let mut fixture = Fixture::new();
        fixture.toss_quote_fresh = true;
        fixture
            .health
            .push(health("c10_toss_openapi_rest", 1, Some(10)));
        fixture.toss_flow_ok.insert("C10-03".to_string());
        let map = fixture.eval();
        assert_eq!(
            map["C10-06"].error_reason_code.as_deref(),
            Some("FETCH_FAILED")
        );
        assert_eq!(
            map["C10-01"].collection_status,
            CollectionStatus::VerifiedLive
        );
    }

    #[test]
    fn ip_block_keeps_public_quote_cells_live_and_marks_flow_cells() {
        let mut fixture = Fixture::new();
        fixture.public_quote_fresh = true;
        fixture.toss_auth_block = Some("toss_ip_not_allowed".to_string());
        fixture
            .health
            .push(health("c10_toss_openapi_rest", 1, None));
        let map = fixture.eval();
        for cell in ["C10-01", "C10-02", "C10-07", "C10-09"] {
            assert_eq!(
                map[cell].collection_status,
                CollectionStatus::VerifiedLive,
                "{cell}"
            );
        }
        for cell in ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"] {
            assert_eq!(
                map[cell].error_reason_code.as_deref(),
                Some("TOSS_IP_NOT_ALLOWED"),
                "{cell}"
            );
        }
        assert_eq!(
            map["C10-08"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
    }

    #[test]
    fn auth_failure_marks_flow_cells_auth_required() {
        let mut fixture = Fixture::new();
        fixture.toss_auth_block = Some("toss_auth_failed".to_string());
        fixture
            .health
            .push(health("c10_toss_openapi_rest", 1, None));
        let map = fixture.eval();
        assert_eq!(
            map["C10-03"].error_reason_code.as_deref(),
            Some("AUTH_REQUIRED")
        );
        assert_eq!(
            map["C10-01"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
    }

    #[test]
    fn dart_fail_closed_keeps_a_non_dart_cover() {
        let mut fixture = Fixture::new();
        fixture.dart_fail_closed = true;
        fixture.specs.push(spec("c09_hankyung_rss", &["C09-01"]));
        fixture
            .specs
            .push(spec("c09_opendart_list", &["C09-01", "C09-02"]));
        fixture.health.push(health("c09_hankyung_rss", 1, Some(10)));
        fixture
            .health
            .push(health("c09_opendart_list", 1, Some(10)));
        let live = fixture.eval();
        assert_eq!(
            live["C09-01"].collection_status,
            CollectionStatus::VerifiedLive
        );

        let mut only_dart = Fixture::new();
        only_dart.dart_fail_closed = true;
        only_dart.specs.push(spec("c09_opendart_list", &["C09-01"]));
        only_dart
            .health
            .push(health("c09_opendart_list", 1, Some(10)));
        let stale = only_dart.eval();
        assert_eq!(stale["C09-01"].error_reason_code.as_deref(), Some("STALE"));
    }
}
