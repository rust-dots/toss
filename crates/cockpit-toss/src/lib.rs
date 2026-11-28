//! Toss Securities read-only adapter for the radial trading cockpit.
//!
//! This crate is a **100% read-only** client surface for the Toss Securities
//! Open API: OAuth2 token management with a single-token lock, read-only REST
//! endpoints guarded against order-surface paths, a declarative WebSocket
//! client restricted to `trade:kr:*` / `orderbook:kr:*` topics, a keyless
//! `ShadowFeed` for Phase 1 offline runs, and `C10-01`..`C10-10` cell
//! evaluators that turn market snapshots into [`AttentionInputs`].
//!
//! Zero order surface: no order, conditional-order, buying-power, commission
//! or personal-stream types exist here, and [`rest::assert_read_only_path`]
//! rejects order-like paths at runtime.
//!
//! Design references: `specs/tossinvest/openapi.json`,
//! `specs/tossinvest/asyncapi.json`, `config/toss_rate_limits.json` and
//! `config/ticker_cell_map.json`.

pub mod cells;
pub mod error;
pub mod public_quotes;
pub mod rate_limit;
pub mod rest;
pub mod shadow;
pub mod token;
pub mod ws;

pub use cells::{C10CellEvaluator, C10Signals};
pub use error::TossError;
pub use public_quotes::{
    parse_yahoo_chart_quote, yahoo_symbol_for_krx, PublicQuoteClient, PublicQuoteSnapshot,
};
pub use rate_limit::{RateGroup, TossRateLimiter};
pub use rest::TossReadOnlyRestClient;
pub use shadow::{ShadowFeed, ShadowSnapshot};
pub use token::{TokenManager, TossCredentials};
pub use ws::{TossReadOnlyWsClient, WsEvent, WsSubscriptionPlan};
