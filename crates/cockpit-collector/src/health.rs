//! Phase 3 connector health dashboard backend: per-site circuit breakers,
//! DART freshness and summary counts.
//!
//! [`SiteHealthTracker`] registers one [`ConnectorRuntimeHealth`] entry per
//! loaded `connectors/*.spec.json` route (40 connectors), tracks successes
//! and failures, opens a circuit after [`CIRCUIT_OPEN_THRESHOLD`] consecutive
//! failures and moves it to [`CircuitState::HalfOpen`] after a
//! [`CIRCUIT_COOLDOWN_MS`] cooldown. `key_configured` is derived from each
//! spec's `auth_env`; `BROWSER_UA` and `SEC_USER_AGENT` are always satisfied
//! because the collector ships built-in user agents for them.
//!
//! Secret values are never stored or logged: only the boolean
//! `key_configured` and error messages without URLs are kept.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::spec::{ConnectorSpec, Feasibility, RouteTier};

/// Consecutive failures before a site's circuit opens.
pub const CIRCUIT_OPEN_THRESHOLD: u32 = 3;

/// Cooldown after which an `Open` circuit is promoted to `HalfOpen`.
pub const CIRCUIT_COOLDOWN_MS: u64 = 120_000;

/// Official OpenDART list and financials routes (not the KIND HTML fallback).
pub fn is_official_opendart(site_id: &str) -> bool {
    matches!(site_id, "c09_opendart_list" | "c08_opendart_financials")
}

/// KRX KIND today-disclosure route.
pub fn is_krx_kind_today(site_id: &str) -> bool {
    site_id == "c09_krx_kind_today"
}

/// Site ids whose last success refreshes the DART freshness gate.
fn refreshes_dart_gate(site_id: &str) -> bool {
    is_official_opendart(site_id) || is_krx_kind_today(site_id)
}

/// Circuit breaker state. Serializes as `snake_case`
/// (`closed` / `open` / `half_open`) and deserializes from snake, UPPER or
/// mixed case spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CircuitState {
    /// Normal operation; requests flow.
    Closed,
    /// Tripped after repeated failures; requests are stopped.
    Open,
    /// Cooldown elapsed; a single probe request is allowed.
    HalfOpen,
}

impl CircuitState {
    /// Parses snake, UPPER or mixed case spellings (`half_open`,
    /// `HALF_OPEN`, `HalfOpen`, ...).
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "closed" => Some(Self::Closed),
            "open" => Some(Self::Open),
            "half_open" | "halfopen" | "half-open" => Some(Self::HalfOpen),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for CircuitState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        CircuitState::parse(&s)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown circuit state `{s}`")))
    }
}

/// One connector route's runtime health snapshot (Phase 3 dashboard model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectorRuntimeHealth {
    /// Connector id, e.g. `c01_yahoo_macro`.
    pub site_id: String,
    /// Category window `C01`..`C10`.
    pub category: String,
    /// Route tier.
    pub route_tier: RouteTier,
    /// Feasibility.
    pub feasibility: Feasibility,
    /// Circuit breaker state.
    pub circuit_state: CircuitState,
    /// Consecutive failures since the last success.
    pub consecutive_failures: u32,
    /// Last success timestamp (ISO-8601, caller-provided).
    pub last_success_at: Option<String>,
    /// Last failure timestamp (ISO-8601, caller-provided).
    pub last_failure_at: Option<String>,
    /// Last successful round-trip latency in milliseconds.
    pub last_latency_ms: Option<u64>,
    /// Remaining token-bucket tokens reported by the last call.
    pub tokens_available: f64,
    /// Declared token-bucket refill rate per minute.
    pub bucket_per_min: f64,
    /// Whether every `auth_env` var is satisfied (no values kept).
    pub key_configured: bool,
    /// Fallback route id from the connector registry (dashboard hint).
    pub fallback_site_id: Option<String>,
    /// Last error message (sanitized: no URLs, no secret values).
    pub last_error: Option<String>,
    /// Items ingested from this route so far (quality telemetry).
    #[serde(default)]
    pub items_ingested: u64,
    /// Items dropped by the noise filter (lexicon gate) (quality telemetry).
    #[serde(default)]
    pub items_filtered_noise: u64,
    /// Items dropped as duplicates (quality telemetry).
    #[serde(default)]
    pub items_deduped: u64,
    /// Publish timestamp of the last item actually published/ingested.
    #[serde(default)]
    pub last_item_published_at: Option<String>,
}

