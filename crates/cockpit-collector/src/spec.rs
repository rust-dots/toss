//! `connectors/*.spec.json` parser, validator and loader.
//!
//! Specs follow `connectors/route_schema.json`: every connector route
//! declares `site_id`, `category`, `domain`, `protocol`, `url`, `poll_sec`,
//! `trust_weight`, `auth_env`, `extractors`, `default_cells` and
//! `token_bucket_per_min`. The loader is **path-based**: it scans a
//! directory for `*.spec.json` files, so connectors authored by other
//! workers are picked up at runtime without code changes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Cell id pattern: `C01-01`..`C10-10`.
pub const CELL_PATTERN: &str = "^C(0[1-9]|10)-(0[1-9]|10)$";

/// Category pattern: `C01`..`C10`.
pub const CATEGORY_PATTERN: &str = "^C(0[1-9]|10)$";

/// Errors from spec parsing/validation/loading.
#[derive(Debug, thiserror::Error)]
pub enum SpecError {
    /// File could not be read.
    #[error("failed to read spec file {path}: {source}")]
    Io {
        /// File path.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// JSON did not match the expected shape.
    #[error("failed to parse spec {path}: {source}")]
    Parse {
        /// File path.
        path: PathBuf,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The spec violates the route schema contract.
    #[error("invalid spec {path}: {reason}")]
    Invalid {
        /// File path.
        path: PathBuf,
        /// What is wrong.
        reason: String,
    },
    /// No valid specs were found in the directory.
    #[error("no valid connector specs found in {0}")]
    Empty(PathBuf),
}

/// Transport protocol of a connector route (`route_schema.json` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// REST JSON.
    RestJson,
    /// REST XML.
    RestXml,
    /// RSS feed.
    Rss,
    /// Atom feed.
    Atom,
    /// CSV text.
    Csv,
    /// WebSocket JSON.
    WsJson,
    /// XHR HTML scraping (REA-derived).
    HtmlXhr,
    /// HTML table scraping.
    HtmlTable,
    /// Local shadow feed (no network).
    ShadowLocal,
}

/// Feasibility of a route (`route_schema.json` enum, SCREAMING_SNAKE_CASE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Feasibility {
    /// Works with no API key.
    ReadyNoKey,
    /// Needs a free API key.
    ReadyWithFreeKey,
    /// Needs a Toss key.
    ReadyWithTossKey,
    /// Conditional.
    Conditional,
}

/// Route tier (`route_schema.json` enum, SCREAMING_SNAKE_CASE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RouteTier {
    /// Official WebSocket.
    T0OfficialWs,
    /// Official REST.
    T0OfficialRest,
    /// Official feed (RSS/Atom/CSV).
    T1OfficialFeed,
    /// REA-derived public XHR.
    T2ReaPublicXhr,
    /// Fallback.
    T3Fallback,
}

/// Extractor directives telling the fetcher how to pull items out of a
/// response. Field names follow the design's `extractors` object.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Extractors {
    /// JSON pointer-ish path to the items array, e.g. `results`.
    #[serde(default)]
    pub items_path: Option<String>,
    /// Field name holding the item title/headline.
    #[serde(default)]
    pub title_field: Option<String>,
    /// Field name holding the item URL.
    #[serde(default)]
    pub url_field: Option<String>,
    /// Field name holding the publish timestamp.
    #[serde(default)]
    pub published_field: Option<String>,
    /// CSV: zero-based index of the date column.
    #[serde(default)]
    pub csv_date_column: Option<usize>,
    /// CSV: zero-based index of the value column.
    #[serde(default)]
    pub csv_value_column: Option<usize>,
    /// RSS: item element selector (kept minimal, e.g. `item`).
    #[serde(default)]
    pub rss_item_tag: Option<String>,
}

/// A connector route specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectorSpec {
    /// Connector id, e.g. `fred`.
    pub site_id: String,
    /// Category window `C01`..`C10`.
    pub category: String,
    /// Primary domain.
    pub domain: String,
    /// Transport protocol.
    pub protocol: Protocol,
    /// Route tier.
    pub route_tier: RouteTier,
    /// Feasibility.
    pub feasibility: Feasibility,
    /// HTTP method (GET/POST/WS/LOCAL).
    pub method: String,
    /// Route URL.
    pub url: String,
    /// Poll interval seconds.
    pub poll_sec: f64,
    /// Trust weight in [0, 1].
    pub trust_weight: f64,
    /// Required env-var names (e.g. `FRED_API_KEY`).
    pub auth_env: Vec<String>,
    /// Extractor directives.
    #[serde(default)]
    pub extractors: Extractors,
    /// Default heatmap cells, `C01-01`..`C10-10`.
    pub default_cells: Vec<String>,
    /// Token-bucket refill rate per minute.
    pub token_bucket_per_min: f64,
    /// Optional headers.
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
    /// Optional POST body template (`c09_krx_kind_today` form payload).
    /// `null` for GET routes. The Toss REST spec's map-shaped token-request
    /// note is intentionally not representable here; its token flow is a
    /// Phase 2 concern and the field deserializes as absent for it.
    #[serde(default, deserialize_with = "deserialize_body_template")]
    pub body_template: Option<String>,
    /// Optional limitations notes.
    #[serde(default)]
    pub limitations: Vec<String>,
    /// Optional probe override URL.
    #[serde(default)]
    pub probe_override_url: Option<String>,
}

