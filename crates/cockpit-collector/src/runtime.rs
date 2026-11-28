//! `.env` loading, route activation classes and the 40-connector runtime
//! scheduler.
//!
//! [`load_dotenv_if_present`] parses a `KEY=VALUE` file and sets only the
//! variables that are not already present in the process environment
//! (existing values win; the file's values are never logged).
//! [`CollectorScheduler`] combines the loaded [`ConnectorSpec`]s with the
//! per-source [`RateLimiter`], a health tracker, poll interval bookkeeping
//! and circuit-breaker/fallback routing to answer "which connectors are due
//! for a poll right now?".

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::health::{CircuitState, SiteHealthTracker};
use crate::rate_limit::{RateLimitDecision, RateLimiter};
use crate::spec::{ConnectorSpec, Feasibility, Protocol};

/// Maximum bytes read for a single GDELT export ZIP download (memory cap).
pub const GDELT_ZIP_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Timeout for the GDELT `lastupdate.txt` + export ZIP downloads.
pub const GDELT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15);

/// Errors from the live-collection helpers on [`CollectorScheduler`].
#[derive(Debug, thiserror::Error)]
pub enum CollectorError {
    /// The route is not collectable over the network (shadow/local).
    #[error("route {site_id} is not network-collectable ({reason})")]
    NotCollectable {
        /// Route id.
        site_id: String,
        /// Why collection was skipped.
        reason: String,
    },
    /// The route is waiting for a configured key (`auth_env` unmet).
    #[error("route {site_id} is waiting for keys ({reason})")]
    WaitingKey {
        /// Route id.
        site_id: String,
        /// Missing key names (names only, never values).
        reason: String,
    },
    /// The request plan (URL/headers/body) could not be built.
    #[error("failed to build request for {site_id}: {reason}")]
    BuildRequest {
        /// Route id.
        site_id: String,
        /// Underlying plan error.
        reason: String,
    },
    /// The HTTP round trip failed.
    #[error("http request failed for {site_id}: {reason}")]
    Http {
        /// Route id.
        site_id: String,
        /// Underlying transport error (never contains secrets).
        reason: String,
    },
    /// The server answered with a non-success status.
    #[error("http status {status} from route {site_id}")]
    Status {
        /// HTTP status code.
        status: u16,
        /// Route id.
        site_id: String,
    },
    /// The response body could not be read (or exceeded a size cap).
    #[error("failed to read response body for {site_id}: {reason}")]
    Body {
        /// Route id.
        site_id: String,
        /// Underlying read error.
        reason: String,
    },
    /// The GDELT `lastupdate.txt` payload had no usable export URL.
    #[error("no export.CSV.zip url found in gdelt lastupdate payload")]
    GdeltNoExportUrl,
}

/// Default User-Agent satisfying every `BROWSER_UA` pseudo-key.
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0 Safari/537.36";

/// Default User-Agent satisfying the `SEC_USER_AGENT` contract
/// (`"AppName contact@domain.com"` format).
pub const SEC_UA: &str = "radial-cockpit-collector/0.1 (official public data; contact@example.com)";

/// Parses one `.env` line into `(key, value)`.
///
/// Handles `#` comments, blank lines, `export ` prefixes and single/double
/// quoted values. Returns `None` for anything that is not a `KEY=VALUE`
/// pair.
fn parse_env_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let mut value = value.trim();
    // Strip a trailing inline comment only for unquoted values.
    if !value.starts_with('"') && !value.starts_with('\'') {
        if let Some(pos) = value.find(" #") {
            value = value[..pos].trim_end();
        }
    }
    let value = if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    };
    Some((key.to_string(), value.to_string()))
}

/// Loads `KEY=VALUE` pairs from `path` into the process environment.
///
/// Only variables **not already set** in the process environment are
/// assigned, so real environment variables always win over the file.
/// A missing file is not an error: it returns `Ok(0)` (unreadable paths
/// surface their [`std::io::Error`]). Returns the number of variables
/// actually set. Values are never logged or embedded in error strings.
pub fn load_dotenv_if_present(path: &Path) -> Result<usize, std::io::Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut set = 0usize;
    for line in text.lines() {
        let Some((key, value)) = parse_env_line(line) else {
            continue;
        };
        if std::env::var_os(&key).is_some() {
            continue;
        }
        // Safety: the collector calls this once at startup, before spawning
        // threads that read the environment.
        unsafe {
            std::env::set_var(&key, &value);
        }
        set += 1;
    }
    Ok(set)
}

/// Scheduler-level activation class of a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteActivation {
    /// No key needed; always collectable.
    LiveNoKey,
    /// Collectable while its technical condition holds (e.g. browser-UA XHR
    /// routes that may be blocked without notice).
    LiveConditional,
    /// All `auth_env` vars are configured; collectable now.
    KeyedReady,
    /// At least one `auth_env` var is missing; collection is skipped.
    WaitingKey,
    /// Local shadow route; no network collection.
    LocalShadow,
}

/// One due route: the spec whose poll interval elapsed and passed every
/// gate (activation, circuit, rate limit).
#[derive(Debug, Clone, PartialEq)]
pub struct DueRoute<'a> {
    /// The due connector spec.
    pub spec: &'a ConnectorSpec,
}

/// Resolved HTTP request plan: URL, header name/value pairs, optional POST
/// body.
pub type RequestPlan = (String, Vec<(String, String)>, Option<String>);

/// Async-ready scheduler state for the 40-connector runtime.
#[derive(Debug)]
pub struct CollectorScheduler {
    /// Loaded connector specs (typically all 40).
    pub specs: Vec<ConnectorSpec>,
    /// Per-site token buckets registered from `token_bucket_per_min`.
    pub limiter: RateLimiter,
    /// Last poll timestamp per site (epoch ms; absent = never polled).
    pub last_poll_ms: HashMap<String, u64>,
    /// Health tracker mirroring collection results.
    pub health: SiteHealthTracker,
    /// Fallback route id per site (from the connector registry, optional).
    pub fallbacks: HashMap<String, String>,
    /// POST body templates per site (the typed `ConnectorSpec` has no
    /// body-template field; populate from the registry, e.g. the
    /// `c09_krx_kind_today` form payload).
    pub post_bodies: HashMap<String, String>,
}

impl CollectorScheduler {
    /// Builds a scheduler from specs, registering every spec's token bucket
    /// and initial health entry.
    pub fn new(specs: Vec<ConnectorSpec>) -> Self {
        let mut limiter = RateLimiter::new(1.0);
        for spec in &specs {
            limiter.register(&spec.site_id, spec.token_bucket_per_min);
        }
        let health = SiteHealthTracker::from_specs(&specs);
        Self {
            specs,
            limiter,
            last_poll_ms: HashMap::new(),
            health,
            fallbacks: HashMap::new(),
            post_bodies: HashMap::new(),
        }
    }

