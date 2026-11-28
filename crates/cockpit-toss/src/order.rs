//! Human-confirmed Toss order client.
//!
//! Market reads stay on [`crate::rest::TossReadOnlyRestClient`]. This module
//! is the only order surface, and every create or cancel requires a fresh
//! [`ManualOrderConfirmation`]. One [`Arc<crate::token::TokenManager>`] is
//! shared with the read-only client so a second token is never issued.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::rate_limit::Backoff429;
use crate::rest::TossReadOnlyRestClient;
use crate::token::TokenManager;

/// Notional at or above this many KRW must set the high-value wire flag.
pub const HIGH_VALUE_ORDER_KRW: u128 = 100_000_000;
/// Hard local cap. Larger notionals are rejected before any socket write.
pub const MAX_ORDER_AMOUNT_KRW: u128 = 3_000_000_000;
/// A confirmation older than this is rejected.
pub const CONFIRMATION_MAX_AGE_MS: i64 = 30_000;
/// A confirmation further in the future than this is rejected.
pub const CONFIRMATION_MAX_FUTURE_SKEW_MS: i64 = 5_000;

const PATH_BUYING_POWER: &str = "/api/v1/buying-power";
const PATH_SELLABLE_QUANTITY: &str = "/api/v1/sellable-quantity";
const PATH_CREATE_ORDER: &str = "/api/v1/orders";
const PATH_CANCEL_ORDER: &str = "/api/v1/orders/";

/// Errors from local checks and from the manual order calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OrderError {
    /// `user_confirmed` was not true.
    #[error("manual confirmation required")]
    ManualConfirmationRequired,
    /// Confirmation time is missing, too old, or too far in the future.
    #[error("confirmation is stale or skewed")]
    StaleConfirmation,
    /// Idempotency key failed `^[a-zA-Z0-9\-_]{1,36}$`.
    #[error("clientOrderId does not match ^[a-zA-Z0-9\\-_]{{1,36}}$")]
    InvalidClientOrderId,
    /// Witness key and draft key differ.
    #[error("witness clientOrderId does not match the draft")]
    ClientOrderIdMismatch,
    /// Symbol is not a 6-character KRX code.
    #[error("symbol is not a 6-character KRX code")]
    InvalidSymbol,
    /// Side was not BUY or SELL.
    #[error("side must be BUY or SELL")]
    InvalidSide,
    /// Order type was not LIMIT, MARKET, 00, or 01.
    #[error("orderType must be LIMIT or MARKET")]
    InvalidOrderType,
    /// Time in force was not DAY.
    #[error("timeInForce must be DAY")]
    InvalidTimeInForce,
    /// Quantity was not a positive integer string.
    #[error("quantity must be a positive integer string")]
    InvalidQuantity,
    /// Limit price missing, market price present, or price not an integer.
    #[error("LIMIT price missing, MARKET price present, or price not an integer string")]
    InvalidPrice,
    /// Limit price is off the KRX tick grid.
    #[error("price {price} is not a multiple of tick {tick}")]
    TickMisaligned { price: u64, tick: u64 },
    /// Notional is at least 100,000,000 KRW and the flag was not acknowledged.
    #[error("notional >= 100000000 KRW requires confirmHighValueOrder")]
    HighValueConfirmationRequired { notional_krw: u128 },
    /// Notional is above 3,000,000,000 KRW.
    #[error("notional exceeds 3000000000 KRW")]
    MaxOrderAmountExceeded { notional_krw: u128 },
    /// A market order has no integer KRW last price.
    #[error("MARKET notional cannot be priced from a read-only quote")]
    MarketNotionalUnknown,
    /// Instrument is not an active domestic common stock or ETF.
    #[error("instrument is not an active KRX common stock")]
    UnsupportedInstrument,
    /// Stock master could not be read.
    #[error("stock master could not be verified")]
    InstrumentUnverified,
    /// Trading halt. Suspended names are not sent.
    #[error("instrument trading is suspended")]
    SuspendedInstrument,
    /// Buy price is through the stop and the human did not acknowledge it.
    #[error("downside shield warning")]
    DownsideShieldWarning { stop_loss_ref: String },
    /// Buy has no usable stop and the human did not acknowledge that.
    #[error("downside shield unchecked")]
    DownsideShieldUnchecked,
    /// Path is outside the four manual routes.
    #[error("path is outside the manual order allow-list: {0}")]
    PathForbidden(String),
    /// Account sequence or credentials are incomplete.
    #[error("toss credentials incomplete")]
    KeysMissing { missing: Vec<String> },
    /// Limit buy notional is above the supplied cash figure.
    #[error("buying power {cash_krw} < notional {notional_krw}")]
    InsufficientBuyingPowerPreflight { cash_krw: u128, notional_krw: u128 },
    /// Sell quantity is above the supplied sellable figure.
    #[error("sellable {sellable} < quantity {quantity}")]
    InsufficientSellableQuantity { sellable: u128, quantity: u128 },
    /// A create or cancel write did not finish. Do not send it again automatically.
    #[error("order POST outcome unknown; do not auto-retry")]
    OrderOutcomeUnknown,
    /// Transport failure on a read.
    #[error("rest transport error: {0}")]
    Transport(String),
    /// Upstream status other than the handled retry cases.
    #[error("rest api error (status {status}): {code}: {message}")]
    Api {
        status: u16,
        code: String,
        message: String,
        data: Option<serde_json::Value>,
    },
    /// `429` after the backoff ladder.
    #[error("rate limited after {retries} retries")]
    RateLimited {
        retries: u32,
        retry_after_secs: Option<u64>,
    },
    /// Response body was not the expected JSON.
    #[error("json decode error: {0}")]
    Json(String),
}

/// Witness that a person confirmed this click. No default and no deserializer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualOrderConfirmation {
    user_confirmed: bool,
    confirmed_at_ms: i64,
    client_order_id: String,
}

impl ManualOrderConfirmation {
    /// Builds a witness. Stores `user_confirmed` only when it is true.
    pub fn try_new(
        user_confirmed: bool,
        confirmed_at_ms: i64,
        client_order_id: impl Into<String>,
        now_ms: i64,
    ) -> Result<Self, OrderError> {
        if !user_confirmed {
            return Err(OrderError::ManualConfirmationRequired);
        }
        let client_order_id = client_order_id.into();
        if !valid_client_order_id(&client_order_id) {
            return Err(OrderError::InvalidClientOrderId);
        }
        check_confirmation_time(confirmed_at_ms, now_ms)?;
        Ok(Self {
            user_confirmed: true,
            confirmed_at_ms,
            client_order_id,
        })
    }