impl ConnectorSpec {
    /// Validates cell ids, category and numeric ranges.
    pub fn validate(&self) -> Result<(), String> {
        let cat_re = is_valid_category(&self.category);
        if !cat_re {
            return Err(format!(
                "invalid category `{}` (expected C01..C10)",
                self.category
            ));
        }
        for cell in &self.default_cells {
            if !is_valid_cell_id(cell) {
                return Err(format!("invalid default cell id `{cell}`"));
            }
        }
        if !(0.0..=1.0).contains(&self.trust_weight) {
            return Err(format!("trust_weight {} outside [0,1]", self.trust_weight));
        }
        if self.poll_sec < 0.0 {
            return Err(format!("negative poll_sec {}", self.poll_sec));
        }
        if self.token_bucket_per_min < 0.0 {
            return Err(format!(
                "negative token_bucket_per_min {}",
                self.token_bucket_per_min
            ));
        }
        if self.site_id.is_empty() {
            return Err("empty site_id".into());
        }
        if self.domain.is_empty() {
            return Err("empty domain".into());
        }
        if self.url.is_empty() && self.protocol != Protocol::ShadowLocal {
            return Err("empty url".into());
        }
        Ok(())
    }
}

fn is_valid_category(s: &str) -> bool {
    // `C01`..`C10` per route_schema.json pattern `^C(0[1-9]|10)$`.
    matches!(s.as_bytes(), [b'C', b'0', b'1'..=b'9'] | [b'C', b'1', b'0'])
}

/// Accepts `null`, a string, or a non-string `body_template` (e.g. the Toss
/// REST spec's documentation map) as "no body template".
fn deserialize_body_template<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    Ok(match value {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s),
        Some(_) => None,
    })
}

fn is_valid_cell_id(s: &str) -> bool {
    // `C01-01`..`C10-10` per route_schema.json pattern `^C(0[1-9]|10)-(0[1-9]|10)$`.
    let Some((row, col)) = s.split_once('-') else {
        return false;
    };
    is_valid_category(row) && matches!(col.as_bytes(), [b'0', b'1'..=b'9'] | [b'1', b'0'])
}

/// Loads connector specs from a directory (path-based loader).
#[derive(Debug, Clone)]
pub struct SpecLoader {
    dir: PathBuf,
}