/// Aggregated dashboard counters. `ok + degraded + waiting_key == total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthSummary {
    /// Registered connectors.
    pub total: usize,
    /// Key satisfied, circuit `Closed`, no consecutive failures.
    pub ok: usize,
    /// Key satisfied but degraded (circuit `Open`/`HalfOpen` or failing).
    pub degraded: usize,
    /// Missing at least one required key.
    pub waiting_key: usize,
}

/// Whether an `auth_env` entry is satisfied by the environment.
///
/// `BROWSER_UA` and `SEC_USER_AGENT` are always satisfied because the
/// collector ships built-in user agents for them. Everything else requires a
/// set, non-empty environment variable of the same name. Values are never
/// read into logs or error strings.
pub fn env_satisfied(name: &str) -> bool {
    if matches!(name, "BROWSER_UA" | "SEC_USER_AGENT") {
        return true;
    }
    std::env::var(name)
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
}

/// Parses an ISO-8601 / RFC-3339 timestamp into epoch milliseconds.
fn iso_to_epoch_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// Health tracker for every connector route.
#[derive(Debug, Clone, Default)]
pub struct SiteHealthTracker {
    /// Insertion-ordered site ids (spec load order) for stable output.
    order: Vec<String>,
    /// Per-site health state.
    health: HashMap<String, ConnectorRuntimeHealth>,
    /// Epoch ms at which a site's circuit opened (for cooldown promotion).
    open_since_ms: HashMap<String, i64>,
    /// Last successful DART-family fetch (ISO-8601, fail-closed gate input).
    dart_last_ok_at: Option<String>,
}

impl SiteHealthTracker {
    /// Registers initial health for every spec (typically all 40
    /// connectors), deriving `key_configured` from `auth_env`.
    pub fn from_specs(specs: &[ConnectorSpec]) -> Self {
        let mut tracker = Self::default();
        for spec in specs {
            let entry = ConnectorRuntimeHealth {
                site_id: spec.site_id.clone(),
                category: spec.category.clone(),
                route_tier: spec.route_tier,
                feasibility: spec.feasibility,
                circuit_state: CircuitState::Closed,
                consecutive_failures: 0,
                last_success_at: None,
                last_failure_at: None,
                last_latency_ms: None,
                tokens_available: spec.token_bucket_per_min,
                bucket_per_min: spec.token_bucket_per_min,
                key_configured: spec.auth_env.iter().all(|name| env_satisfied(name)),
                // The typed spec model does not carry `fallback_site_id`
                // (it lives in the registry JSON); the dashboard fills it
                // from there if needed.
                fallback_site_id: None,
                last_error: None,
                items_ingested: 0,
                items_filtered_noise: 0,
                items_deduped: 0,
                last_item_published_at: None,
            };
            tracker.order.push(spec.site_id.clone());
            tracker.health.insert(spec.site_id.clone(), entry);
        }
        tracker
    }

    /// Snapshot of one site's health, if registered.
    pub fn site_health(&self, site_id: &str) -> Option<&ConnectorRuntimeHealth> {
        self.health.get(site_id)
    }

    /// All health entries in spec registration order.
    pub fn all(&self) -> Vec<ConnectorRuntimeHealth> {
        self.order
            .iter()
            .filter_map(|id| self.health.get(id).cloned())
            .collect()
    }

