//! Radial intelligence trading cockpit collector.
//!
//! This crate loads `connectors/*.spec.json` route specs, applies per-source
//! token-bucket rate limits, and fetches unauthenticated public routes
//! (FRED CSV, SSE SCFI JSON, openFDA / ClinicalTrials JSON, RSS/XML feeds),
//! normalizing everything into [`RawItem`]s for the core engine.

pub mod fetcher;
pub mod health;
pub mod rate_limit;
pub mod runtime;
pub mod spec;

pub use cockpit_core::db::RawItem;
pub use fetcher::{FetchOutcome, Fetcher, RawItemBuilder};
pub use health::{
    CircuitState, ConnectorRuntimeHealth, HealthSummary, SiteHealthTracker, CIRCUIT_COOLDOWN_MS,
    CIRCUIT_OPEN_THRESHOLD,
};
pub use rate_limit::{RateLimitDecision, RateLimiter, TokenBucket, TokenBucketConfig};
pub use runtime::{
    load_dotenv_if_present, CollectorError, CollectorScheduler, DueRoute, RouteActivation,
    BROWSER_UA, GDELT_DOWNLOAD_TIMEOUT, GDELT_ZIP_MAX_BYTES, SEC_UA,
};
pub use spec::{ConnectorSpec, Extractors, Protocol, SpecError, SpecLoader};