impl SpecLoader {
    /// Targets `dir` (typically `<repo>/connectors`).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Spec directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Lists `*.spec.json` files in the directory (sorted by name).
    pub fn spec_files(&self) -> Result<Vec<PathBuf>, SpecError> {
        let mut out = Vec::new();
        let entries = std::fs::read_dir(&self.dir).map_err(|e| SpecError::Io {
            path: self.dir.clone(),
            source: e,
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| SpecError::Io {
                path: self.dir.clone(),
                source: e,
            })?;
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.ends_with(".spec.json") {
                        out.push(path);
                    }
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// Parses one spec file.
    pub fn load_file(path: &Path) -> Result<ConnectorSpec, SpecError> {
        let text = std::fs::read_to_string(path).map_err(|e| SpecError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        let spec: ConnectorSpec = serde_json::from_str(&text).map_err(|e| SpecError::Parse {
            path: path.to_path_buf(),
            source: e,
        })?;
        spec.validate().map_err(|reason| SpecError::Invalid {
            path: path.to_path_buf(),
            reason,
        })?;
        Ok(spec)
    }

    /// Loads and validates every `*.spec.json` in the directory.
    pub fn load_all(&self) -> Result<Vec<ConnectorSpec>, SpecError> {
        let files = self.spec_files()?;
        let mut specs = Vec::new();
        for f in files {
            specs.push(Self::load_file(&f)?);
        }
        if specs.is_empty() {
            return Err(SpecError::Empty(self.dir.clone()));
        }
        Ok(specs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "collector_spec_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let p = dir.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(contents.as_bytes()).unwrap();
        p
    }

    const GOOD_SPEC: &str = r#"{
        "site_id": "fred",
        "category": "C01",
        "domain": "fred.stlouisfed.org",
        "protocol": "csv",
        "route_tier": "T0_OFFICIAL_REST",
        "feasibility": "READY_NO_KEY",
        "method": "GET",
        "url": "https://fred.stlouisfed.org/graph/fredgraph.csv",
        "poll_sec": 60,
        "trust_weight": 1.0,
        "auth_env": [],
        "extractors": {"items_path": null, "title_field": "title", "url_field": "url"},
        "default_cells": ["C01-04"],
        "token_bucket_per_min": 30,
        "body_template": null
    }"#;

    #[test]
    fn parses_and_validates_good_spec() {
        let dir = tmpdir("good");
        let p = write_file(&dir, "fred.spec.json", GOOD_SPEC);
        let spec = SpecLoader::load_file(&p).unwrap();
        assert_eq!(spec.site_id, "fred");
        assert_eq!(spec.protocol, Protocol::Csv);
        assert_eq!(spec.default_cells, vec!["C01-04"]);
        assert_eq!(spec.token_bucket_per_min, 30.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loader_is_path_based_and_picks_up_all_spec_files() {
        let dir = tmpdir("multi");
        write_file(&dir, "b_second.spec.json", GOOD_SPEC);
        write_file(&dir, "a_first.spec.json", GOOD_SPEC);
        write_file(&dir, "readme.md", "not a spec");
        write_file(&dir, "route_schema.json", "{}");
        let loader = SpecLoader::new(&dir);
        let files = loader.spec_files().unwrap();
        assert_eq!(files.len(), 2);
        assert!(files[0].file_name().unwrap() == "a_first.spec.json");
        let specs = loader.load_all().unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].site_id, "fred");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_missing_required_fields() {
        let dir = tmpdir("missing");
        let p = write_file(&dir, "bad.spec.json", r#"{"site_id": "x"}"#);
        match SpecLoader::load_file(&p) {
            Err(SpecError::Parse { path, .. }) => assert_eq!(path, p),
            other => panic!("expected parse error, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_invalid_category_and_cells() {
        let dir = tmpdir("invalid");
        let bad_cat = GOOD_SPEC.replace("\"category\": \"C01\"", "\"category\": \"C11\"");
        let p = write_file(&dir, "bad_cat.spec.json", &bad_cat);
        match SpecLoader::load_file(&p) {
            Err(SpecError::Invalid { reason, .. }) => assert!(reason.contains("category")),
            other => panic!("expected invalid error, got {other:?}"),
        }
        let bad_cell = GOOD_SPEC.replace("\"C01-04\"", "\"C01-00\"");
        let p = write_file(&dir, "bad_cell.spec.json", &bad_cell);
        match SpecLoader::load_file(&p) {
            Err(SpecError::Invalid { reason, .. }) => assert!(reason.contains("cell")),
            other => panic!("expected invalid error, got {other:?}"),
        }
        let bad_tw = GOOD_SPEC.replace("\"trust_weight\": 1.0", "\"trust_weight\": 1.5");
        let p = write_file(&dir, "bad_tw.spec.json", &bad_tw);
        match SpecLoader::load_file(&p) {
            Err(SpecError::Invalid { reason, .. }) => assert!(reason.contains("trust_weight")),
            other => panic!("expected invalid error, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_dir_reports_empty_error() {
        let dir = tmpdir("empty");
        let loader = SpecLoader::new(&dir);
        match loader.load_all() {
            Err(SpecError::Empty(_)) => {}
            other => panic!("expected empty error, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cell_id_validation_matches_schema() {
        for ok in ["C01-01", "C10-10", "C03-07", "C01-09"] {
            assert!(is_valid_cell_id(ok), "{ok}");
        }
        for bad in [
            "C01-00", "C00-01", "C11-01", "C01-11", "c01-01", "C1-01", "C01-1", "C01",
        ] {
            assert!(!is_valid_cell_id(bad), "{bad}");
        }
        for ok in ["C01", "C09", "C10"] {
            assert!(is_valid_category(ok));
        }
        for bad in ["C00", "C11", "c01", "C1", "CX"] {
            assert!(!is_valid_category(bad));
        }
    }

    #[test]
    fn protocol_serde_round_trip() {
        assert_eq!(
            serde_json::to_string(&Protocol::RestJson).unwrap(),
            "\"rest_json\""
        );
        assert_eq!(
            serde_json::to_string(&Protocol::HtmlXhr).unwrap(),
            "\"html_xhr\""
        );
        let p: Protocol = serde_json::from_str("\"rss\"").unwrap();
        assert_eq!(p, Protocol::Rss);
    }
}
