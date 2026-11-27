//! Radial intelligence trading cockpit collector.
//!
//! This crate loads `connectors/*.spec.json` route specs, applies per-source
//! token-bucket rate limits, and fetches unauthenticated public routes
//! (FRED CSV, SSE SCFI JSON, openFDA / ClinicalTrials JSON, RSS/XML feeds),
//! normalizing everything into [`RawItem`]s for the core engine.

pub mod fetcher;
pub mod rate_limit;
pub mod spec;

pub use cockpit_core::db::RawItem;
pub use fetcher::{FetchOutcome, Fetcher, RawItemBuilder};
pub use rate_limit::{RateLimitDecision, RateLimiter, TokenBucket, TokenBucketConfig};
pub use spec::{ConnectorSpec, Extractors, Protocol, SpecError, SpecLoader};