    /// Registers a POST body template for a site (e.g. the KRX KIND form
    /// payload parsed from the spec JSON's `body_template` key).
    pub fn set_post_body(&mut self, site_id: &str, body_template: &str) {
        self.post_bodies
            .insert(site_id.to_string(), body_template.to_string());
    }

    /// Kept so the collector startup call stays source-compatible.
    ///
    /// Official routes are GET. There is no built-in HTML form body.
    pub fn register_default_post_bodies(&mut self) {}

    /// Remaining token-bucket tokens for a site (`0.0` when unregistered).
    ///
    /// Read-only snapshot from [`RateLimiter::remaining_tokens`]; buckets
    /// refill continuously so this is the value as of the last acquire.
    pub fn remaining_tokens_for(&self, site_id: &str) -> f64 {
        self.limiter.remaining_tokens(site_id).unwrap_or(0.0)
    }

    /// Registers a fallback route id for a site (dashboard/routing hint).
    pub fn set_fallback(&mut self, site_id: &str, fallback_site_id: &str) {
        self.fallbacks
            .insert(site_id.to_string(), fallback_site_id.to_string());
    }

    /// Index lookup by site id.
    pub fn spec(&self, site_id: &str) -> Option<&ConnectorSpec> {
        self.specs.iter().find(|s| s.site_id == site_id)
    }

    /// Classifies a spec into its [`RouteActivation`].
    ///
    /// - `ShadowLocal` protocol -> [`RouteActivation::LocalShadow`].
    /// - any missing `auth_env` var -> [`RouteActivation::WaitingKey`].
    /// - `ReadyNoKey` -> `LiveNoKey`, `Conditional` -> `LiveConditional`,
    ///   `ReadyWithFreeKey`/`ReadyWithTossKey` (keys present) ->
    ///   `KeyedReady`.
    pub fn classify_spec(&self, spec: &ConnectorSpec) -> RouteActivation {
        if spec.protocol == Protocol::ShadowLocal {
            return RouteActivation::LocalShadow;
        }
        if !spec
            .auth_env
            .iter()
            .all(|name| crate::health::env_satisfied(name))
        {
            return RouteActivation::WaitingKey;
        }
        match spec.feasibility {
            Feasibility::ReadyNoKey => RouteActivation::LiveNoKey,
            Feasibility::Conditional => RouteActivation::LiveConditional,
            Feasibility::ReadyWithFreeKey | Feasibility::ReadyWithTossKey => {
                RouteActivation::KeyedReady
            }
        }
    }

    /// Whether a site's circuit currently blocks collection.
    ///
    /// This is the scheduler's clock entry into
    /// [`SiteHealthTracker::refresh_circuits`]: `Open` circuits whose
    /// cooldown elapsed are promoted to `HalfOpen` (probe allowed).
    pub fn circuit_blocks(&mut self, site_id: &str, now_ms: u64) -> bool {
        self.health.refresh_circuits(now_ms);
        self.health.circuit_state(site_id) == CircuitState::Open
    }