    /// Re-checks the witness against `now_ms` before a socket write.
    pub fn enforce(&self, now_ms: i64) -> Result<(), OrderError> {
        if !self.user_confirmed {
            return Err(OrderError::ManualConfirmationRequired);
        }
        if !valid_client_order_id(&self.client_order_id) {
            return Err(OrderError::InvalidClientOrderId);
        }
        check_confirmation_time(self.confirmed_at_ms, now_ms)
    }

    /// Always true when this value exists.
    pub fn user_confirmed(&self) -> bool {
        self.user_confirmed
    }

    /// Idempotency key stamped by the human click.
    pub fn client_order_id(&self) -> &str {
        &self.client_order_id
    }

    /// Confirmation time in unix milliseconds.
    pub fn confirmed_at_ms(&self) -> i64 {
        self.confirmed_at_ms
    }
}

fn check_confirmation_time(confirmed_at_ms: i64, now_ms: i64) -> Result<(), OrderError> {
    if confirmed_at_ms <= 0 {
        return Err(OrderError::StaleConfirmation);
    }
    if confirmed_at_ms.saturating_sub(now_ms) > CONFIRMATION_MAX_FUTURE_SKEW_MS {
        return Err(OrderError::StaleConfirmation);
    }
    if now_ms.saturating_sub(confirmed_at_ms) > CONFIRMATION_MAX_AGE_MS {
        return Err(OrderError::StaleConfirmation);
    }
    Ok(())
}

fn valid_client_order_id(value: &str) -> bool {
    let len = value.len();
    (1..=36).contains(&len)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Buy or sell. Wire values are `BUY` and `SELL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OrderSide {
    Buy,
    Sell,
}

impl OrderSide {
    /// Parses `BUY` or `SELL`.
    pub fn from_code(code: &str) -> Result<Self, OrderError> {
        match code.trim().to_ascii_uppercase().as_str() {
            "BUY" => Ok(Self::Buy),
            "SELL" => Ok(Self::Sell),
            _ => Err(OrderError::InvalidSide),
        }
    }
}

/// Limit or market. Wire values are `LIMIT` and `MARKET`.
///
/// Legacy KRX codes are accepted by [`OrderType::from_code`]: `00` is limit
/// and `01` is market.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OrderType {
    Limit,
    Market,
}

impl OrderType {
    /// Parses `LIMIT` / `00` or `MARKET` / `01`.
    pub fn from_code(code: &str) -> Result<Self, OrderError> {
        match code.trim().to_ascii_uppercase().as_str() {
            "LIMIT" | "00" => Ok(Self::Limit),
            "MARKET" | "01" => Ok(Self::Market),
            _ => Err(OrderError::InvalidOrderType),
        }
    }
}

/// Day-only time in force. Other values are rejected by [`TimeInForce::from_code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeInForce {
    #[serde(rename = "DAY")]
    Day,
}

impl TimeInForce {
    /// Parses `DAY`.
    pub fn from_code(code: &str) -> Result<Self, OrderError> {
        match code.trim().to_ascii_uppercase().as_str() {
            "DAY" => Ok(Self::Day),
            _ => Err(OrderError::InvalidTimeInForce),
        }
    }
}

/// Create body. Market orders omit `price`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderCreateWire {
    /// Idempotency key.
    pub client_order_id: String,
    /// 6-character KRX symbol.
    pub symbol: String,
    /// Buy or sell.
    pub side: OrderSide,
    /// Limit or market.
    pub order_type: OrderType,
    /// Always `DAY` in this window.
    pub time_in_force: TimeInForce,
    /// Positive integer quantity.
    pub quantity: String,
    /// Limit price. Omitted for market orders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
    /// True only when notional is at least [`HIGH_VALUE_ORDER_KRW`].
    pub confirm_high_value_order: bool,
}

/// Accepted order. The id is an acknowledgement, not a fill.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderResponse {
    /// Server order id.
    pub order_id: String,
    /// Echo of the idempotency key when the server returns one.
    #[serde(default)]
    pub client_order_id: Option<String>,
}

/// Cancel acknowledgement. `order_id` is the cancel record, not the original id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderOperationResponse {
    /// New id for this cancel.
    pub order_id: String,
}

/// Cash buying power for KRW.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuyingPowerResponse {
    /// Requested currency. This window sends `KRW`.
    pub currency: String,
    /// Cash buying power as an integer string.
    pub cash_buying_power: String,
}

/// Sellable share count.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SellableQuantityResponse {
    /// Sellable quantity as an integer string.
    pub sellable_quantity: String,
}

/// Local credential gate. It does not call Toss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TossOrderReadiness {
    /// True only when trading credentials and a positive account sequence exist.
    pub enabled: bool,
    /// True when client id and client secret are both non-empty.
    pub has_trading_scope: bool,
    /// True when `TOSS_ACCOUNT_SEQ` parses as an `i64` greater than zero.
    pub account_bound: bool,
    /// `ready`, or the missing variable names.
    pub reason: String,
}

impl TossOrderReadiness {
    /// Classifies a credential snapshot. `None` means every required value is missing.
    pub fn assess(creds: Option<&crate::token::TossCredentials>) -> Self {
        let (has_id, has_secret, account_bound) = match creds {
            Some(creds) => (
                !creds.client_id.trim().is_empty(),
                !creds.client_secret.trim().is_empty(),
                account_seq_positive(creds.account_seq.as_deref()),
            ),
            None => (false, false, false),
        };
        let has_trading_scope = has_id && has_secret;
        let enabled = has_trading_scope && account_bound;
        let mut missing = Vec::new();
        if !has_id {
            missing.push("TOSS_CLIENT_ID");
        }
        if !has_secret {
            missing.push("TOSS_CLIENT_SECRET");
        }
        if !account_bound {
            missing.push("TOSS_ACCOUNT_SEQ");
        }
        let reason = if missing.is_empty() {
            "ready".to_string()
        } else {
            format!("missing {}", missing.join(", "))
        };
        Self {
            enabled,
            has_trading_scope,
            account_bound,
            reason,
        }
    }

    /// Reads the process environment. Does not call Toss and does not log secrets.
    pub fn from_env() -> Self {
        let creds = crate::token::TossCredentials {
            client_id: std::env::var(crate::token::ENV_CLIENT_ID).unwrap_or_default(),
            client_secret: std::env::var(crate::token::ENV_CLIENT_SECRET).unwrap_or_default(),
            account_seq: std::env::var(crate::token::ENV_ACCOUNT_SEQ).ok(),
        };
        Self::assess(Some(&creds))
    }
}

fn account_seq_positive(raw: Option<&str>) -> bool {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<i64>().ok())
        .is_some_and(|n| n > 0)
}