    /// Current circuit state of a site (`Closed` when unregistered).
    pub fn circuit_state(&self, site_id: &str) -> CircuitState {
        self.health
            .get(site_id)
            .map(|h| h.circuit_state)
            .unwrap_or(CircuitState::Closed)
    }

    /// Records a successful fetch: resets failures, closes the circuit and,
    /// for DART-family sites, refreshes the freshness gate timestamp.
    ///
    /// Unknown site ids are ignored (the tracker only tracks loaded specs).
    pub fn record_success(
        &mut self,
        site_id: &str,
        latency_ms: u64,
        remaining_tokens: f64,
        now_iso: &str,
    ) {
        let Some(h) = self.health.get_mut(site_id) else {
            return;
        };
        h.consecutive_failures = 0;
        h.circuit_state = CircuitState::Closed;
        h.last_success_at = Some(now_iso.to_string());
        h.last_latency_ms = Some(latency_ms);
        h.tokens_available = remaining_tokens;
        h.last_error = None;
        self.open_since_ms.remove(site_id);
        if refreshes_dart_gate(site_id) {
            self.dart_last_ok_at = Some(now_iso.to_string());
        }
    }

    /// Records a failed fetch: bumps `consecutive_failures`, stores the
    /// sanitized error and opens the circuit at
    /// [`CIRCUIT_OPEN_THRESHOLD`] consecutive failures.
    pub fn record_failure(
        &mut self,
        site_id: &str,
        err: impl Into<String>,
        remaining_tokens: f64,
        now_iso: &str,
    ) {
        let Some(h) = self.health.get_mut(site_id) else {
            return;
        };
        h.consecutive_failures = h.consecutive_failures.saturating_add(1);
        h.last_failure_at = Some(now_iso.to_string());
        h.last_error = Some(err.into());
        h.tokens_available = remaining_tokens;
        if h.consecutive_failures >= CIRCUIT_OPEN_THRESHOLD {
            h.circuit_state = CircuitState::Open;
            // Cooldown is measured from the tripping failure's timestamp.
            match iso_to_epoch_ms(now_iso) {
                Some(ms) => {
                    self.open_since_ms.insert(site_id.to_string(), ms);
                }
                None => {
                    self.open_since_ms.remove(site_id);
                }
            }
        }
    }