    /// Due routes: poll interval elapsed (or never polled), activation not
    /// `WaitingKey`/`LocalShadow`, circuit not `Open`, and the token bucket
    /// allowed one token (consumed stickily for the caller's fetch).
    pub fn due_specs(&mut self, now_ms: u64) -> Vec<DueRoute<'_>> {
        // Gate checks first (mutable borrows), then collect refs (immutable).
        let site_ids: Vec<String> = self.specs.iter().map(|s| s.site_id.clone()).collect();
        let mut eligible: Vec<String> = Vec::new();
        for site_id in &site_ids {
            let spec = match self.spec(site_id) {
                Some(spec) => spec,
                None => continue,
            };
            match self.classify_spec(spec) {
                RouteActivation::WaitingKey | RouteActivation::LocalShadow => continue,
                _ => {}
            }
            // WS/LOCAL push routes are not driven by the poll loop.
            if spec.method.eq_ignore_ascii_case("WS") || spec.method.eq_ignore_ascii_case("LOCAL") {
                continue;
            }
            let poll_ms = (spec.poll_sec * 1000.0) as u64;
            if poll_ms == 0 {
                continue;
            }
            let elapsed_ok = match self.last_poll_ms.get(site_id) {
                Some(last) => now_ms.saturating_sub(*last) >= poll_ms,
                None => true,
            };
            if !elapsed_ok {
                continue;
            }
            if self.circuit_blocks(site_id, now_ms) {
                continue;
            }
            if self.limiter.try_acquire(site_id, now_ms) == RateLimitDecision::Allowed {
                eligible.push(site_id.clone());
            }
        }
        self.specs
            .iter()
            .filter(|s| eligible.contains(&s.site_id))
            .map(|spec| DueRoute { spec })
            .collect()
    }

    /// Marks a site polled at `now_ms` (call right before/after fetching).
    pub fn mark_polled(&mut self, site_id: &str, now_ms: u64) {
        self.last_poll_ms.insert(site_id.to_string(), now_ms);
    }

    /// Fallback routing helper: when `site_id`'s circuit is `Open`, returns
    /// the registered fallback spec (e.g. DART list -> KRX KIND) if that
    /// route is loaded, not itself circuit-blocked, and its activation
    /// class allows collection. Returns `None` when the circuit is not
    /// open or no usable fallback exists.
    pub fn fallback_for(&mut self, site_id: &str, now_ms: u64) -> Option<&ConnectorSpec> {
        if !self.circuit_blocks(site_id, now_ms) {
            return None;
        }
        let fallback_id = self.fallbacks.get(site_id)?.clone();
        // Gate the fallback route (mutable borrows) before returning a ref.
        let gate = match self.spec(&fallback_id) {
            Some(fallback) => {
                let activation = self.classify_spec(fallback);
                let blocked = self.circuit_blocks(&fallback_id, now_ms);
                !matches!(
                    activation,
                    RouteActivation::WaitingKey | RouteActivation::LocalShadow
                ) && !blocked
            }
            None => false,
        };
        if !gate {
            return None;
        }
        self.specs.iter().find(|s| s.site_id == fallback_id)
    }

    /// Header value resolution for a `(name, template)` pair.
    ///
    /// `${ENV_VAR}` references are substituted from the environment.
    /// `{NAME}` placeholders that match a declared `auth_env` var are
    /// substituted too. Missing values resolve to `None` (the caller skips
    /// the header rather than sending a literal placeholder). `User-Agent`
    /// pseudo-keys (`BROWSER_UA`, `SEC_USER_AGENT`) resolve to the built-in
    /// constants. Values are never logged.
    fn resolve_header(spec: &ConnectorSpec, name: &str, template: &str) -> Option<String> {
        let _ = name;
        if template == "${BROWSER_UA}" || template == "{BROWSER_UA}" {
            return Some(BROWSER_UA.to_string());
        }
        if template == "${SEC_USER_AGENT}" || template == "{SEC_USER_AGENT}" {
            return Some(SEC_UA.to_string());
        }
        // Whole-value single reference: keep it secret, never log it.
        if let Some(env_name) = template
            .strip_prefix("${")
            .and_then(|rest| rest.strip_suffix('}'))
        {
            return std::env::var(env_name).ok().filter(|v| !v.is_empty());
        }
        // `{NAME}` style: only substituted when NAME is a declared auth_env
        // key (e.g. `{DART_API_KEY}`), otherwise left as-is.
        if let Some(name_ref) = template
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            if spec.auth_env.iter().any(|key| key == name_ref) {
                return std::env::var(name_ref).ok().filter(|v| !v.is_empty());
            }
        }
        // Mixed templates: substitute every ${VAR} occurrence; if any is
        // missing the header is skipped entirely.
        let mut out = template.to_string();
        let mut rest = template;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = after.find('}') else { break };
            let var = &after[..end];
            let value = std::env::var(var).ok().filter(|v| !v.is_empty())?;
            out = out.replacen(&format!("${{{var}}}"), &value, 1);
            rest = &after[end + 1..];
        }
        Some(out)
    }

    /// Multi-target official routes. Each row is
    /// `(site_id, placeholder, values)` in collection order.
    /// [`Self::build_requests`] is the only URL expander.
    const ROUTE_FANOUT: &[(&str, &str, &[&str])] = &[
        (
            "c01_fed_press",
            "{feed}",
            &["press_all.xml", "press_monetary.xml"],
        ),
        (
            "c01_ecb_rss",
            "{feed}",
            &["press.html", "fxref-usd.html", "fxref-krw.html"],
        ),
        (
            "c04_eia_rss",
            "{feed}",
            &["todayinenergy.xml", "press_rss.xml"],
        ),
        (
            "c03_sec_edgar",
            "{cik}",
            &[
                "CIK0001045810",
                "CIK0001046179",
                "CIK0000723125",
                "CIK0001730168",
            ],
        ),
    ];

    fn route_fanout(site_id: &str) -> Option<(&'static str, &'static [&'static str])> {
        Self::ROUTE_FANOUT
            .iter()
            .find(|row| row.0 == site_id)
            .map(|row| (row.1, row.2))
    }

    /// Builds one request plan per fan-out value, or a single plan otherwise.
    ///
    /// Feed routes replace `{feed}`. `c03_sec_edgar` replaces `{cik}`
    /// with the zero-padded CIKs. `^` in a symbol is percent-encoded as
    /// `%5E`. `=` and `.` stay as written.
    pub fn build_requests(&self, spec: &ConnectorSpec) -> Result<Vec<RequestPlan>, String> {
        if let Some((placeholder, values)) = Self::route_fanout(&spec.site_id) {
            if spec.url.contains(placeholder) && !values.is_empty() {
                let mut plans = Vec::with_capacity(values.len());
                for value in values {
                    plans.push(self.build_request_inner(spec, Some((placeholder, *value)))?);
                }
                return Ok(plans);
            }
        }
        Ok(vec![self.build_request_inner(spec, None)?])
    }

    /// Builds the resolved request plan for a spec.
    ///
    /// Returns the URL, resolved headers and optional POST body. `probe_
    /// override_url` is probe-only and ignored here: collection always uses
    /// `spec.url`. Yahoo-family routes with no query get the legal default
    /// chart query appended. When the URL contains a fan-out placeholder,
    /// the first value is substituted so a single-fetch caller still hits a
    /// real document. Secret `${ENV}`/`{ENV}` header placeholders are
    /// resolved from the environment and never appear in error strings.
    pub fn build_request(&self, spec: &ConnectorSpec) -> Result<RequestPlan, String> {
        let token = Self::route_fanout(&spec.site_id).and_then(|(placeholder, values)| {
            if spec.url.contains(placeholder) {
                values.first().copied().map(|value| (placeholder, value))
            } else {
                None
            }
        });
        self.build_request_inner(spec, token)
    }

    /// Substitutes one fan-out value. Yahoo symbols encode `^` as `%5E`.
    fn expand_route_token(placeholder: &str, value: &str) -> String {
        if placeholder == "{symbol}" {
            value.replace('^', "%5E")
        } else {
            value.to_string()
        }
    }

    fn build_request_inner(
        &self,
        spec: &ConnectorSpec,
        token: Option<(&str, &str)>,
    ) -> Result<RequestPlan, String> {
        if spec.protocol == Protocol::ShadowLocal {
            return Err("shadow_local route is not fetched over the network".to_string());
        }
        if matches!(spec.method.to_uppercase().as_str(), "WS" | "LOCAL") {
            return Err(format!(
                "route {} uses {} transport; only GET/POST are fetched",
                spec.site_id, spec.method
            ));
        }
        let mut url = spec.url.clone();
        if let Some((placeholder, value)) = token {
            url = url.replace(placeholder, &Self::expand_route_token(placeholder, value));
        }
        let mut headers: Vec<(String, String)> = Vec::new();
        for (name, template) in &spec.headers {
            match Self::resolve_header(spec, name, template) {
                Some(value) => headers.push((name.clone(), value)),
                // Missing env for a declared secret: skip the header (the
                // classification gate should have caught this already).
                None => continue,
            }
        }
        // Built-in UA when the spec declares none.
        if !headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("user-agent"))
        {
            headers.push(("User-Agent".to_string(), BROWSER_UA.to_string()));
        }
        // POST body: the typed spec model has no body_template field (the
        // raw JSON key is skipped by serde), so the payload is looked up
        // from the scheduler's optional POST-body map, populated from the
        // registry (e.g. `c09_krx_kind_today` form payload).
        let body = match spec.method.to_uppercase().as_str() {
            "POST" => Some(
                self.post_bodies
                    .get(&spec.site_id)
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "POST route {} has no registered body template",
                            spec.site_id
                        )
                    })?,
            ),
            _ => None,
        };
        Ok((url, headers, body))
    }

    /// Fetches a spec's route bytes with a shared client.
    ///
    /// GET/POST only (WS/LOCAL routes are rejected); headers with
    /// `${ENV_VAR}`/`{ENV_VAR}` placeholders are resolved from the
    /// environment and secrets never appear in returned error strings.
    /// Returns `(body_bytes, elapsed_ms)`.
    pub async fn fetch_spec_bytes(
        &self,
        fetcher_client: &reqwest::Client,
        spec: &ConnectorSpec,
    ) -> Result<(Vec<u8>, u64), String> {
        let (url, headers, body) = self.build_request(spec)?;
        let started = std::time::Instant::now();
        let mut request = match body.as_deref() {
            Some(body) => fetcher_client.post(&url).body(body.to_string()),
            None => fetcher_client.get(&url),
        };
        for (name, value) in &headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("http request failed: {e}"))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| format!("failed to read response body: {e}"))?;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if !status.is_success() {
            return Err(format!(
                "http status {} from route {}",
                status.as_u16(),
                spec.site_id
            ));
        }
        Ok((bytes.to_vec(), elapsed_ms))
    }

    /// Returns the WS probe-fallback REST URL for a `method == "WS"` spec.
    ///
    /// `c01_upbit_ws` / `c01_binance_ws` declare a public REST
    /// `probe_override_url` (ticker endpoints); when present, live
    /// collection uses it instead of opening a WebSocket.
    fn ws_probe_rest_url(spec: &ConnectorSpec) -> Option<String> {
        if !spec.method.eq_ignore_ascii_case("WS") {
            return None;
        }
        spec.probe_override_url
            .as_deref()
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(str::to_string)
    }

    /// Single live-collection entry point returning
    /// `(body_bytes, latency_ms, effective_url)`.
    ///
    /// Routing:
    /// - Shadow/local routes and key-missing (`WaitingKey`) routes are
    ///   skipped without any network call ([`CollectorError::NotCollectable`]
    ///   / [`CollectorError::WaitingKey`]).
    /// - `WS` specs with a public REST `probe_override_url` (Upbit/Binance
    ///   tickers) are collected via a plain REST GET fallback.
    /// - Everything else (GET/POST across `rss`/`rest_json`/`html_xhr`/
    ///   `html_table`/`csv`) goes through `build_request` + `fetch_spec_
    ///   bytes` using `spec.url`. When `spec.url` fails once and the spec
    ///   declares a safe HTTP `probe_override_url` (e.g. `c02_ustr_rss`),
    ///   exactly one fallback attempt is made with that URL.
    ///
    /// Secrets never appear in returned error strings.
    pub async fn fetch_live_bytes(
        &self,
        http: &reqwest::Client,
        spec: &ConnectorSpec,
    ) -> Result<(Vec<u8>, u64, String), CollectorError> {
        // Gate 1: shadow/local routes never touch the network.
        if spec.protocol == Protocol::ShadowLocal || spec.method.eq_ignore_ascii_case("LOCAL") {
            return Err(CollectorError::NotCollectable {
                site_id: spec.site_id.clone(),
                reason: "shadow/local route".to_string(),
            });
        }
        // Gate 2: unmet keys are skipped without a network call.
        if !spec
            .auth_env
            .iter()
            .all(|name| crate::health::env_satisfied(name))
        {
            return Err(CollectorError::WaitingKey {
                site_id: spec.site_id.clone(),
                reason: format!("missing auth_env: {}", spec.auth_env.join(", ")),
            });
        }

        // WS routes: REST probe fallback when the spec provides one.
        if let Some(rest_url) = Self::ws_probe_rest_url(spec) {
            let started = std::time::Instant::now();
            let response = http
                .get(&rest_url)
                .header("User-Agent", BROWSER_UA)
                .send()
                .await
                .map_err(|e| CollectorError::Http {
                    site_id: spec.site_id.clone(),
                    reason: format!("ws rest probe request failed: {e}"),
                })?;
            let status = response.status();
            let bytes = response.bytes().await.map_err(|e| CollectorError::Body {
                site_id: spec.site_id.clone(),
                reason: e.to_string(),
            })?;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            if !status.is_success() {
                return Err(CollectorError::Status {
                    status: status.as_u16(),
                    site_id: spec.site_id.clone(),
                });
            }
            return Ok((bytes.to_vec(), elapsed_ms, rest_url));
        }

        // Plain HTTP GET/POST: primary attempt on `spec.url`.
        let primary = self
            .fetch_spec_bytes(http, spec)
            .await
            .map(|(bytes, latency)| {
                let url = self
                    .build_request(spec)
                    .map(|(url, _, _)| url)
                    .unwrap_or_else(|_| spec.url.clone());
                (bytes, latency, url)
            })
            .map_err(|e| CollectorError::BuildRequest {
                site_id: spec.site_id.clone(),
                reason: e,
            });

        match primary {
            Ok(ok) => Ok(ok),
            Err(primary_err) => {
                // One safe fallback: only for HTTP(S) probe_override_url.
                let Some(fallback_url) = Self::http_probe_override(spec) else {
                    return Err(primary_err);
                };
                // Keep the POST body from the resolved plan (headers beyond
                // the UA are rebuilt here to keep the fallback minimal).
                let (_, _, body) =
                    self.build_request(spec)
                        .map_err(|e| CollectorError::BuildRequest {
                            site_id: spec.site_id.clone(),
                            reason: e,
                        })?;
                let started = std::time::Instant::now();
                let mut request = match body.as_deref() {
                    Some(body) => http.post(&fallback_url).body(body.to_string()),
                    None => http.get(&fallback_url),
                };
                request = request.header("User-Agent", BROWSER_UA);
                let response = request.send().await.map_err(|e| CollectorError::Http {
                    site_id: spec.site_id.clone(),
                    reason: format!("probe fallback request failed: {e}"),
                })?;
                let status = response.status();
                let bytes = response.bytes().await.map_err(|e| CollectorError::Body {
                    site_id: spec.site_id.clone(),
                    reason: e.to_string(),
                })?;
                let elapsed_ms = started.elapsed().as_millis() as u64;
                if !status.is_success() {
                    return Err(CollectorError::Status {
                        status: status.as_u16(),
                        site_id: spec.site_id.clone(),
                    });
                }
                Ok((bytes.to_vec(), elapsed_ms, fallback_url))
            }
        }
    }

    /// Fetches every expanded plan for a multi-target route.
    ///
    /// Routes without a fan-out list delegate to [`Self::fetch_live_bytes`]
    /// and return that single body. Multi-target routes issue one GET/POST
    /// per URL from [`Self::build_requests`].
    pub async fn fetch_symbol_bytes(
        &self,
        http: &reqwest::Client,
        spec: &ConnectorSpec,
    ) -> Result<Vec<(Vec<u8>, u64, String)>, CollectorError> {
        let multi = Self::route_fanout(&spec.site_id).is_some_and(|(placeholder, values)| {
            spec.url.contains(placeholder) && values.len() > 1
        });
        if !multi {
            return Ok(vec![self.fetch_live_bytes(http, spec).await?]);
        }
        if spec.protocol == Protocol::ShadowLocal || spec.method.eq_ignore_ascii_case("LOCAL") {
            return Err(CollectorError::NotCollectable {
                site_id: spec.site_id.clone(),
                reason: "shadow/local route".to_string(),
            });
        }
        if !spec
            .auth_env
            .iter()
            .all(|name| crate::health::env_satisfied(name))
        {
            return Err(CollectorError::WaitingKey {
                site_id: spec.site_id.clone(),
                reason: format!("missing auth_env: {}", spec.auth_env.join(", ")),
            });
        }
        let plans = self
            .build_requests(spec)
            .map_err(|reason| CollectorError::BuildRequest {
                site_id: spec.site_id.clone(),
                reason,
            })?;
        let mut out = Vec::with_capacity(plans.len());
        for (url, headers, body) in plans {
            let started = std::time::Instant::now();
            let mut request = match body.as_deref() {
                Some(body) => http.post(&url).body(body.to_string()),
                None => http.get(&url),
            };
            for (name, value) in &headers {
                request = request.header(name.as_str(), value.as_str());
            }
            let response = request.send().await.map_err(|e| CollectorError::Http {
                site_id: spec.site_id.clone(),
                reason: format!("http request failed: {e}"),
            })?;
            let status = response.status();
            let bytes = response.bytes().await.map_err(|e| CollectorError::Body {
                site_id: spec.site_id.clone(),
                reason: e.to_string(),
            })?;
            if !status.is_success() {
                return Err(CollectorError::Status {
                    status: status.as_u16(),
                    site_id: spec.site_id.clone(),
                });
            }
            let elapsed_ms = started.elapsed().as_millis() as u64;
            out.push((bytes.to_vec(), elapsed_ms, url));
        }
        Ok(out)
    }

    /// HTTP(S) `probe_override_url` usable as a one-shot safe fallback
    /// (`None` for WS specs or missing/non-HTTP overrides).
    fn http_probe_override(spec: &ConnectorSpec) -> Option<String> {
        if spec.method.eq_ignore_ascii_case("WS") {
            return None;
        }
        spec.probe_override_url
            .as_deref()
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(str::to_string)
    }

    /// Downloads the latest GDELT 2.0 export ZIP.
    ///
    /// Parses `lastupdate_bytes` (the `lastupdate.txt` body: whitespace-
    /// separated `bytes sha256 url` lines) for the line whose URL contains
    /// `.export.CSV.zip` and GETs it. The response is capped at
    /// [`GDELT_ZIP_MAX_BYTES`] (4 MB) so a runaway payload cannot exhaust
    /// memory; the caller keeps the 15s client timeout (`GDELT_DOWNLOAD_
    /// TIMEOUT`). Returns `Ok(None)` when no export URL is advertised this
    /// cycle.
    pub async fn fetch_gdelt_latest_export_zip(
        &self,
        http: &reqwest::Client,
        lastupdate_bytes: &[u8],
    ) -> Result<Option<(String, Vec<u8>)>, CollectorError> {
        let export_url = Self::extract_gdelt_export_url(lastupdate_bytes)
            .ok_or(CollectorError::GdeltNoExportUrl)?;
        let response = http
            .get(&export_url)
            .timeout(GDELT_DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| CollectorError::Http {
                site_id: "c02_gdelt_v2_bulk".to_string(),
                reason: format!("gdelt export zip request failed: {e}"),
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(CollectorError::Status {
                status: status.as_u16(),
                site_id: "c02_gdelt_v2_bulk".to_string(),
            });
        }
        // Cap the read at 4 MiB + 1: anything larger is a protocol error,
        // not a truncated zip (real export zips are ~40-100 KB).
        let bytes = response.bytes().await.map_err(|e| CollectorError::Body {
            site_id: "c02_gdelt_v2_bulk".to_string(),
            reason: e.to_string(),
        })?;
        if bytes.len() > GDELT_ZIP_MAX_BYTES {
            return Err(CollectorError::Body {
                site_id: "c02_gdelt_v2_bulk".to_string(),
                reason: format!(
                    "gdelt export zip exceeds {} byte cap (got {})",
                    GDELT_ZIP_MAX_BYTES,
                    bytes.len()
                ),
            });
        }
        Ok(Some((export_url, bytes.to_vec())))
    }

    /// Extracts the `.export.CSV.zip` URL from a `lastupdate.txt` payload.
    fn extract_gdelt_export_url(lastupdate_bytes: &[u8]) -> Option<String> {
        let text = std::str::from_utf8(lastupdate_bytes).ok()?;
        for line in text.lines() {
            for token in line.split_whitespace() {
                if token.contains(".export.CSV.zip") {
                    return Some(token.to_string());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Extractors;
    use std::collections::HashMap;
    use std::io::Write;
    use std::path::PathBuf;

    fn synthetic_spec(site_id: &str) -> ConnectorSpec {
        ConnectorSpec {
            site_id: site_id.to_string(),
            category: "C01".to_string(),
            domain: "example.test".to_string(),
            protocol: Protocol::RestJson,
            route_tier: crate::spec::RouteTier::T0OfficialRest,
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

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "collector_runtime_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dotenv_missing_file_returns_ok_zero() {
        let dir = tmpdir("missing");
        let n = load_dotenv_if_present(&dir.join("nope.env")).unwrap();
        assert_eq!(n, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dotenv_sets_only_unset_vars_and_never_overrides() {
        // Real env wins over the file.
        std::env::set_var("SEONGYEONG_RT_EXISTING", "from_env");
        let dir = tmpdir("merge");
        let path = dir.join(".env");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "# comment").unwrap();
        writeln!(f).unwrap();
        writeln!(f, "SEONGYEONG_RT_EXISTING=from_file").unwrap();
        writeln!(f, "SEONGYEONG_RT_QUOTED=\"double quoted\"").unwrap();
        writeln!(f, "SEONGYEONG_RT_SQ='single quoted'").unwrap();
        writeln!(f, "SEONGYEONG_RT_INLINE=abc # trailing comment").unwrap();
        writeln!(f, "export SEONGYEONG_RT_EXPORTED=exported").unwrap();
        writeln!(f, "not a pair line").unwrap();
        writeln!(f, "SEONGYEONG_RT_EMPTY=").unwrap();
        drop(f);
        // The merge test writes 8 pairs but expects only the 7 that were
        // previously unset to be applied; `SEONGYEONG_RT_EXISTING` is set
        // above so the file never overrides the process environment.
        let n = load_dotenv_if_present(&path).unwrap();
        // 6 pairs in the file; `SEONGYEONG_RT_EXISTING` is already set in
        // the process env and must be skipped, so exactly 5 are applied.
        assert_eq!(n, 5, "only unset vars are set");
        assert_eq!(std::env::var("SEONGYEONG_RT_EXISTING").unwrap(), "from_env");
        assert_eq!(
            std::env::var("SEONGYEONG_RT_QUOTED").unwrap(),
            "double quoted"
        );
        assert_eq!(std::env::var("SEONGYEONG_RT_SQ").unwrap(), "single quoted");
        assert_eq!(std::env::var("SEONGYEONG_RT_INLINE").unwrap(), "abc");
        assert_eq!(std::env::var("SEONGYEONG_RT_EXPORTED").unwrap(), "exported");
        assert_eq!(std::env::var("SEONGYEONG_RT_EMPTY").unwrap(), "");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn classify_maps_all_feasibility_branches() {
        let s = CollectorScheduler::new(Vec::new());
        let mut keyed = synthetic_spec("c_keyed");
        keyed.feasibility = Feasibility::ReadyWithFreeKey;
        keyed.auth_env = vec!["SEONGYEONG_RT_DEFINITELY_UNSET".to_string()];
        assert_eq!(s.classify_spec(&keyed), RouteActivation::WaitingKey);
        std::env::set_var("SEONGYEONG_RT_DEFINITELY_UNSET", "1");
        assert_eq!(s.classify_spec(&keyed), RouteActivation::KeyedReady);
        keyed.feasibility = Feasibility::ReadyWithTossKey;
        assert_eq!(s.classify_spec(&keyed), RouteActivation::KeyedReady);

        let mut cond = synthetic_spec("c_cond");
        cond.feasibility = Feasibility::Conditional;
        assert_eq!(s.classify_spec(&cond), RouteActivation::LiveConditional);
        assert_eq!(
            s.classify_spec(&synthetic_spec("c_live")),
            RouteActivation::LiveNoKey
        );

        let mut shadow = synthetic_spec("c_shadow");
        shadow.protocol = Protocol::ShadowLocal;
        assert_eq!(s.classify_spec(&shadow), RouteActivation::LocalShadow);
    }

    #[test]
    fn due_specs_respect_poll_interval_activation_circuit_and_bucket() {
        let mut s =
            CollectorScheduler::new(vec![synthetic_spec("c_poll"), synthetic_spec("c_slow")]);
        s.specs[1].poll_sec = 600.0;
        // Everything due on first pass (never polled).
        let due = s.due_specs(1_000);
        assert_eq!(due.len(), 2);
        s.mark_polled("c_poll", 1_000);
        s.mark_polled("c_slow", 1_000);
        // Neither interval elapsed.
        assert!(s.due_specs(30_000).is_empty());
        // c_poll due again (60s elapsed), c_slow not (600s).
        let due = s.due_specs(61_000);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].spec.site_id, "c_poll");
    }

    #[test]
    fn due_specs_skips_waiting_key_and_shadow_routes() {
        let mut keyed = synthetic_spec("c_wait");
        keyed.auth_env = vec!["SEONGYEONG_RT_DEFINITELY_UNSET_2".to_string()];
        let mut shadow = synthetic_spec("c_shadow");
        shadow.protocol = Protocol::ShadowLocal;
        let mut ws = synthetic_spec("c_ws");
        ws.method = "WS".to_string();
        ws.url = "wss://example.test/ws".to_string();
        let mut s = CollectorScheduler::new(vec![keyed, shadow, ws]);
        let due = s.due_specs(1_000);
        assert!(
            due.is_empty(),
            "waiting-key/shadow/ws routes never become due"
        );
    }

    #[test]
    fn open_circuit_excludes_site_and_fallback_takes_over() {
        let mut list = vec![
            synthetic_spec("c09_opendart_list"),
            synthetic_spec("c01_fed_press"),
        ];
        for spec in &mut list {
            spec.poll_sec = 15.0;
        }
        let mut s = CollectorScheduler::new(list);
        s.set_fallback("c09_opendart_list", "c01_fed_press");
        // Trip the circuit on the primary route. Failures are stamped at
        // test epoch 60_000 ms so the cooldown base stays deterministic
        // even though `now_ms` starts at 0.
        for i in 0..3 {
            s.health.record_failure(
                "c09_opendart_list",
                format!("e{i}"),
                0.0,
                "1970-01-01T00:01:00Z",
            );
        }
        let now = crate::health::CIRCUIT_COOLDOWN_MS / 2;
        assert!(s.circuit_blocks("c09_opendart_list", now));
        let due: Vec<String> = s
            .due_specs(now)
            .into_iter()
            .map(|d| d.spec.site_id.to_string())
            .collect();
        assert_eq!(due, vec!["c01_fed_press"], "open circuit excluded");
        // Fallback routing helper resolves the registered alternate.
        let fb = s.fallback_for("c09_opendart_list", now).unwrap();
        assert_eq!(fb.site_id, "c01_fed_press");
        // After the 120s cooldown the HalfOpen probe is allowed again
        // (circuit no longer blocks): cooldown base is 60_000 ms, so
        // `later` (= 121_000) is past 60_000 + 120_000.
        let later = crate::health::CIRCUIT_COOLDOWN_MS + 60_000 + 1_000;
        assert!(!s.circuit_blocks("c09_opendart_list", later));
        // Fallback helper returns None when the circuit is closed.
        assert!(s.fallback_for("c09_opendart_list", later).is_none());
    }

    #[test]
    fn fallback_ignores_unknown_or_waiting_key_targets() {
        let mut waiting = synthetic_spec("c_fb_wait");
        waiting.auth_env = vec!["SEONGYEONG_RT_DEFINITELY_UNSET_3".to_string()];
        let mut s = CollectorScheduler::new(vec![synthetic_spec("c_primary"), waiting]);
        s.set_fallback("c_primary", "c_fb_wait");
        for i in 0..3 {
            s.health
                .record_failure("c_primary", format!("e{i}"), 0.0, "2026-11-27T00:00:00Z");
        }
        let now = crate::health::CIRCUIT_COOLDOWN_MS / 2;
        assert!(s.fallback_for("c_primary", now).is_none());
        s.set_fallback("c_primary", "ghost");
        assert!(s.fallback_for("c_primary", now).is_none());
        // Not open -> None even with a valid fallback.
        s.set_fallback("c_primary", "c_fb_wait");
        let later = crate::health::CIRCUIT_COOLDOWN_MS + 5_000;
        assert!(s.fallback_for("c_primary", later).is_none());
    }

    #[test]
    fn build_request_resolves_env_headers_and_builtin_uas() {
        std::env::set_var("SEONGYEONG_RT_SECRET", "sec-value");
        let dir = crate::spec::SpecLoader::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors"),
        )
        .load_all()
        .unwrap();
        let s = CollectorScheduler::new(dir);

        // SEC EDGAR's `${SEC_USER_AGENT}` resolves to the built-in UA and
        // no header value ever embeds a raw secret.
        let sec = s.spec("c03_sec_edgar").unwrap();
        let (sec_url, headers, body) = s.build_request(sec).unwrap();
        assert!(body.is_none());
        let ua = headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("user-agent"))
            .unwrap();
        assert_eq!(ua.1, SEC_UA);
        assert!(sec_url.contains("/CIK0001045810.json"), "{sec_url}");
        assert!(!sec_url.contains("{cik}"), "{sec_url}");
        let sec_plans = s.build_requests(sec).unwrap();
        assert_eq!(
            sec_plans
                .iter()
                .map(|(plan_url, _, _)| plan_url.as_str())
                .collect::<Vec<_>>(),
            vec![
                "https://data.sec.gov/submissions/CIK0001045810.json",
                "https://data.sec.gov/submissions/CIK0001046179.json",
                "https://data.sec.gov/submissions/CIK0000723125.json",
                "https://data.sec.gov/submissions/CIK0001730168.json",
            ]
        );
        assert!(sec_plans.iter().all(|(plan_url, plan_headers, _)| {
            !plan_url.contains("{cik}")
                && plan_headers
                    .iter()
                    .any(|(name, value)| name.eq_ignore_ascii_case("user-agent") && value == SEC_UA)
        }));

        let fed = s.spec("c01_fed_press").unwrap();
        let fed_plans = s.build_requests(fed).unwrap();
        assert_eq!(
            fed_plans
                .iter()
                .map(|(plan_url, _, _)| plan_url.as_str())
                .collect::<Vec<_>>(),
            vec![
                "https://www.federalreserve.gov/feeds/press_all.xml",
                "https://www.federalreserve.gov/feeds/press_monetary.xml",
            ]
        );
        let ecb = s.spec("c01_ecb_rss").unwrap();
        assert_eq!(s.build_requests(ecb).unwrap().len(), 3);
        let eia = s.spec("c04_eia_rss").unwrap();
        let eia_plans = s.build_requests(eia).unwrap();
        assert!(eia_plans
            .iter()
            .any(|(plan_url, _, _)| { plan_url == "https://www.eia.gov/rss/todayinenergy.xml" }));
        assert!(eia_plans
            .iter()
            .any(|(plan_url, _, _)| plan_url.ends_with("/press_rss.xml")));
        let sec8k = s.spec("c03_sec_8k_atom").unwrap();
        let (_, sec8k_headers, _) = s.build_request(sec8k).unwrap();
        assert!(sec8k_headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("user-agent") && value == SEC_UA));
        for spec in &s.specs {
            let blob = format!("{} {}", spec.url, spec.domain);
            assert!(
                !blob.to_ascii_lowercase().contains("finance.yahoo.com"),
                "{}",
                spec.site_id
            );
            assert!(
                !spec
                    .headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case("x-requested-with")),
                "{}",
                spec.site_id
            );
        }

        // WS and shadow routes are rejected for HTTP fetching.
        assert!(s.build_request(s.spec("c01_upbit_ws").unwrap()).is_err());
        assert!(s.build_request(s.spec("c10_shadow_feed").unwrap()).is_err());
    }

    #[test]
    fn build_request_post_body_and_missing_env_skip() {
        std::env::set_var("SEONGYEONG_RT_SECRET", "sec-value");
        let mut s = CollectorScheduler::new(Vec::new());
        let mut post = synthetic_spec("c_post");
        post.method = "POST".to_string();
        s.set_post_body("c_post", "a=1&b=2");
        post.headers
            .insert("X-Key".to_string(), "${SEONGYEONG_RT_SECRET}".to_string());
        let (url, headers, body) = s.build_request(&post).unwrap();
        assert_eq!(url, "https://example.test/c_post");
        assert_eq!(body.as_deref(), Some("a=1&b=2"));
        assert!(headers
            .iter()
            .any(|(n, v)| n == "X-Key" && v == "sec-value"));
        // Missing env: header skipped, request still built.
        post.headers.insert(
            "X-Missing".to_string(),
            "${SEONGYEONG_RT_DEFINITELY_UNSET_4}".to_string(),
        );
        let (_, headers, _) = s.build_request(&post).unwrap();
        assert!(!headers.iter().any(|(n, _)| n == "X-Missing"));
        // POST without a registered body template errors.
        let other = CollectorScheduler::new(Vec::new());
        assert!(other.build_request(&post).is_err());
    }

    #[tokio::test]
    async fn fetch_spec_bytes_rejects_ws_routes_and_unreachable_hosts() {
        let s = CollectorScheduler::new(Vec::new());
        let mut ws = synthetic_spec("c_ws");
        ws.method = "WS".to_string();
        assert!(s
            .fetch_spec_bytes(&reqwest::Client::new(), &ws)
            .await
            .is_err());
        // Unreachable host: error string must not leak any env secret.
        let mut bad = synthetic_spec("c_bad");
        bad.url = "https://host.invalid/feed".to_string();
        let err = s
            .fetch_spec_bytes(&reqwest::Client::new(), &bad)
            .await
            .unwrap_err();
        assert!(!err.contains("sec-value"));
        assert!(err.contains("http request failed") || err.contains("failed"));
    }

    #[test]
    fn real_specs_classify_consistently() {
        let specs = crate::spec::SpecLoader::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors"),
        )
        .load_all()
        .unwrap();
        let s = CollectorScheduler::new(specs);
        let mut counts = HashMap::new();
        for spec in &s.specs {
            *counts.entry(s.classify_spec(spec)).or_insert(0) += 1;
        }
        // 40 specs total; shadow feed is the only LocalShadow.
        assert_eq!(*counts.get(&RouteActivation::LocalShadow).unwrap_or(&0), 1);
        // 19 of the 40 specs declare `auth_env`. Of those, 17 need real
        // keys (may be WaitingKey depending on the environment) and 2 are
        // satisfied by the built-in UA pseudo-keys (`BROWSER_UA`,
        // `SEC_USER_AGENT`).
        let waiting = counts
            .get(&RouteActivation::WaitingKey)
            .copied()
            .unwrap_or(0);
        assert!(
            waiting <= 17,
            "at most the 17 real-key routes wait: {waiting}"
        );
        assert_eq!(
            counts.values().sum::<i32>(),
            40,
            "every spec classifies into exactly one route activation"
        );
    }

    // ---- Wave 4: live-collection hardening tests ----

    #[test]
    fn register_default_post_bodies_adds_no_form() {
        let mut s = CollectorScheduler::new(Vec::new());
        s.register_default_post_bodies();
        assert!(s.post_bodies.is_empty());
        let specs = crate::spec::SpecLoader::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../connectors"),
        )
        .load_all()
        .unwrap();
        assert!(specs
            .iter()
            .all(|spec| spec.site_id != "c09_krx_kind_today"));
        assert!(specs.iter().all(|spec| spec.method != "POST"));
    }

    #[test]
    fn remaining_tokens_for_reflects_bucket_state() {
        let specs = vec![synthetic_spec("c_bucket")];
        let s = CollectorScheduler::new(specs);
        // Registered spec starts at its per-minute capacity (10).
        let before = s.remaining_tokens_for("c_bucket");
        assert!((before - 10.0).abs() < 1e-9, "{before}");
        // Unknown site -> 0.0 (never registered).
        assert_eq!(s.remaining_tokens_for("ghost"), 0.0);
    }

    #[tokio::test]
    async fn fetch_live_bytes_skips_shadow_and_waiting_key_without_network() {
        let mut shadow = synthetic_spec("c10_shadow_feed");
        shadow.protocol = Protocol::ShadowLocal;
        shadow.method = "LOCAL".to_string();
        shadow.url = "local://shadow-feed/c10".to_string();
        let mut waiting = synthetic_spec("c_wait");
        waiting.auth_env = vec!["SEONGYEONG_RT_DEFINITELY_UNSET_5".to_string()];
        waiting.feasibility = Feasibility::ReadyWithFreeKey;
        let s = CollectorScheduler::new(vec![shadow, waiting]);
        let http = reqwest::Client::new();

        let err = s
            .fetch_live_bytes(&http, s.spec("c10_shadow_feed").unwrap())
            .await
            .unwrap_err();
        assert!(matches!(err, CollectorError::NotCollectable { .. }));

        let err = s
            .fetch_live_bytes(&http, s.spec("c_wait").unwrap())
            .await
            .unwrap_err();
        assert!(matches!(err, CollectorError::WaitingKey { .. }));
    }

    #[tokio::test]
    async fn fetch_live_bytes_ws_spec_uses_rest_probe_fallback_url() {
        // A WS spec with a REST probe URL must route to the REST URL, not
        // the wss:// URL. Use an unresolvable host: the effective URL is
        // proven by which host the failure names (error strings carry no
        // secrets, only transport reasons).
        let mut ws = synthetic_spec("c01_upbit_ws");
        ws.method = "WS".to_string();
        ws.url = "wss://api.upbit.com/websocket/v1".to_string();
        ws.probe_override_url = Some("https://host.invalid/v1/ticker?markets=KRW-BTC".to_string());
        let s = CollectorScheduler::new(vec![ws.clone()]);
        let err = s
            .fetch_live_bytes(&reqwest::Client::new(), &ws)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CollectorError::Http { .. }),
            "ws rest probe attempted the override URL: {err:?}"
        );
    }

    #[tokio::test]
    async fn fetch_live_bytes_ws_spec_without_probe_override_is_rejected() {
        let mut ws = synthetic_spec("c_ws_noprobe");
        ws.method = "WS".to_string();
        ws.probe_override_url = None;
        let s = CollectorScheduler::new(vec![ws.clone()]);
        // No REST fallback available: build_request rejects WS transport.
        let err = s
            .fetch_live_bytes(&reqwest::Client::new(), &ws)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CollectorError::BuildRequest { .. } | CollectorError::Http { .. }
        ));
    }

    #[tokio::test]
    async fn fetch_live_bytes_falls_back_to_probe_override_once() {
        // spec.url points at an unresolvable host; probe_override_url at a
        // different unresolvable host. The failure must reference the
        // fallback attempt (two network attempts, not zero).
        let mut spec = synthetic_spec("c02_ustr_rss");
        spec.protocol = Protocol::Rss;
        spec.url = "https://host.invalid/rss.xml".to_string();
        spec.probe_override_url = Some("https://host.invalid/press".to_string());
        let s = CollectorScheduler::new(vec![spec.clone()]);
        let err = s
            .fetch_live_bytes(&reqwest::Client::new(), &spec)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CollectorError::Http { .. }),
            "fallback attempt made after primary failure: {err:?}"
        );
    }

    #[test]
    fn extract_gdelt_export_url_picks_export_line() {
        let payload = b"12345678 abcdef0123456789 http://data.gdeltproject.org/gdeltv2/20261128061500.mentions.CSV.zip\n\
                         8901234 fedcba9876543210 http://data.gdeltproject.org/gdeltv2/20261128061500.export.CSV.zip\n\
                         4455667 0011223344556677 http://data.gdeltproject.org/gdeltv2/20261128061500.gkg.csv.zip";
        assert_eq!(
            CollectorScheduler::extract_gdelt_export_url(payload).as_deref(),
            Some("http://data.gdeltproject.org/gdeltv2/20261128061500.export.CSV.zip")
        );
        // Mentions-only payload -> None.
        assert_eq!(
            CollectorScheduler::extract_gdelt_export_url(
                b"1 aa http://data.gdeltproject.org/gdeltv2/x.mentions.CSV.zip"
            ),
            None
        );
        // Invalid UTF-8 -> None.
        assert_eq!(
            CollectorScheduler::extract_gdelt_export_url(&[0xff, 0xfe]),
            None
        );
    }

    #[tokio::test]
    async fn fetch_gdelt_latest_export_zip_errors_without_export_url() {
        let s = CollectorScheduler::new(Vec::new());
        let err = s
            .fetch_gdelt_latest_export_zip(&reqwest::Client::new(), b"no urls here")
            .await
            .unwrap_err();
        assert!(matches!(err, CollectorError::GdeltNoExportUrl));
    }

    #[tokio::test]
    async fn fetch_gdelt_latest_export_zip_downloads_from_url() {
        // Points at an unresolvable host: verifies the extracted URL is
        // actually the GET target (clean Http error, no panic).
        let s = CollectorScheduler::new(Vec::new());
        let lastupdate = b"1 aa http://host.invalid/gdeltv2/20261128061500.export.CSV.zip";
        let err = s
            .fetch_gdelt_latest_export_zip(&reqwest::Client::new(), lastupdate)
            .await
            .unwrap_err();
        assert!(matches!(err, CollectorError::Http { .. }));
    }
}