/// Stock master snapshot used before a manual order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstrumentCheck {
    /// `KRX`, `KOSPI`, `KOSDAQ`, or `KR_ETC`.
    pub market: String,
    /// `EQ` / `STOCK` or `EF` / `ETF`.
    pub security_type: String,
    /// True when KRX trading is halted.
    pub is_suspended: bool,
    /// Listing status. Empty or `ACTIVE` is allowed.
    pub status: Option<String>,
}

/// Downside warning inputs for a buy. Sell is not blocked.
#[derive(Debug, Clone, PartialEq)]
pub struct DownsideGuardInput {
    /// Stored stop. A non-finite or non-positive value counts as missing.
    pub stop_loss_ref: Option<f64>,
    /// Last price used for the stop comparison.
    pub last_price: Option<f64>,
    /// Human acknowledgement for this click only.
    pub downside_acknowledged: bool,
}

/// Optional cash and sellable figures. When absent, the server remains the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionGuardInput {
    /// Cash buying power in KRW.
    pub cash_buying_power_krw: Option<u128>,
    /// Sellable share count.
    pub sellable_quantity: Option<u128>,
}

/// Draft validated locally before `POST /api/v1/orders`.
#[derive(Debug, Clone, PartialEq)]
pub struct ManualOrderDraft {
    /// Must equal the witness key.
    pub client_order_id: String,
    /// 6-character KRX symbol.
    pub symbol: String,
    /// Buy or sell.
    pub side: OrderSide,
    /// Limit or market.
    pub order_type: OrderType,
    /// Day only.
    pub time_in_force: TimeInForce,
    /// Positive integer string.
    pub quantity: String,
    /// Required for limit, omitted for market.
    pub price: Option<String>,
    /// Human saw the notional when it is at least 100,000,000 KRW.
    pub high_value_acknowledged: bool,
    /// Integer KRW last price for a market order.
    pub market_last_price_krw: Option<u64>,
    /// Master check. Missing means the order client must load it, or refuse.
    pub instrument: Option<InstrumentCheck>,
    /// Buy-side stop check. Missing on a buy is refused.
    pub downside: Option<DownsideGuardInput>,
    /// Optional preflight numbers.
    pub position: Option<PositionGuardInput>,
}

/// KRX quote unit in KRW.
///
/// ETFs use 1 KRW below 2,000 and 5 KRW at or above 2,000.
/// Common stocks follow the OpenAPI v1.2.31 ladder, including 100 KRW from
/// 50,000 through 199,999.
pub fn krx_tick_krw(price: u64, is_etf: bool) -> u64 {
    if is_etf {
        if price < 2_000 {
            1
        } else {
            5
        }
    } else if price < 2_000 {
        1
    } else if price < 5_000 {
        5
    } else if price < 20_000 {
        10
    } else if price < 50_000 {
        50
    } else if price < 200_000 {
        100
    } else if price < 500_000 {
        500
    } else {
        1_000
    }
}

/// True when `price` is a positive multiple of [`krx_tick_krw`].
pub fn is_valid_krx_tick(price: u64, is_etf: bool) -> bool {
    if price == 0 {
        return false;
    }
    let tick = krx_tick_krw(price, is_etf);
    tick > 0 && price % tick == 0
}

/// Common-stock tick. `None` when `price` is zero.
pub fn krx_equity_tick_krw(price: u64) -> Option<u64> {
    if price == 0 {
        None
    } else {
        Some(krx_tick_krw(price, false))
    }
}

/// Validates a draft and builds the wire body. Performs no I/O.
pub fn validate_manual_order(
    confirmation: &ManualOrderConfirmation,
    draft: &ManualOrderDraft,
    now_ms: i64,
) -> Result<OrderCreateWire, OrderError> {
    confirmation.enforce(now_ms)?;
    if draft.client_order_id != confirmation.client_order_id() {
        return Err(OrderError::ClientOrderIdMismatch);
    }
    if !valid_symbol(&draft.symbol) {
        return Err(OrderError::InvalidSymbol);
    }
    let _ = TimeInForce::from_code(match draft.time_in_force {
        TimeInForce::Day => "DAY",
    })?;
    let qty = parse_positive_int(&draft.quantity).ok_or(OrderError::InvalidQuantity)?;
    let is_etf = classify_instrument(draft)?;
    let (price_wire, unit_krw) = match draft.order_type {
        OrderType::Limit => {
            let raw = draft.price.as_deref().ok_or(OrderError::InvalidPrice)?;
            let price = parse_positive_int(raw).ok_or(OrderError::InvalidPrice)?;
            let price_u64 = u64::try_from(price).map_err(|_| OrderError::InvalidPrice)?;
            let tick = krx_tick_krw(price_u64, is_etf);
            if !is_valid_krx_tick(price_u64, is_etf) {
                return Err(OrderError::TickMisaligned {
                    price: price_u64,
                    tick,
                });
            }
            (Some(raw.to_string()), price)
        }
        OrderType::Market => {
            if draft.price.is_some() {
                return Err(OrderError::InvalidPrice);
            }
            let last = draft
                .market_last_price_krw
                .filter(|p| *p > 0)
                .ok_or(OrderError::MarketNotionalUnknown)?;
            (None, u128::from(last))
        }
    };
    let notional = qty
        .checked_mul(unit_krw)
        .ok_or(OrderError::MaxOrderAmountExceeded {
            notional_krw: u128::MAX,
        })?;
    let confirm_high_value_order = apply_notional_caps(notional, draft.high_value_acknowledged)?;
    let limit_price = match draft.order_type {
        OrderType::Limit => parse_positive_int(draft.price.as_deref().unwrap_or("0"))
            .and_then(|p| u64::try_from(p).ok()),
        OrderType::Market => None,
    };
    let observed_last = draft.market_last_price_krw.map(|p| p as f64);
    check_downside(
        draft.side,
        limit_price,
        observed_last,
        draft.downside.as_ref(),
    )?;
    check_position(draft.side, qty, notional, draft.position.as_ref())?;
    Ok(OrderCreateWire {
        client_order_id: draft.client_order_id.clone(),
        symbol: draft.symbol.clone(),
        side: draft.side,
        order_type: draft.order_type,
        time_in_force: TimeInForce::Day,
        quantity: draft.quantity.clone(),
        price: price_wire,
        confirm_high_value_order,
    })
}

fn apply_notional_caps(notional: u128, acknowledged: bool) -> Result<bool, OrderError> {
    if notional > MAX_ORDER_AMOUNT_KRW {
        return Err(OrderError::MaxOrderAmountExceeded {
            notional_krw: notional,
        });
    }
    if notional >= HIGH_VALUE_ORDER_KRW {
        if !acknowledged {
            return Err(OrderError::HighValueConfirmationRequired {
                notional_krw: notional,
            });
        }
        Ok(true)
    } else {
        Ok(false)
    }
}