    /// Promotes `Open` circuits whose cooldown has elapsed to `HalfOpen`.
    ///
    /// Callers drive this with their own clock (e.g. the scheduler's
    /// `now_ms`); sites without a parseable open timestamp stay `Open`
    /// (fail-closed).
    pub fn refresh_circuits(&mut self, now_ms: u64) {
        let cooled: Vec<String> = self
            .open_since_ms
            .iter()
            .filter(|(_, opened)| {
                now_ms as i64 >= opened.saturating_add(CIRCUIT_COOLDOWN_MS as i64)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in cooled {
            if let Some(h) = self.health.get_mut(&id) {
                if h.circuit_state == CircuitState::Open {
                    h.circuit_state = CircuitState::HalfOpen;
                }
            }
            self.open_since_ms.remove(&id);
        }
    }

    /// Last successful DART-family fetch timestamp, if any.
    pub fn dart_last_ok_at(&self) -> Option<&str> {
        self.dart_last_ok_at.as_deref()
    }

    /// Records per-poll ingestion quality stats for a site.
    ///
    /// Counters accumulate (saturating); `latest_published` replaces the
    /// stored `last_item_published_at` when the site published at least one
    /// item this poll. Unknown site ids are ignored.
    pub fn record_ingestion_stats(
        &mut self,
        site_id: &str,
        ingested: u64,
        filtered_noise: u64,
        deduped: u64,
        latest_published: Option<&str>,
    ) {
        let Some(h) = self.health.get_mut(site_id) else {
            return;
        };
        h.items_ingested = h.items_ingested.saturating_add(ingested);
        h.items_filtered_noise = h.items_filtered_noise.saturating_add(filtered_noise);
        h.items_deduped = h.items_deduped.saturating_add(deduped);
        if ingested > 0 {
            if let Some(published) = latest_published {
                h.last_item_published_at = Some(published.to_string());
            }
        }
    }

    /// Whether the last DART success is within `max_age_sec` of `now_utc`.
    ///
    /// Fail-closed: missing timestamps or unparsable input count as stale.
    pub fn is_dart_fresh(&self, now_utc: &str, max_age_sec: i64) -> bool {
        let (Some(now_ms), Some(last_ms)) = (
            iso_to_epoch_ms(now_utc),
            self.dart_last_ok_at.as_deref().and_then(iso_to_epoch_ms),
        ) else {
            return false;
        };
        now_ms - last_ms <= max_age_sec * 1000
    }

    /// Dashboard counters (`ok + degraded + waiting_key == total`).
    pub fn summary(&self) -> HealthSummary {
        let mut summary = HealthSummary {
            total: self.health.len(),
            ok: 0,
            degraded: 0,
            waiting_key: 0,
        };
        for h in self.health.values() {
            if !h.key_configured {
                summary.waiting_key += 1;
            } else if h.circuit_state == CircuitState::Closed && h.consecutive_failures == 0 {
                summary.ok += 1;
            } else {
                summary.degraded += 1;
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{Extractors, Protocol};
    use std::collections::HashMap;
    use std::path::Path;

    fn synthetic_spec(site_id: &str) -> ConnectorSpec {
        ConnectorSpec {
            site_id: site_id.to_string(),
            category: "C01".to_string(),
            domain: "example.test".to_string(),
            protocol: Protocol::RestJson,
            route_tier: RouteTier::T0OfficialRest,
            feasibility: Feasibility::ReadyNoKey,
            method: "GET".to_string(),
            url: format!("https://example.test/{site_id}"),
            poll_sec: 60.0,
            trust_weight: 1.0,
            auth_env: Vec::new(),
            extractors: Extractors::default(),
            default_cells: vec!["C01-01".to_string()],
            token_bucket_per_min: 10.0,
            headers: HashMap::new(),
            limitations: Vec::new(),
            probe_override_url: None,
        }
    }

    #[test]
    fn official_opendart_is_separate_from_krx_kind() {
        assert!(is_official_opendart("c09_opendart_list"));
        assert!(is_official_opendart("c08_opendart_financials"));
        assert!(!is_official_opendart("c09_krx_kind_today"));
        assert!(is_krx_kind_today("c09_krx_kind_today"));
        assert!(!is_krx_kind_today("c08_opendart_financials"));
        assert!(refreshes_dart_gate("c09_opendart_list"));
        assert!(refreshes_dart_gate("c09_krx_kind_today"));
        assert!(!refreshes_dart_gate("c01_yahoo_macro"));
    }

    fn epoch_ms(iso: &str) -> u64 {
        chrono::DateTime::parse_from_rfc3339(iso)
            .unwrap()
            .timestamp_millis() as u64
    }

    #[test]
    fn circuit_state_serializes_snake_and_deserializes_any_case() {
        assert_eq!(
            serde_json::to_string(&CircuitState::HalfOpen).unwrap(),
            "\"half_open\""
        );
        assert_eq!(
            serde_json::to_string(&CircuitState::Closed).unwrap(),
            "\"closed\""
        );
        for spelling in ["\"half_open\"", "\"HALF_OPEN\"", "\"HalfOpen\""] {
            let parsed: CircuitState = serde_json::from_str(spelling).unwrap();
            assert_eq!(parsed, CircuitState::HalfOpen, "{spelling}");
        }
        assert!(serde_json::from_str::<CircuitState>("\"bogus\"").is_err());
    }

    #[test]
    fn health_snapshot_serializes_round_trip() {
        let entry = ConnectorRuntimeHealth {
            site_id: "c01_fred_csv".to_string(),
            category: "C01".to_string(),
            route_tier: RouteTier::T1OfficialFeed,
            feasibility: Feasibility::ReadyNoKey,
            circuit_state: CircuitState::Open,
            consecutive_failures: 3,
            last_success_at: Some("2026-11-27T09:00:00Z".to_string()),
            last_failure_at: Some("2026-11-27T09:01:00Z".to_string()),
            last_latency_ms: Some(150),
            tokens_available: 0.5,
            bucket_per_min: 2.0,
            key_configured: true,
            fallback_site_id: Some("c01_fred_api".to_string()),
            last_error: Some("http status 503".to_string()),
            items_ingested: 42,
            items_filtered_noise: 7,
            items_deduped: 3,
            last_item_published_at: Some("2026-11-27T09:00:00Z".to_string()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"circuit_state\":\"open\""));
        assert!(json.contains("\"route_tier\":\"T1_OFFICIAL_FEED\""));
        let back: ConnectorRuntimeHealth = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn health_snapshot_deserializes_without_quality_fields() {
        // Legacy JSON written before the quality telemetry fields existed
        // must still deserialize (serde defaults: 0/0/0/None).
        let legacy = r#"{
            "site_id": "c01_fred_csv",
            "category": "C01",
            "route_tier": "T0_OFFICIAL_REST",
            "feasibility": "READY_NO_KEY",
            "circuit_state": "closed",
            "consecutive_failures": 0,
            "last_success_at": null,
            "last_failure_at": null,
            "last_latency_ms": null,
            "tokens_available": 30.0,
            "bucket_per_min": 30.0,
            "key_configured": true,
            "fallback_site_id": null,
            "last_error": null
        }"#;
        let back: ConnectorRuntimeHealth = serde_json::from_str(legacy).unwrap();
        assert_eq!(back.items_ingested, 0);
        assert_eq!(back.items_filtered_noise, 0);
        assert_eq!(back.items_deduped, 0);
        assert_eq!(back.last_item_published_at, None);
    }

    #[test]
    fn record_ingestion_stats_accumulates_and_stamps_latest_published() {
        let mut tracker = SiteHealthTracker::from_specs(&[synthetic_spec("c_ok")]);
        // Unknown site ids are ignored.
        tracker.record_ingestion_stats("ghost", 5, 1, 2, Some("2026-11-27T00:00:00Z"));

        tracker.record_ingestion_stats("c_ok", 10, 3, 2, Some("2026-11-27T00:00:01Z"));
        tracker.record_ingestion_stats("c_ok", 5, 1, 0, None);
        let h = tracker.site_health("c_ok").unwrap();
        assert_eq!(h.items_ingested, 15);
        assert_eq!(h.items_filtered_noise, 4);
        assert_eq!(h.items_deduped, 2);
        // Zero-ingest polls must not stamp the published timestamp.
        assert_eq!(
            h.last_item_published_at.as_deref(),
            Some("2026-11-27T00:00:01Z")
        );

        // A poll that ingests something with no timestamp leaves the old one.
        tracker.record_ingestion_stats("c_ok", 1, 0, 0, None);
        let h = tracker.site_health("c_ok").unwrap();
        assert_eq!(
            h.last_item_published_at.as_deref(),
            Some("2026-11-27T00:00:01Z")
        );

        // A fresh ingest with a newer timestamp replaces it.
        tracker.record_ingestion_stats("c_ok", 1, 0, 0, Some("2026-11-27T00:05:00Z"));
        let h = tracker.site_health("c_ok").unwrap();
        assert_eq!(
            h.last_item_published_at.as_deref(),
            Some("2026-11-27T00:05:00Z")
        );
    }

    #[test]
    fn from_specs_registers_all_40_real_connectors() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors");
        let specs = crate::spec::SpecLoader::new(&dir).load_all().unwrap();
        assert_eq!(specs.len(), 40);

        let tracker = SiteHealthTracker::from_specs(&specs);
        let all = tracker.all();
        assert_eq!(all.len(), 40);
        assert_eq!(all[0].site_id, specs[0].site_id);

        let yahoo = tracker.site_health("c01_yahoo_macro").unwrap();
        assert_eq!(yahoo.category, "C01");
        assert_eq!(yahoo.circuit_state, CircuitState::Closed);
        assert_eq!(yahoo.bucket_per_min, 6.0);
        assert_eq!(yahoo.consecutive_failures, 0);
        assert!(yahoo.last_success_at.is_none());

        // Built-in UA pseudo-keys are always satisfied; keyless routes too.
        assert!(
            tracker
                .site_health("c03_trendforce")
                .unwrap()
                .key_configured
        );
        assert!(tracker.site_health("c03_sec_edgar").unwrap().key_configured);
        assert!(tracker.site_health("c01_fred_csv").unwrap().key_configured);
        // Real keys follow the actual environment (value is never logged).
        let dart_expected = std::env::var("DART_API_KEY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        assert_eq!(
            tracker
                .site_health("c09_opendart_list")
                .unwrap()
                .key_configured,
            dart_expected
        );

        let summary = tracker.summary();
        assert_eq!(summary.total, 40);
        assert_eq!(
            summary.total,
            summary.ok + summary.degraded + summary.waiting_key
        );
        assert!(!tracker.is_dart_fresh("2026-11-27T00:00:00Z", 60));
    }

    #[test]
    fn summary_counts_ok_degraded_and_waiting_key() {
        let mut waiting = synthetic_spec("c_wait");
        waiting.auth_env = vec!["SEONGYEONG_DEFINITELY_UNSET_ENV_XYZ".to_string()];
        waiting.feasibility = Feasibility::ReadyWithFreeKey;
        let degraded = synthetic_spec("c_degraded");
        let mut tracker =
            SiteHealthTracker::from_specs(&[synthetic_spec("c_ok"), waiting, degraded]);

        let summary = tracker.summary();
        assert_eq!(
            (
                summary.total,
                summary.ok,
                summary.degraded,
                summary.waiting_key
            ),
            (3, 2, 0, 1)
        );

        tracker.record_failure("c_degraded", "boom", 5.0, "2026-11-27T00:00:00Z");
        let summary = tracker.summary();
        assert_eq!((summary.ok, summary.degraded), (1, 1));
    }

    #[test]
    fn record_success_resets_failures_and_dart_only_tracks_dart_sites() {
        let mut tracker = SiteHealthTracker::from_specs(&[
            synthetic_spec("c09_opendart_list"),
            synthetic_spec("c01_fred_csv"),
        ]);
        tracker.record_failure("c09_opendart_list", "e1", 1.0, "2026-11-27T10:00:00Z");
        tracker.record_success("c01_fred_csv", 42, 9.5, "2026-11-27T10:00:01Z");
        // Non-DART success must not refresh the freshness gate.
        assert!(tracker.dart_last_ok_at().is_none());

        tracker.record_success("c09_opendart_list", 100, 2.0, "2026-11-27T10:00:05Z");
        let h = tracker.site_health("c09_opendart_list").unwrap();
        assert_eq!(h.consecutive_failures, 0);
        assert_eq!(h.circuit_state, CircuitState::Closed);
        assert_eq!(h.last_latency_ms, Some(100));
        assert_eq!(h.tokens_available, 2.0);
        assert!(h.last_error.is_none());
        assert_eq!(tracker.dart_last_ok_at(), Some("2026-11-27T10:00:05Z"));
        assert!(tracker.is_dart_fresh("2026-11-27T10:01:05Z", 60));
        assert!(!tracker.is_dart_fresh("2026-11-27T10:01:06Z", 60));
        assert!(!tracker.is_dart_fresh("not-a-timestamp", 60));
        assert!(!tracker.is_dart_fresh("2026-11-27T10:01:05Z", -1));
    }

    #[test]
    fn three_failures_open_circuit_then_half_open_after_cooldown() {
        let mut tracker = SiteHealthTracker::from_specs(&[synthetic_spec("c09_krx_kind_today")]);
        tracker.record_failure("c09_krx_kind_today", "e1", 1.0, "2026-11-27T00:00:00Z");
        tracker.record_failure("c09_krx_kind_today", "e2", 1.0, "2026-11-27T00:01:00Z");
        assert_eq!(
            tracker.circuit_state("c09_krx_kind_today"),
            CircuitState::Closed
        );
        tracker.record_failure("c09_krx_kind_today", "e3", 1.0, "2026-11-27T00:02:00Z");
        let h = tracker.site_health("c09_krx_kind_today").unwrap();
        assert_eq!(h.consecutive_failures, 3);
        assert_eq!(h.circuit_state, CircuitState::Open);
        assert_eq!(h.last_error.as_deref(), Some("e3"));
        assert_eq!(h.last_failure_at.as_deref(), Some("2026-11-27T00:02:00Z"));

        // Still inside the 120s cooldown.
        tracker.refresh_circuits(epoch_ms("2026-11-27T00:03:59Z"));
        assert_eq!(
            tracker.circuit_state("c09_krx_kind_today"),
            CircuitState::Open
        );
        // Cooldown elapsed: a probe (HalfOpen) is allowed.
        tracker.refresh_circuits(epoch_ms("2026-11-27T00:04:00Z"));
        assert_eq!(
            tracker.circuit_state("c09_krx_kind_today"),
            CircuitState::HalfOpen
        );
        // Probe success closes the circuit.
        tracker.record_success("c09_krx_kind_today", 90, 2.5, "2026-11-27T00:04:05Z");
        assert_eq!(
            tracker.circuit_state("c09_krx_kind_today"),
            CircuitState::Closed
        );
        assert!(tracker.dart_last_ok_at().is_some());
    }

    #[test]
    fn half_open_failure_reopens_with_fresh_cooldown() {
        let mut tracker =
            SiteHealthTracker::from_specs(&[synthetic_spec("c08_opendart_financials")]);
        for (i, iso) in [
            "2026-11-27T00:00:00Z",
            "2026-11-27T00:01:00Z",
            "2026-11-27T00:02:00Z",
        ]
        .into_iter()
        .enumerate()
        {
            tracker.record_failure("c08_opendart_financials", format!("e{i}"), 0.0, iso);
        }
        tracker.refresh_circuits(epoch_ms("2026-11-27T00:04:01Z"));
        assert_eq!(
            tracker.circuit_state("c08_opendart_financials"),
            CircuitState::HalfOpen
        );
        // Probe fails: circuit re-opens, cooldown restarts from this failure.
        tracker.record_failure("c08_opendart_financials", "e3", 0.0, "2026-11-27T00:04:10Z");
        assert_eq!(
            tracker.circuit_state("c08_opendart_financials"),
            CircuitState::Open
        );
        tracker.refresh_circuits(epoch_ms("2026-11-27T00:06:00Z"));
        assert_eq!(
            tracker.circuit_state("c08_opendart_financials"),
            CircuitState::Open
        );
        tracker.refresh_circuits(epoch_ms("2026-11-27T00:06:10Z"));
        assert_eq!(
            tracker.circuit_state("c08_opendart_financials"),
            CircuitState::HalfOpen
        );
    }

    #[test]
    fn unknown_site_records_are_ignored() {
        let mut tracker = SiteHealthTracker::from_specs(&[synthetic_spec("c_ok")]);
        tracker.record_success("ghost", 1, 1.0, "2026-11-27T00:00:00Z");
        tracker.record_failure("ghost", "boo", 0.0, "2026-11-27T00:00:00Z");
        assert_eq!(tracker.all().len(), 1);
        assert_eq!(tracker.summary().total, 1);
        assert!(tracker.site_health("ghost").is_none());
    }
}
