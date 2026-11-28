//! Toss Securities adapter for the radial trading cockpit.
//!
//! Market, account, and websocket reads stay read-only: OAuth2 token
//! management with a single shared token lock, read-only REST endpoints,
//! a declarative WebSocket client restricted to `trade:kr:*` /
//! `orderbook:kr:*` topics, a keyless [`shadow::ShadowFeed`] for Phase 1
//! offline runs, and `C10-01`..`C10-10` cell evaluators.
//!
//! The only order surface is [`order::TossOrderClient`], and only after a
//! [`order::ManualOrderConfirmation`]. [`rest::assert_read_only_path`] still
//! rejects order paths on the read-only client. Unattended trading is absent.
//!
//! Design references: `specs/tossinvest/openapi.json`,
//! `specs/tossinvest/asyncapi.json`, `config/toss_rate_limits.json` and
//! `config/ticker_cell_map.json`.

pub mod cells;
pub mod error;
pub mod order;
pub mod public_quotes;
pub mod rate_limit;
pub mod rest;
pub mod shadow;
pub mod token;
pub mod ws;

pub use cells::{C10CellEvaluator, C10Signals};
pub use error::TossError;
pub use order::{
    is_valid_krx_tick, krx_equity_tick_krw, krx_tick_krw, BuyingPowerResponse, DownsideGuardInput,
    InstrumentCheck, ManualOrderConfirmation, ManualOrderDraft, OrderCreateWire, OrderError,
    OrderOperationResponse, OrderResponse, OrderSide, OrderType, PositionGuardInput,
    SellableQuantityResponse, TimeInForce, TossOrderClient, TossOrderReadiness,
    HIGH_VALUE_ORDER_KRW, MAX_ORDER_AMOUNT_KRW,
};
pub use public_quotes::{
    parse_yahoo_chart_quote, yahoo_symbol_for_krx, PublicQuote, PublicQuoteClient,
    PublicQuoteSnapshot,
};
pub use rate_limit::{RateGroup, TossRateLimiter};
pub use rest::TossReadOnlyRestClient;
pub use shadow::{ShadowFeed, ShadowSnapshot};
pub use token::{TokenManager, TossCredentials};
pub use ws::{TossReadOnlyWsClient, WsEvent, WsSubscriptionPlan};