fn parse_positive_int(raw: &str) -> Option<u128> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 || bytes[0] == b'0' {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    raw.parse().ok()
}

fn valid_symbol(symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    bytes.len() == 6 && bytes.iter().all(u8::is_ascii_alphanumeric)
}

fn classify_instrument(draft: &ManualOrderDraft) -> Result<bool, OrderError> {
    let inst = draft
        .instrument
        .as_ref()
        .ok_or(OrderError::InstrumentUnverified)?;
    if inst.is_suspended {
        return Err(OrderError::SuspendedInstrument);
    }
    if let Some(status) = inst.status.as_deref() {
        if !status.is_empty() && !status.eq_ignore_ascii_case("ACTIVE") {
            return Err(OrderError::UnsupportedInstrument);
        }
    }
    let is_etf = match inst.security_type.trim().to_ascii_uppercase().as_str() {
        "EQ" | "STOCK" => false,
        "EF" | "ETF" => true,
        _ => return Err(OrderError::UnsupportedInstrument),
    };
    let name = cockpit_core::Catalog::default_embedded()
        .lookup_ticker(&draft.symbol)
        .map(|meta| meta.name_ko.clone())
        .unwrap_or_default();
    let eligible =
        cockpit_core::is_kospi_blue_chip_eligible(&cockpit_core::StockEligibilityInput {
            ticker: &draft.symbol,
            name_ko: &name,
            market: &inst.market,
            security_type: &inst.security_type,
            leverage_factor: None,
            is_common_share: None,
            is_spac: false,
            is_suspended: false,
            mine_blocked: false,
        })
        .is_ok();
    if !eligible {
        let sellable = draft
            .position
            .as_ref()
            .and_then(|position| position.sellable_quantity)
            .unwrap_or(0);
        if !(draft.side == OrderSide::Sell && sellable > 0) {
            return Err(OrderError::UnsupportedInstrument);
        }
    }
    Ok(is_etf)
}

fn check_downside(
    side: OrderSide,
    limit_price: Option<u64>,
    observed_last: Option<f64>,
    guard: Option<&DownsideGuardInput>,
) -> Result<(), OrderError> {
    if side != OrderSide::Buy {
        return Ok(());
    }
    let Some(guard) = guard else {
        return Err(OrderError::DownsideShieldUnchecked);
    };
    let Some(stop) = guard.stop_loss_ref.filter(|s| s.is_finite() && *s > 0.0) else {
        return if guard.downside_acknowledged {
            Ok(())
        } else {
            Err(OrderError::DownsideShieldUnchecked)
        };
    };
    let limit_breach = limit_price.map(|p| (p as f64) <= stop).unwrap_or(false);
    let last = guard.last_price.filter(|p| p.is_finite()).or(observed_last);
    let last_breach = last.map(|p| p < stop).unwrap_or(false);
    if (limit_breach || last_breach) && !guard.downside_acknowledged {
        return Err(OrderError::DownsideShieldWarning {
            stop_loss_ref: format!("{stop}"),
        });
    }
    Ok(())
}

fn check_position(
    side: OrderSide,
    qty: u128,
    notional: u128,
    position: Option<&PositionGuardInput>,
) -> Result<(), OrderError> {
    let Some(position) = position else {
        return Ok(());
    };
    match side {
        OrderSide::Buy => {
            if let Some(cash) = position.cash_buying_power_krw {
                if notional > cash {
                    return Err(OrderError::InsufficientBuyingPowerPreflight {
                        cash_krw: cash,
                        notional_krw: notional,
                    });
                }
            }
        }
        OrderSide::Sell => {
            if let Some(sellable) = position.sellable_quantity {
                if qty > sellable {
                    return Err(OrderError::InsufficientSellableQuantity {
                        sellable,
                        quantity: qty,
                    });
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OrderBucket {
    Order,
    OrderInfo,
}

struct OrderRateLimiter {
    windows: HashMap<OrderBucket, Vec<u128>>,
}

impl OrderRateLimiter {
    fn new() -> Self {
        Self {
            windows: HashMap::new(),
        }
    }

    fn capacity(bucket: OrderBucket, now_ms: u128) -> usize {
        match bucket {
            OrderBucket::Order => 7,
            OrderBucket::OrderInfo => order_info_capacity(now_ms),
        }
    }

    fn acquire(&mut self, bucket: OrderBucket, now_ms: u128) -> Result<(), Duration> {
        let capacity = Self::capacity(bucket, now_ms);
        let window = self.windows.entry(bucket).or_default();
        // Keep stamps whose age is strictly under 1000 ms. Subtracting 1000 from
        // `now` first would drop a stamp at 0 while `now` is still inside that second.
        window.retain(|&t| now_ms.saturating_sub(t) < 1_000);
        if window.len() < capacity {
            window.push(now_ms);
            return Ok(());
        }
        let oldest = window.first().copied().unwrap_or(now_ms);
        let wait = oldest.saturating_add(1_000).saturating_sub(now_ms);
        Err(Duration::from_millis(
            u64::try_from(wait.max(1)).unwrap_or(1),
        ))
    }
}

fn order_info_capacity(now_ms: u128) -> usize {
    let day = kst_millis_of_day(now_ms);
    let open = 9 * 3_600_000;
    let end = open + 10 * 60 * 1_000;
    if (open..end).contains(&day) {
        2
    } else {
        4
    }
}

fn kst_millis_of_day(now_ms: u128) -> i64 {
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let kst = now.saturating_add(9 * 3_600_000);
    kst.rem_euclid(86_400_000)
}

fn order_route(method: &str, path: &str) -> Result<OrderBucket, OrderError> {
    if method == "GET" && path == PATH_BUYING_POWER {
        return Ok(OrderBucket::OrderInfo);
    }
    if method == "GET" && path == PATH_SELLABLE_QUANTITY {
        return Ok(OrderBucket::OrderInfo);
    }
    if method == "POST" && path == PATH_CREATE_ORDER {
        return Ok(OrderBucket::Order);
    }
    if method == "POST" && is_cancel_path(path) {
        return Ok(OrderBucket::Order);
    }
    Err(OrderError::PathForbidden(path.to_string()))
}

fn is_cancel_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(PATH_CANCEL_ORDER) else {
        return false;
    };
    let Some((id, tail)) = rest.split_once('/') else {
        return false;
    };
    tail == "cancel" && valid_order_id(id)
}

fn valid_order_id(order_id: &str) -> bool {
    (1..=256).contains(&order_id.len())
        && order_id
            .chars()
            .all(|c| !c.is_whitespace() && c != '/' && c != '?')
}

fn cancel_order_path(order_id: &str) -> Result<String, OrderError> {
    if !valid_order_id(order_id) {
        return Err(OrderError::PathForbidden(PATH_CANCEL_ORDER.to_string()));
    }
    let encoded = encode_path_segment(order_id);
    Ok(format!("{PATH_CANCEL_ORDER}{encoded}/cancel"))
}

fn encode_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Manual order client. Shares `tokens` with the read-only client.
pub struct TossOrderClient {
    base_url: String,
    http: reqwest::Client,
    tokens: Arc<TokenManager>,
    account_seq: i64,
    limiter: Mutex<OrderRateLimiter>,
    reads: Option<TossReadOnlyRestClient>,
}

impl TossOrderClient {
    /// `tokens` must be the same `Arc` the read-only client uses.
    pub fn new(base_url: impl Into<String>, tokens: Arc<TokenManager>, account_seq: i64) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("order http client");
        Self {
            base_url: base_url.into(),
            http,
            tokens,
            account_seq,
            limiter: Mutex::new(OrderRateLimiter::new()),
            reads: None,
        }
    }

    /// Attaches the read-only client used for the stock master and last price.
    ///
    /// That client must already share `self`'s token manager.
    pub fn with_reads(mut self, reads: TossReadOnlyRestClient) -> Self {
        self.reads = Some(reads);
        self
    }

    /// Shared token manager.
    pub fn token_manager(&self) -> Arc<TokenManager> {
        Arc::clone(&self.tokens)
    }

    /// `GET /api/v1/buying-power?currency=KRW`.
    pub async fn get_buying_power(&self) -> Result<BuyingPowerResponse, OrderError> {
        self.dispatch(
            "GET",
            PATH_BUYING_POWER,
            &[("currency", "KRW".to_string())],
            None,
        )
        .await
    }

    /// `GET /api/v1/sellable-quantity?symbol=`.
    pub async fn get_sellable_quantity(
        &self,
        symbol: &str,
    ) -> Result<SellableQuantityResponse, OrderError> {
        if !valid_symbol(symbol) {
            return Err(OrderError::InvalidSymbol);
        }
        self.dispatch(
            "GET",
            PATH_SELLABLE_QUANTITY,
            &[("symbol", symbol.to_string())],
            None,
        )
        .await
    }

    /// Validates `draft` and sends one create. A dropped write is not repeated.
    pub async fn submit_manual_order(
        &self,
        confirmation: &ManualOrderConfirmation,
        draft: &ManualOrderDraft,
        now_ms: i64,
    ) -> Result<OrderResponse, OrderError> {
        confirmation.enforce(now_ms)?;
        if !confirmation.user_confirmed() {
            return Err(OrderError::ManualConfirmationRequired);
        }
        let mut owned = draft.clone();
        if !valid_symbol(&owned.symbol) {
            return Err(OrderError::InvalidSymbol);
        }
        if owned.instrument.is_none() {
            owned.instrument = Some(self.load_instrument(&owned.symbol).await?);
        }
        if owned.order_type == OrderType::Market && owned.market_last_price_krw.is_none() {
            owned.market_last_price_krw = Some(self.load_last_price(&owned.symbol).await?);
        }
        let wire = validate_manual_order(confirmation, &owned, now_ms)?;
        let body = serde_json::to_value(&wire).map_err(|e| OrderError::Json(e.to_string()))?;
        self.dispatch("POST", PATH_CREATE_ORDER, &[], Some(&body))
            .await
    }

    /// Sends one cancel. The body is empty. The witness is an audit key only.
    pub async fn cancel_manual_order(
        &self,
        confirmation: &ManualOrderConfirmation,
        order_id: &str,
        now_ms: i64,
    ) -> Result<OrderOperationResponse, OrderError> {
        confirmation.enforce(now_ms)?;
        if !confirmation.user_confirmed() {
            return Err(OrderError::ManualConfirmationRequired);
        }
        let path = cancel_order_path(order_id)?;
        let body = serde_json::json!({});
        self.dispatch("POST", &path, &[], Some(&body)).await
    }

    async fn load_instrument(&self, symbol: &str) -> Result<InstrumentCheck, OrderError> {
        let Some(reads) = &self.reads else {
            return Err(OrderError::InstrumentUnverified);
        };
        let stocks = reads
            .get_stocks(&[symbol])
            .await
            .map_err(|_| OrderError::InstrumentUnverified)?;
        let info = stocks
            .into_iter()
            .find(|row| row.symbol == symbol)
            .ok_or(OrderError::InstrumentUnverified)?;
        Ok(InstrumentCheck {
            market: info.market.unwrap_or_default(),
            security_type: info.security_type.unwrap_or_default(),
            is_suspended: info
                .korean_market_detail
                .as_ref()
                .is_some_and(|d| d.krx_trading_suspended),
            status: info.status,
        })
    }

    async fn load_last_price(&self, symbol: &str) -> Result<u64, OrderError> {
        let Some(reads) = &self.reads else {
            return Err(OrderError::MarketNotionalUnknown);
        };
        let prices = reads
            .get_prices(&[symbol])
            .await
            .map_err(|_| OrderError::MarketNotionalUnknown)?;
        let raw = prices
            .into_iter()
            .find(|row| row.symbol == symbol)
            .ok_or(OrderError::MarketNotionalUnknown)?;
        parse_krw_integer(&raw.last_price).ok_or(OrderError::MarketNotionalUnknown)
    }

    async fn acquire_bucket(&self, bucket: OrderBucket) {
        loop {
            let now = unix_ms();
            let decision = {
                let mut guard = self.limiter.lock().await;
                guard.acquire(bucket, now)
            };
            match decision {
                Ok(()) => return,
                Err(delay) => tokio::time::sleep(delay).await,
            }
        }
    }

    async fn dispatch<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> Result<T, OrderError> {
        if self.account_seq <= 0 {
            return Err(OrderError::KeysMissing {
                missing: vec!["TOSS_ACCOUNT_SEQ".to_string()],
            });
        }
        let bucket = order_route(method, path)?;
        self.acquire_bucket(bucket).await;
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let mut backoff = Backoff429::default();
        let mut revoked_retried = false;
        let post = method == "POST";
        loop {
            let token = self
                .tokens
                .token()
                .await
                .map_err(|e| OrderError::Transport(e.to_string()))?;
            let sent = self.send_once(&url, method, query, body, &token).await;
            let resp = match sent {
                Ok(resp) => resp,
                Err(_) if post => return Err(OrderError::OrderOutcomeUnknown),
                Err(err) => return Err(err),
            };
            let status = resp.status().as_u16();
            if status == 200 {
                let envelope: ApiEnvelope<T> = resp
                    .json()
                    .await
                    .map_err(|e| OrderError::Json(e.to_string()))?;
                return Ok(envelope.result);
            }
            let retry_after = retry_after_of(&resp);
            let text = resp.text().await.unwrap_or_default();
            let parsed: Option<ErrorEnvelope> = serde_json::from_str(&text).ok();
            let code = parsed
                .as_ref()
                .map(|e| e.error.code.clone())
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            let message = parsed
                .as_ref()
                .map(|e| e.error.message.clone())
                .unwrap_or(text);
            let data = parsed.and_then(|e| e.error.data);
            if status == 401 && code == "token-revoked" && !revoked_retried {
                self.tokens
                    .invalidate_and_refresh()
                    .await
                    .map_err(|e| OrderError::Transport(e.to_string()))?;
                revoked_retried = true;
                continue;
            }
            if status == 429 {
                if !backoff.can_retry() {
                    return Err(OrderError::RateLimited {
                        retries: backoff.attempt(),
                        retry_after_secs: retry_after,
                    });
                }
                let delay = backoff.next_delay(retry_after);
                tokio::time::sleep(delay).await;
                continue;
            }
            return Err(OrderError::Api {
                status,
                code,
                message,
                data,
            });
        }
    }

    async fn send_once(
        &self,
        url: &str,
        method: &str,
        query: &[(&str, String)],
        body: Option<&serde_json::Value>,
        token: &str,
    ) -> Result<reqwest::Response, OrderError> {
        let account = self.account_seq.to_string();
        let empty = serde_json::json!({});
        let builder = if method == "POST" {
            let payload = body.unwrap_or(&empty);
            self.http.post(url).json(payload)
        } else {
            self.http.get(url).query(query)
        };
        builder
            .bearer_auth(token)
            .header("X-Tossinvest-Account", account)
            .send()
            .await
            .map_err(|e| OrderError::Transport(e.to_string()))
    }
}

fn parse_krw_integer(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn retry_after_of(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    result: T,
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    data: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::TossCredentials;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn now() -> i64 {
        1_700_000_000_000
    }

    fn witness(at: i64) -> ManualOrderConfirmation {
        ManualOrderConfirmation::try_new(true, at, "win-20261128093000-0001", now()).unwrap()
    }

    fn equity() -> InstrumentCheck {
        InstrumentCheck {
            market: "KOSPI".into(),
            security_type: "STOCK".into(),
            is_suspended: false,
            status: Some("ACTIVE".into()),
        }
    }

    fn etf() -> InstrumentCheck {
        InstrumentCheck {
            market: "KRX".into(),
            security_type: "EF".into(),
            is_suspended: false,
            status: Some("ACTIVE".into()),
        }
    }

    fn buy_limit(price: &str, qty: &str, instrument: InstrumentCheck) -> ManualOrderDraft {
        ManualOrderDraft {
            client_order_id: "win-20261128093000-0001".into(),
            symbol: "005930".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Day,
            quantity: qty.into(),
            price: Some(price.into()),
            high_value_acknowledged: true,
            market_last_price_krw: None,
            instrument: Some(instrument),
            downside: Some(DownsideGuardInput {
                stop_loss_ref: Some(1.0),
                last_price: Some(1_000_000.0),
                downside_acknowledged: false,
            }),
            position: None,
        }
    }

    #[test]
    fn confirmation_rejects_false_stale_future_and_bad_ids() {
        let err = ManualOrderConfirmation::try_new(false, now(), "win-1", now()).unwrap_err();
        assert_eq!(err, OrderError::ManualConfirmationRequired);
        assert!(ManualOrderConfirmation::try_new(true, now(), "", now()).is_err());
        assert!(ManualOrderConfirmation::try_new(true, now(), "bad id", now()).is_err());
        assert!(ManualOrderConfirmation::try_new(true, now(), "a".repeat(37), now()).is_err());
        assert_eq!(
            ManualOrderConfirmation::try_new(true, 0, "win-1", now()).unwrap_err(),
            OrderError::StaleConfirmation
        );
        assert!(ManualOrderConfirmation::try_new(true, now() - 30_000, "win-1", now()).is_ok());
        assert!(ManualOrderConfirmation::try_new(true, now() - 30_001, "win-1", now()).is_err());
        assert!(ManualOrderConfirmation::try_new(true, now() + 5_000, "win-1", now()).is_ok());
        assert!(ManualOrderConfirmation::try_new(true, now() + 5_001, "win-1", now()).is_err());
        let ok = witness(now());
        assert!(ok.user_confirmed());
        assert_eq!(ok.client_order_id(), "win-20261128093000-0001");
    }

    #[test]
    fn tick_grid_covers_equity_and_etf() {
        let equity_edges = [
            (1, 1),
            (1_999, 1),
            (2_000, 5),
            (4_999, 5),
            (5_000, 10),
            (19_999, 10),
            (20_000, 50),
            (49_999, 50),
            (50_000, 100),
            (150_100, 100),
            (199_999, 100),
            (200_000, 500),
            (499_999, 500),
            (500_000, 1_000),
        ];
        for (price, tick) in equity_edges {
            assert_eq!(krx_tick_krw(price, false), tick, "{price}");
            // A band edge such as 4_999 uses tick 5 but is not itself on the grid.
            assert_eq!(
                is_valid_krx_tick(price, false),
                price % tick == 0,
                "{price}"
            );
        }
        assert_eq!(krx_equity_tick_krw(0), None);
        assert_eq!(krx_equity_tick_krw(150_100), Some(100));
        assert!(!is_valid_krx_tick(0, false));
        assert!(!is_valid_krx_tick(150_150, false));
        assert_eq!(krx_tick_krw(1_999, true), 1);
        assert_eq!(krx_tick_krw(2_000, true), 5);
        assert_eq!(krx_tick_krw(10_000, true), 5);
        assert!(is_valid_krx_tick(10_005, true));
        assert!(!is_valid_krx_tick(10_005, false));
        assert_eq!(OrderType::from_code("00").unwrap(), OrderType::Limit);
        assert_eq!(OrderType::from_code("01").unwrap(), OrderType::Market);
        assert!(OrderType::from_code("03").is_err());
    }

    #[test]
    fn limit_wire_forces_high_value_flag_and_rejects_bad_prices() {
        let confirmation = witness(now());
        let mut draft = buy_limit("70000", "10", equity());
        draft.high_value_acknowledged = true;
        let wire = validate_manual_order(&confirmation, &draft, now()).unwrap();
        let json = serde_json::to_value(&wire).unwrap();
        assert_eq!(json["confirmHighValueOrder"], false);
        assert_eq!(json["orderType"], "LIMIT");
        assert_eq!(json["timeInForce"], "DAY");
        assert_eq!(json["price"], "70000");
        assert_eq!(json["symbol"], "005930");

        let mut off = buy_limit("150150", "1", equity());
        let err = validate_manual_order(&confirmation, &off, now()).unwrap_err();
        assert_eq!(
            err,
            OrderError::TickMisaligned {
                price: 150_150,
                tick: 100
            }
        );
        off.price = Some("150100".into());
        assert!(validate_manual_order(&confirmation, &off, now()).is_ok());

        let mut high = buy_limit("10000000", "10", equity());
        high.high_value_acknowledged = false;
        assert!(matches!(
            validate_manual_order(&confirmation, &high, now()),
            Err(OrderError::HighValueConfirmationRequired {
                notional_krw: 100_000_000
            })
        ));
        high.high_value_acknowledged = true;
        let wire = validate_manual_order(&confirmation, &high, now()).unwrap();
        assert!(wire.confirm_high_value_order);

        let huge = buy_limit("1000000000", "4", equity());
        assert!(matches!(
            validate_manual_order(&confirmation, &huge, now()),
            Err(OrderError::MaxOrderAmountExceeded { .. })
        ));

        let mut market = buy_limit("70000", "1", equity());
        market.order_type = OrderType::Market;
        market.price = Some("70000".into());
        assert_eq!(
            validate_manual_order(&confirmation, &market, now()).unwrap_err(),
            OrderError::InvalidPrice
        );
        market.price = None;
        market.market_last_price_krw = None;
        assert_eq!(
            validate_manual_order(&confirmation, &market, now()).unwrap_err(),
            OrderError::MarketNotionalUnknown
        );
        market.market_last_price_krw = Some(70_000);
        let wire = validate_manual_order(&confirmation, &market, now()).unwrap();
        let json = serde_json::to_value(&wire).unwrap();
        assert!(json.get("price").is_none());
        assert_eq!(json["orderType"], "MARKET");
    }

    #[test]
    fn etf_buy_is_rejected_and_confirmed_holding_sell_uses_etf_tick() {
        let confirmation = witness(now());
        let mut draft = buy_limit("10005", "1", etf());
        draft.symbol = "091160".into();
        assert_eq!(
            validate_manual_order(&confirmation, &draft, now()).unwrap_err(),
            OrderError::UnsupportedInstrument
        );

        draft.side = OrderSide::Sell;
        draft.position = Some(PositionGuardInput {
            cash_buying_power_krw: None,
            sellable_quantity: Some(3),
        });
        assert!(validate_manual_order(&confirmation, &draft, now()).is_ok());

        draft.instrument.as_mut().unwrap().is_suspended = true;
        assert_eq!(
            validate_manual_order(&confirmation, &draft, now()).unwrap_err(),
            OrderError::SuspendedInstrument
        );

        let mut unknown = buy_limit("70000", "1", equity());
        unknown.instrument.as_mut().unwrap().security_type = "REIT".into();
        assert_eq!(
            validate_manual_order(&confirmation, &unknown, now()).unwrap_err(),
            OrderError::UnsupportedInstrument
        );
        unknown.instrument.as_mut().unwrap().security_type = "EQ".into();
        unknown.instrument.as_mut().unwrap().market = "NYSE".into();
        assert_eq!(
            validate_manual_order(&confirmation, &unknown, now()).unwrap_err(),
            OrderError::UnsupportedInstrument
        );
        unknown.symbol = "AAPL".into();
        unknown.instrument.as_mut().unwrap().market = "KOSPI".into();
        assert_eq!(
            validate_manual_order(&confirmation, &unknown, now()).unwrap_err(),
            OrderError::InvalidSymbol
        );
    }

    #[test]
    fn downside_and_position_guards_block_only_the_unsafe_buy() {
        let confirmation = witness(now());
        let mut draft = buy_limit("70000", "10", equity());
        draft.downside = None;
        assert_eq!(
            validate_manual_order(&confirmation, &draft, now()).unwrap_err(),
            OrderError::DownsideShieldUnchecked
        );
        draft.downside = Some(DownsideGuardInput {
            stop_loss_ref: Some(80_000.0),
            last_price: Some(90_000.0),
            downside_acknowledged: false,
        });
        assert!(matches!(
            validate_manual_order(&confirmation, &draft, now()),
            Err(OrderError::DownsideShieldWarning { .. })
        ));
        draft.downside.as_mut().unwrap().downside_acknowledged = true;
        assert!(validate_manual_order(&confirmation, &draft, now()).is_ok());

        draft.side = OrderSide::Sell;
        draft.downside = None;
        draft.position = Some(PositionGuardInput {
            cash_buying_power_krw: None,
            sellable_quantity: Some(9),
        });
        assert!(matches!(
            validate_manual_order(&confirmation, &draft, now()),
            Err(OrderError::InsufficientSellableQuantity { .. })
        ));
        draft.position.as_mut().unwrap().sellable_quantity = Some(10);
        assert!(validate_manual_order(&confirmation, &draft, now()).is_ok());

        draft.side = OrderSide::Buy;
        draft.downside = Some(DownsideGuardInput {
            stop_loss_ref: Some(1.0),
            last_price: None,
            downside_acknowledged: true,
        });
        draft.position = Some(PositionGuardInput {
            cash_buying_power_krw: Some(699_999),
            sellable_quantity: None,
        });
        assert!(matches!(
            validate_manual_order(&confirmation, &draft, now()),
            Err(OrderError::InsufficientBuyingPowerPreflight { .. })
        ));
        draft.position.as_mut().unwrap().cash_buying_power_krw = Some(700_000);
        assert!(validate_manual_order(&confirmation, &draft, now()).is_ok());
    }

    #[test]
    fn allow_list_is_the_four_manual_routes() {
        assert!(order_route("GET", PATH_BUYING_POWER).is_ok());
        assert!(order_route("GET", PATH_SELLABLE_QUANTITY).is_ok());
        assert!(order_route("POST", PATH_CREATE_ORDER).is_ok());
        let cancel = cancel_order_path("abc_DEF-1").unwrap();
        assert!(order_route("POST", &cancel).is_ok());
        assert!(cancel.ends_with("/cancel"));
        assert!(order_route("GET", "/api/v1/commissions").is_err());
        assert!(order_route("DELETE", PATH_CREATE_ORDER).is_err());
        assert!(cancel_order_path("a/b").is_err());
        assert!(cancel_order_path("a b").is_err());
        assert!(matches!(
            order_route("POST", "/api/v1/orders/a%2Fb/cancel"),
            Ok(OrderBucket::Order)
        ));
    }

    #[test]
    fn readiness_and_shared_token_arc() {
        let missing = TossOrderReadiness::assess(None);
        assert!(!missing.enabled);
        assert!(!missing.has_trading_scope);
        assert!(!missing.account_bound);
        assert!(missing.reason.contains("TOSS_CLIENT_ID"));

        let creds = TossCredentials {
            client_id: "cid".into(),
            client_secret: "sec".into(),
            account_seq: Some(" 12 ".into()),
        };
        let ready = TossOrderReadiness::assess(Some(&creds));
        assert!(ready.enabled);
        assert!(ready.has_trading_scope);
        assert!(ready.account_bound);
        assert_eq!(ready.reason, "ready");

        let zero = TossCredentials {
            account_seq: Some("0".into()),
            ..creds.clone()
        };
        assert!(!TossOrderReadiness::assess(Some(&zero)).account_bound);

        let rest = TossReadOnlyRestClient::new("http://127.0.0.1:9", creds.clone(), false);
        let shared = rest.token_manager();
        let again = TossReadOnlyRestClient::new_with_tokens(
            "http://127.0.0.1:9",
            Arc::clone(&shared),
            false,
        );
        assert!(Arc::ptr_eq(&shared, &again.token_manager()));
        let order = TossOrderClient::new("http://127.0.0.1:9", rest.token_manager(), 12);
        assert!(Arc::ptr_eq(&shared, &order.token_manager()));
    }

    #[test]
    fn order_buckets_follow_the_soft_floors() {
        let mut limiter = OrderRateLimiter::new();
        for i in 0..7 {
            assert!(limiter.acquire(OrderBucket::Order, 10_000 + i).is_ok());
        }
        assert!(limiter.acquire(OrderBucket::Order, 10_007).is_err());
        assert!(limiter.acquire(OrderBucket::Order, 11_100).is_ok());

        let mut info = OrderRateLimiter::new();
        assert_eq!(order_info_capacity(0), 2);
        assert_eq!(order_info_capacity(10 * 60 * 1_000 - 1), 2);
        assert_eq!(order_info_capacity(10 * 60 * 1_000), 4);
        assert!(info.acquire(OrderBucket::OrderInfo, 0).is_ok());
        assert!(info.acquire(OrderBucket::OrderInfo, 1).is_ok());
        assert!(info.acquire(OrderBucket::OrderInfo, 2).is_err());
        assert!(info.acquire(OrderBucket::OrderInfo, 3_600_000).is_ok());
    }

    struct Hit {
        method: String,
        path: String,
        account: String,
        body: String,
    }

    fn read_hit(stream: std::net::TcpStream) -> std::io::Result<(Hit, std::net::TcpStream)> {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let mut account = String::new();
        let mut content_len = 0usize;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key == "content-length" {
                    content_len = val.parse().unwrap_or(0);
                }
                if key == "x-tossinvest-account" {
                    account = val;
                }
            }
        }
        let mut raw = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut raw)?;
        }
        let body = String::from_utf8_lossy(&raw).to_string();
        let stream = reader.into_inner();
        Ok((
            Hit {
                method,
                path,
                account,
                body,
            },
            stream,
        ))
    }

    fn write_json(mut stream: std::net::TcpStream, status: &str, body: &str) {
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
    }

    #[tokio::test]
    async fn manual_get_and_create_share_headers_and_one_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::Mutex::new(Vec::<Hit>::new()));
        let hits_bg = hits.clone();
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok(stream) = listener.accept() else { break };
                let hits_bg = hits_bg.clone();
                std::thread::spawn(move || {
                    let Ok((hit, stream)) = read_hit(stream.0) else {
                        return;
                    };
                    let path = hit.path.clone();
                    hits_bg.lock().unwrap().push(hit);
                    if path.starts_with("/oauth2/token") {
                        write_json(
                            stream,
                            "200 OK",
                            r#"{"access_token":"tok","expires_in":3600}"#,
                        );
                    } else if path.starts_with("/api/v1/buying-power") {
                        write_json(
                            stream,
                            "200 OK",
                            r#"{"result":{"currency":"KRW","cashBuyingPower":"5000000"}}"#,
                        );
                    } else if path.starts_with("/api/v1/orders") {
                        write_json(
                            stream,
                            "200 OK",
                            r#"{"result":{"orderId":"ord-1","clientOrderId":"win-20261128093000-0001"}}"#,
                        );
                    }
                });
            }
        });

        let creds = TossCredentials {
            client_id: "cid".into(),
            client_secret: "sec".into(),
            account_seq: Some("7".into()),
        };
        let rest = TossReadOnlyRestClient::new(format!("http://{addr}"), creds, false);
        let client = TossOrderClient::new(format!("http://{addr}"), rest.token_manager(), 7);
        let power = client.get_buying_power().await.unwrap();
        assert_eq!(power.cash_buying_power, "5000000");
        let confirmation = witness(now());
        let draft = buy_limit("70000", "10", equity());
        let created = client
            .submit_manual_order(&confirmation, &draft, now())
            .await
            .unwrap();
        assert_eq!(created.order_id, "ord-1");
        let seen = hits.lock().unwrap();
        let orders: Vec<_> = seen
            .iter()
            .filter(|h| h.path.starts_with("/api/v1/orders"))
            .collect();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].method, "POST");
        assert_eq!(orders[0].account, "7");
        let body: serde_json::Value = serde_json::from_str(&orders[0].body).unwrap();
        assert_eq!(body["confirmHighValueOrder"], false);
        assert_eq!(body["clientOrderId"], "win-20261128093000-0001");
        assert!(seen
            .iter()
            .any(|h| h.path.starts_with("/api/v1/buying-power")));
        assert_eq!(
            seen.iter()
                .filter(|h| h.path.starts_with("/oauth2/token"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn dropped_create_is_unknown_and_is_not_sent_twice() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let posts = Arc::new(std::sync::Mutex::new(0u32));
        let posts_bg = posts.clone();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok(stream) = listener.accept() else { break };
                let posts_bg = posts_bg.clone();
                std::thread::spawn(move || {
                    let Ok((hit, stream)) = read_hit(stream.0) else {
                        return;
                    };
                    if hit.path.starts_with("/oauth2/token") {
                        write_json(
                            stream,
                            "200 OK",
                            r#"{"access_token":"tok","expires_in":3600}"#,
                        );
                    } else if hit.method == "POST" && hit.path.starts_with("/api/v1/orders") {
                        *posts_bg.lock().unwrap() += 1;
                        drop(stream);
                    }
                });
            }
        });
        let creds = TossCredentials {
            client_id: "cid".into(),
            client_secret: "sec".into(),
            account_seq: Some("7".into()),
        };
        let rest = TossReadOnlyRestClient::new(format!("http://{addr}"), creds, false);
        let client = TossOrderClient::new(format!("http://{addr}"), rest.token_manager(), 7);
        let confirmation = witness(now());
        let draft = buy_limit("70000", "10", equity());
        let err = client
            .submit_manual_order(&confirmation, &draft, now())
            .await
            .unwrap_err();
        assert_eq!(err, OrderError::OrderOutcomeUnknown);
        assert_eq!(*posts.lock().unwrap(), 1);
    }
}
