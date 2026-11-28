//! Read-only Toss REST client with an order-surface guard.
//!
//! Every request flows through [`assert_read_only_path`], which refuses any
//! order-like path (`orders`, `conditional-orders`, `modify`, `cancel`,
//! `buying-power`, `sellable-quantity`, `commissions`, `transactions`) with
//! [`TossError::OrderSurfaceForbidden`]. Only the 18 read-only market/data
//! endpoints plus 2 optional account reads (when
//! `enable_account_readonly == true`) are exposed.
//!
//! Rate limiting applies the 70% soft limits of
//! [`crate::rate_limit::RateGroup`], honors `Retry-After` on 429 with a
//! `1s -> 2s -> 4s` backoff ladder, and re-issues the token once on
//! `401 token-revoked`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::error::TossError;
use crate::rate_limit::{Backoff429, RateGroup, TossRateLimiter};
use crate::token::TokenManager;

/// Production Toss Open API base URL.
pub const DEFAULT_BASE_URL: &str = "https://openapi.tossinvest.com";

/// Rejects any order-surface path at runtime.
///
/// The check is segment-based so that legitimate market endpoints such as
/// `/api/v1/orderbook` (which contains the substring "order") stay allowed,
/// while `/api/v1/orders`, `/api/v1/conditional-orders`, `/.../modify`,
/// `/.../cancel` and the order-adjacent account endpoints
/// (`buying-power`, `sellable-quantity`, `commissions`, `transactions`)
/// are refused with [`TossError::OrderSurfaceForbidden`].
pub fn assert_read_only_path(path: &str) -> Result<(), TossError> {
    const BANNED_SEGMENTS: &[&str] = &[
        "orders",
        "order",
        "conditional-orders",
        "conditional-order",
        "modify",
        "cancel",
        "buying-power",
        "sellable-quantity",
        "commissions",
        "transactions",
    ];
    for segment in path.split(['/', '?', '&', '=']) {
        let seg = segment.trim().to_ascii_lowercase();
        if seg.is_empty() {
            continue;
        }
        if BANNED_SEGMENTS.contains(&seg.as_str()) {
            return Err(TossError::OrderSurfaceForbidden(path.to_string()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Wire types (camelCase per the Toss OpenAPI spec; decimals arrive as strings)
// ---------------------------------------------------------------------------

/// REST success envelope (`{"result": ...}`).
#[derive(Debug, Clone, Deserialize)]
struct ApiEnvelope<T> {
    result: T,
}

/// REST error envelope (`{"error": {...}}`).
#[derive(Debug, Clone, Deserialize)]
struct ErrorEnvelope {
    error: ApiErrorBody,
}

/// API error body.
#[derive(Debug, Clone, Deserialize)]
struct ApiErrorBody {
    code: String,
    #[serde(default)]
    message: String,
}

/// Realtime price snapshot (`GET /api/v1/prices` item).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossPrice {
    /// Ticker symbol.
    pub symbol: String,
    /// Quote timestamp (ISO 8601), `None` outside market hours.
    pub timestamp: Option<String>,
    /// Last price as a decimal string.
    pub last_price: String,
    /// Currency code (`KRW` / `USD`).
    pub currency: String,
}

/// One orderbook level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TossOrderbookEntry {
    /// Price as a decimal string.
    pub price: String,
    /// Remaining volume as a decimal string.
    pub volume: String,
}

/// Orderbook snapshot (`GET /api/v1/orderbook`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossOrderbook {
    /// Snapshot time, `None` when unknown.
    pub timestamp: Option<String>,
    /// Currency code.
    pub currency: String,
    /// Ask levels (best price first).
    pub asks: Vec<TossOrderbookEntry>,
    /// Bid levels (best price first).
    pub bids: Vec<TossOrderbookEntry>,
}

/// One execution print (`GET /api/v1/trades` item / WS trade message data).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossTrade {
    /// Execution price.
    pub price: String,
    /// Execution volume.
    pub volume: String,
    /// Execution time (ISO 8601).
    pub timestamp: String,
    /// Currency code.
    pub currency: String,
}

/// One candle (`GET /api/v1/candles` item).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossCandle {
    /// Candle timestamp.
    pub timestamp: String,
    /// Open price.
    pub open_price: String,
    /// High price.
    pub high_price: String,
    /// Low price.
    pub low_price: String,
    /// Close price.
    pub close_price: String,
    /// Traded volume.
    pub volume: String,
    /// Currency code.
    pub currency: String,
}

/// Candle page (`GET /api/v1/candles`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossCandlePage {
    /// Candles, newest first.
    pub candles: Vec<TossCandle>,
    /// Cursor for older pages, `None` when exhausted.
    pub next_before: Option<String>,
}

/// Daily price limits (`GET /api/v1/price-limits`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossPriceLimits {
    /// Snapshot time.
    pub timestamp: Option<String>,
    /// Upper limit price.
    pub upper_limit_price: String,
    /// Lower limit price.
    pub lower_limit_price: String,
    /// Currency code.
    pub currency: String,
}

/// Stock master info (`GET /api/v1/stocks` item).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossStockInfo {
    /// Ticker symbol.
    pub symbol: String,
    /// Korean name.
    pub name: String,
    /// ISIN code.
    pub isin_code: Option<String>,
    /// Market (`KRX` / `NXT` / `US` ...).
    pub market: Option<String>,
    /// Listing status (`ACTIVE`, `DELISTED`, `SCHEDULED`).
    pub status: Option<String>,
    /// Instrument kind (`STOCK`, `ETF`, and the window aliases `EQ` / `EF`).
    #[serde(default)]
    pub security_type: Option<String>,
    /// Domestic trading flags. `None` for overseas names.
    #[serde(default)]
    pub korean_market_detail: Option<TossKrMarketDetail>,
}

/// Domestic market flags from `GET /api/v1/stocks` (`koreanMarketDetail`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossKrMarketDetail {
    /// Liquidation trading (delisting procedure).
    pub liquidation_trading: bool,
    /// Whether NXT is supported.
    pub nxt_supported: bool,
    /// KRX trading halt. A halted name must not be ordered.
    pub krx_trading_suspended: bool,
}

/// Investment-caution / warning flag (`GET /api/v1/stocks/{symbol}/warnings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossStockWarning {
    /// Warning kind (e.g. investment caution, VI).
    pub warning_type: String,
    /// Exchange the warning belongs to.
    pub exchange: Option<String>,
    /// Warning start date.
    pub start_date: Option<String>,
    /// Warning end date.
    pub end_date: Option<String>,
}

/// Buy/sell volume triple, all decimal strings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossVolumeTriple {
    /// Buy volume.
    pub buy_volume: String,
    /// Sell volume.
    pub sell_volume: String,
    /// Net buy volume (buy - sell).
    pub net_buy_volume: String,
}

/// One day of investor trading (`GET /api/v1/stocks/{symbol}/investor-trading`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossInvestorTradingRecord {
    /// Trade date.
    pub date: String,
    /// Last update time.
    pub updated_at: Option<String>,
    /// Individual investors.
    pub individual: TossVolumeTriple,
    /// Foreign investors.
    pub foreigner: TossVolumeTriple,
    /// Institutions.
    pub institution: TossVolumeTriple,
}

/// Investor trading page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossInvestorTradingPage {
    /// Cursor for older pages.
    pub next_until: Option<String>,
    /// Records, newest first.
    pub records: Vec<TossInvestorTradingRecord>,
}

/// One day of program trading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossProgramTradeRecord {
    /// Trade date.
    pub date: String,
    /// Arbitrage bucket.
    pub arbitrage: TossVolumeTriple,
    /// Non-arbitrage bucket.
    pub non_arbitrage: TossVolumeTriple,
}

/// Program trading page (`GET /api/v1/stocks/{symbol}/program-trades`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossProgramTradesPage {
    /// Cursor for older pages.
    pub next_until: Option<String>,
    /// Records, newest first.
    pub records: Vec<TossProgramTradeRecord>,
}

/// One day of short selling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossShortSellingRecord {
    /// Trade date.
    pub date: String,
    /// Short-selling volume.
    pub short_selling_volume: String,
    /// Short-selling amount.
    pub short_selling_amount: String,
    /// Volume ratio when published.
    pub short_selling_volume_rate: Option<String>,
}

/// Short selling page (`GET /api/v1/stocks/{symbol}/short-selling`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossShortSellingPage {
    /// Cursor for older pages.
    pub next_until: Option<String>,
    /// Records, newest first.
    pub records: Vec<TossShortSellingRecord>,
}

/// Ranking price block (all optional; shape varies by ranking type).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossRankingPrice {
    /// Last price when present.
    pub last_price: Option<String>,
    /// Change rate when present.
    pub change_rate: Option<String>,
}

/// One ranking row (`GET /api/v1/rankings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossRankingItem {
    /// 1-based rank.
    pub rank: i64,
    /// Ticker symbol.
    pub symbol: String,
    /// Price block.
    pub price: Option<TossRankingPrice>,
    /// Traded volume.
    pub trading_volume: Option<String>,
    /// Traded amount.
    pub trading_amount: Option<String>,
}

/// Ranking page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossRankingPage {
    /// Ranking snapshot time.
    pub ranked_at: Option<String>,
    /// Rows.
    pub rankings: Vec<TossRankingItem>,
}

/// One net-buy ranking row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossNetBuyRankingItem {
    /// 1-based rank.
    pub rank: i64,
    /// Ticker symbol.
    pub symbol: String,
    /// Net buy amount (buy - sell).
    pub net_buy_amount: String,
}

/// Net buy/sell rankings for one investor class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossInvestorNetRanking {
    /// Snapshot time.
    pub ranked_at: Option<String>,
    /// Net buy rows.
    pub net_buy_rankings: Vec<TossNetBuyRankingItem>,
    /// Net sell rows.
    pub net_sell_rankings: Vec<TossNetBuyRankingItem>,
}

/// Investor-class ranking page (`GET /api/v1/rankings/investor-trading`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossInvestorRankingPage {
    /// Foreign investors.
    pub foreigner: Option<TossInvestorNetRanking>,
    /// Institutions.
    pub institution: Option<TossInvestorNetRanking>,
    /// Individuals.
    pub individual: Option<TossInvestorNetRanking>,
}

/// One KR market calendar day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossMarketDay {
    /// Calendar date.
    pub date: String,
}

/// KR market calendar (`GET /api/v1/market-calendar/KR`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossMarketCalendar {
    /// Today's session info.
    pub today: Option<TossMarketDay>,
    /// Previous business day.
    pub previous_business_day: Option<TossMarketDay>,
    /// Next business day.
    pub next_business_day: Option<TossMarketDay>,
}

/// Exchange rate snapshot (`GET /api/v1/exchange-rate`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossExchangeRate {
    /// Base currency.
    pub base_currency: String,
    /// Quote currency.
    pub quote_currency: String,
    /// Rate as a decimal string.
    pub rate: String,
}

/// One sector (`GET /api/v1/sectors`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossSector {
    /// Sector id.
    pub sector_id: String,
    /// Sector name.
    pub name: String,
    /// Hierarchy depth.
    pub depth: Option<i64>,
    /// Parent sector id.
    pub parent_sector_id: Option<String>,
}

/// Sector list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossSectorList {
    /// Sectors.
    pub sectors: Vec<TossSector>,
}

/// One sector ranking row (`GET /api/v1/sectors/rankings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossSectorRankingItem {
    /// 1-based rank.
    pub rank: i64,
    /// Sector id.
    pub sector_id: String,
    /// Sector name.
    pub name: String,
    /// Change rate when published.
    pub change_rate: Option<String>,
    /// Traded amount when published.
    pub trading_amount: Option<String>,
}

/// Sector ranking page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossSectorRankingPage {
    /// Rows.
    pub rankings: Vec<TossSectorRankingItem>,
}

/// Market indicator price (`GET /api/v1/market-indicators/prices` item).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossMarketIndicatorPrice {
    /// Indicator symbol (e.g. `KOSPI`).
    pub symbol: String,
    /// Quote time.
    pub timestamp: Option<String>,
    /// Last price as a decimal string.
    pub last_price: String,
}

/// One account (`GET /api/v1/accounts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossAccount {
    /// Account number.
    pub account_no: Option<String>,
    /// Account sequence used for `X-Tossinvest-Account`.
    pub account_seq: i64,
    /// Account type.
    pub account_type: Option<String>,
}

/// One holding row (`GET /api/v1/holdings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossHoldingsItem {
    /// Ticker symbol.
    pub symbol: String,
    /// Name.
    pub name: String,
    /// Quantity.
    pub quantity: String,
    /// Last price.
    pub last_price: String,
    /// Average purchase price.
    pub average_purchase_price: Option<String>,
    /// Current market value (currency-keyed per the spec).
    pub market_value: Option<serde_json::Value>,
    /// Unrealized profit/loss.
    pub profit_loss: Option<serde_json::Value>,
}

/// Holdings overview (`GET /api/v1/holdings`).
///
/// Money fields accept the mock flat strings and the v1.2.31 nested objects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TossHoldingsOverview {
    /// Total purchase amount.
    pub total_purchase_amount: Option<serde_json::Value>,
    /// Total market value.
    pub market_value: Option<serde_json::Value>,
    /// Total unrealized profit/loss.
    pub profit_loss: Option<serde_json::Value>,
    /// Daily profit/loss.
    pub daily_profit_loss: Option<serde_json::Value>,
    /// Holding rows.
    pub items: Vec<TossHoldingsItem>,
}

impl TossHoldingsOverview {
    /// KRW market value from a string, number, `{krw}`, or `{amount:{krw}}`.
    pub fn market_value_krw(&self) -> Option<i64> {
        extract_krw_amount(self.market_value.as_ref())
    }

    /// KRW profit/loss amount.
    pub fn profit_loss_krw(&self) -> Option<i64> {
        extract_krw_amount(self.profit_loss.as_ref())
    }

    /// Return rate in percent, one decimal. Official `rate` is a ratio.
    pub fn return_rate_pct(&self) -> Option<f64> {
        let rate = self
            .profit_loss
            .as_ref()
            .and_then(|value| value.get("rate"))
            .and_then(serde_json::Value::as_f64)?;
        Some((rate * 1000.0).round() / 10.0)
    }
}

impl TossHoldingsItem {
    /// KRW market value of one holding.
    pub fn market_value_krw(&self) -> Option<i64> {
        extract_krw_amount(self.market_value.as_ref())
    }

    /// KRW profit/loss of one holding.
    pub fn profit_loss_krw(&self) -> Option<i64> {
        extract_krw_amount(self.profit_loss.as_ref())
    }
}

fn extract_krw_amount(value: Option<&serde_json::Value>) -> Option<i64> {
    let value = value?;
    match value {
        serde_json::Value::String(text) => parse_krw_text(text),
        serde_json::Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|n| n.round() as i64)),
        serde_json::Value::Object(_) => value
            .get("krw")
            .and_then(serde_json::Value::as_i64)
            .or_else(|| {
                value
                    .get("krw")
                    .and_then(|v| v.as_str())
                    .and_then(parse_krw_text)
            })
            .or_else(|| extract_krw_amount(value.get("amount"))),
        _ => None,
    }
}

fn parse_krw_text(text: &str) -> Option<i64> {
    let trimmed = text.trim().replace(',', "");
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .parse::<i64>()
        .ok()
        .or_else(|| trimmed.parse::<f64>().ok().map(|n| n.round() as i64))
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Read-only Toss REST client.
///
/// Cloning is cheap via `Arc`: all state (token manager, limiter) is shared.
#[derive(Clone)]
pub struct TossReadOnlyRestClient {
    inner: Arc<RestInner>,
}

struct RestInner {
    base_url: String,
    http: Client,
    tokens: Arc<TokenManager>,
    limiter: Mutex<TossRateLimiter>,
    enable_account_readonly: bool,
    account_seq: Option<String>,
}

impl TossReadOnlyRestClient {
    /// Builds a read-only client.
    ///
    /// * `base_url` — production default [`DEFAULT_BASE_URL`]; inject a local
    ///   mock HTTP URL in tests.
    /// * `creds` — OAuth2 client credentials.
    /// * `enable_account_readonly` — when `false`, `get_accounts` /
    ///   `get_holdings` refuse to run.
    pub fn new(
        base_url: impl Into<String>,
        creds: crate::token::TossCredentials,
        enable_account_readonly: bool,
    ) -> Self {
        Self::with_account_access(base_url, creds, None, enable_account_readonly)
    }

    /// Builds a read-only client with an explicit account sequence.
    ///
    /// `account_seq` of `Some(n)` with `n > 0` is the holdings header.
    /// `None` uses a positive `creds.account_seq`. `Some(n)` with `n <= 0`
    /// stores no header sequence. `get_accounts` stays bearer-only and still
    /// runs when `enable_account_readonly` is true.
    pub fn with_account_access(
        base_url: impl Into<String>,
        mut creds: crate::token::TossCredentials,
        account_seq: Option<i64>,
        enable_account_readonly: bool,
    ) -> Self {
        let header_seq = match account_seq {
            Some(seq) if seq > 0 => Some(seq.to_string()),
            Some(_) => None,
            None => positive_account_seq(creds.account_seq.as_deref()),
        };
        creds.account_seq = header_seq.clone();
        let base_url = base_url.into();
        let tokens = Arc::new(TokenManager::new(base_url.clone(), creds));
        Self::from_tokens(base_url, tokens, enable_account_readonly, header_seq)
    }

    /// Builds a client that shares an existing token manager.
    ///
    /// The read-only client and [`crate::order::TossOrderClient`] must use
    /// this same `Arc`. A second manager would revoke the first token.
    pub fn new_with_tokens(
        base_url: impl Into<String>,
        tokens: Arc<TokenManager>,
        enable_account_readonly: bool,
    ) -> Self {
        let account_seq = tokens.account_seq();
        Self::from_tokens(
            base_url.into(),
            tokens,
            enable_account_readonly,
            account_seq,
        )
    }

    fn from_tokens(
        base_url: String,
        tokens: Arc<TokenManager>,
        enable_account_readonly: bool,
        account_seq: Option<String>,
    ) -> Self {
        Self {
            inner: Arc::new(RestInner {
                base_url,
                http: Client::new(),
                tokens,
                limiter: Mutex::new(TossRateLimiter::new()),
                enable_account_readonly,
                account_seq,
            }),
        }
    }

    /// Shared token manager. Clone the `Arc`; do not build another manager.
    pub fn token_manager(&self) -> Arc<TokenManager> {
        Arc::clone(&self.inner.tokens)
    }

    /// Whether account-scoped reads are enabled.
    pub fn enable_account_readonly(&self) -> bool {
        self.inner.enable_account_readonly
    }

    /// Runs one GET, applying the read-only guard, soft rate limits, token
    /// refresh on `401 token-revoked`, and 429 backoff.
    async fn get_json<T: DeserializeOwned>(
        &self,
        group: RateGroup,
        path: &str,
        query: &[(&str, String)],
        account_scoped: bool,
    ) -> Result<T, TossError> {
        assert_read_only_path(path)?;
        if account_scoped && !self.inner.enable_account_readonly {
            return Err(TossError::AccountReadonlyDisabled);
        }

        // Soft rate limit: sleep until a slot opens (70% budget).
        loop {
            let decision = {
                let mut limiter = self.inner.limiter.lock().await;
                limiter.acquire(group, now_ms())
            };
            match decision {
                Ok(()) => break,
                Err(delay) => tokio::time::sleep(delay).await,
            }
        }

        let url = format!("{}{}", self.inner.base_url.trim_end_matches('/'), path);
        let mut backoff = Backoff429::default();
        let mut revoked_retried = false;

        loop {
            // Acquire (or reuse) the shared bearer token.
            let token = self.inner.tokens.token().await?;
            let mut req = self.inner.http.get(&url).bearer_auth(token).query(query);
            if account_scoped {
                let seq = self
                    .inner
                    .account_seq
                    .as_deref()
                    .ok_or(TossError::AccountReadonlyDisabled)?;
                req = req.header("X-Tossinvest-Account", seq);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| TossError::Transport(e.to_string()))?;

            let status = resp.status();
            match status.as_u16() {
                200 => {
                    let envelope: ApiEnvelope<T> = resp
                        .json()
                        .await
                        .map_err(|e| TossError::Json(e.to_string()))?;
                    return Ok(envelope.result);
                }
                401 => {
                    let body_text = resp.text().await.unwrap_or_default();
                    let parsed: Option<ErrorEnvelope> = serde_json::from_str(&body_text).ok();
                    let (code, message) = parsed
                        .map(|e| (e.error.code, e.error.message))
                        .unwrap_or_else(|| ("unknown".into(), body_text.clone()));
                    if code == "token-revoked" && !revoked_retried {
                        // Another issuer invalidated our token: re-issue once.
                        self.inner.tokens.invalidate_and_refresh().await?;
                        revoked_retried = true;
                        continue;
                    }
                    return Err(TossError::Api {
                        status: 401,
                        code,
                        message,
                    });
                }
                429 => {
                    if !backoff.can_retry() {
                        return Err(TossError::RateLimited {
                            retries: backoff.attempt(),
                            retry_after_secs: retry_after_header(&resp),
                        });
                    }
                    let delay = backoff.next_delay(retry_after_header(&resp));
                    tokio::time::sleep(delay).await;
                    continue;
                }
                _ => {
                    let body_text = resp.text().await.unwrap_or_default();
                    let parsed: Option<ErrorEnvelope> = serde_json::from_str(&body_text).ok();
                    let (code, message) = parsed
                        .map(|e| (e.error.code, e.error.message))
                        .unwrap_or_else(|| ("unknown".into(), body_text));
                    return Err(TossError::Api {
                        status: status.as_u16(),
                        code,
                        message,
                    });
                }
            }
        }
    }

    /// Test/audit hook: runs the read-only guard + gating path for an
    /// arbitrary path so tests can assert runtime refusal without network.
    #[doc(hidden)]
    pub async fn get_json_public_for_tests(
        &self,
        path: &str,
    ) -> Result<serde_json::Value, TossError> {
        self.get_json(RateGroup::MarketData, path, &[], false).await
    }

    /// `GET /api/v1/prices?symbols=...` — up to 200 comma-joined symbols.
    pub async fn get_prices(&self, symbols: &[&str]) -> Result<Vec<TossPrice>, TossError> {
        let q = symbols.join(",");
        self.get_json(
            RateGroup::MarketData,
            "/api/v1/prices",
            &[("symbols", q)],
            false,
        )
        .await
    }

    /// Read-only multi-ticker quote snapshot: returns `{ticker -> last
    /// price}` for the requested tickers.
    ///
    /// * Empty slices return an empty map **without** any network call.
    /// * Every chunk request flows through [`assert_read_only_path`] on the
    ///   public market-data quote path `/api/v1/market-data/quotes` and the
    ///   70% soft [`RateGroup::MarketData`] limiter, exactly like every
    ///   other read.
    /// * Tickers the server omits are simply absent from the returned map;
    ///   unparseable prices map to `0.0`.
    pub async fn fetch_multi_quotes_readonly(
        &self,
        tickers: &[String],
    ) -> Result<HashMap<String, f64>, TossError> {
        if tickers.is_empty() {
            return Ok(HashMap::new());
        }
        const CHUNK: usize = 50;
        let mut out = HashMap::new();
        for chunk in tickers.chunks(CHUNK) {
            let q = chunk.join(",");
            let quotes: Vec<TossPrice> = self
                .get_json(
                    RateGroup::MarketData,
                    "/api/v1/market-data/quotes",
                    &[("symbols", q)],
                    false,
                )
                .await?;
            for quote in quotes {
                let price = quote.last_price.trim().parse::<f64>().unwrap_or(0.0);
                out.insert(quote.symbol, price);
            }
        }
        Ok(out)
    }

    /// `GET /api/v1/orderbook?symbol=...`
    pub async fn get_orderbook(&self, symbol: &str) -> Result<TossOrderbook, TossError> {
        self.get_json(
            RateGroup::MarketData,
            "/api/v1/orderbook",
            &[("symbol", symbol.to_string())],
            false,
        )
        .await
    }

    /// `GET /api/v1/trades?symbol=...&count=...`
    pub async fn get_trades(
        &self,
        symbol: &str,
        count: Option<u32>,
    ) -> Result<Vec<TossTrade>, TossError> {
        let mut q = vec![("symbol", symbol.to_string())];
        if let Some(c) = count {
            q.push(("count", c.to_string()));
        }
        self.get_json(RateGroup::MarketData, "/api/v1/trades", &q, false)
            .await
    }

    /// `GET /api/v1/candles?symbol=...&interval=1m|1d&...`
    pub async fn get_candles(
        &self,
        symbol: &str,
        interval: &str,
        count: Option<u32>,
        before: Option<&str>,
        adjusted: Option<bool>,
    ) -> Result<TossCandlePage, TossError> {
        let mut q = vec![
            ("symbol", symbol.to_string()),
            ("interval", interval.to_string()),
        ];
        if let Some(c) = count {
            q.push(("count", c.to_string()));
        }
        if let Some(b) = before {
            q.push(("before", b.to_string()));
        }
        if let Some(a) = adjusted {
            q.push(("adjusted", a.to_string()));
        }
        self.get_json(RateGroup::MarketDataChart, "/api/v1/candles", &q, false)
            .await
    }

    /// `GET /api/v1/price-limits?symbol=...`
    pub async fn get_price_limits(&self, symbol: &str) -> Result<TossPriceLimits, TossError> {
        self.get_json(
            RateGroup::MarketData,
            "/api/v1/price-limits",
            &[("symbol", symbol.to_string())],
            false,
        )
        .await
    }

    /// `GET /api/v1/stocks?symbols=...`
    pub async fn get_stocks(&self, symbols: &[&str]) -> Result<Vec<TossStockInfo>, TossError> {
        let q = symbols.join(",");
        self.get_json(RateGroup::Stock, "/api/v1/stocks", &[("symbols", q)], false)
            .await
    }

    /// `GET /api/v1/stocks/{symbol}/warnings`
    pub async fn get_stock_warnings(
        &self,
        symbol: &str,
    ) -> Result<Vec<TossStockWarning>, TossError> {
        let path = format!("/api/v1/stocks/{symbol}/warnings");
        self.get_json(RateGroup::Stock, &path, &[], false).await
    }

    /// `GET /api/v1/stocks/{symbol}/investor-trading?count=...`
    pub async fn get_investor_trading(
        &self,
        symbol: &str,
        count: Option<u32>,
    ) -> Result<TossInvestorTradingPage, TossError> {
        let path = format!("/api/v1/stocks/{symbol}/investor-trading");
        let q = count
            .map(|c| vec![("count", c.to_string())])
            .unwrap_or_default();
        self.get_json(RateGroup::StockTradingTrend, &path, &q, false)
            .await
    }

    /// `GET /api/v1/stocks/{symbol}/program-trades?count=...`
    pub async fn get_program_trades(
        &self,
        symbol: &str,
        count: Option<u32>,
    ) -> Result<TossProgramTradesPage, TossError> {
        let path = format!("/api/v1/stocks/{symbol}/program-trades");
        let q = count
            .map(|c| vec![("count", c.to_string())])
            .unwrap_or_default();
        self.get_json(RateGroup::StockTradingTrend, &path, &q, false)
            .await
    }

    /// `GET /api/v1/stocks/{symbol}/short-selling?count=...`
    pub async fn get_short_selling(
        &self,
        symbol: &str,
        count: Option<u32>,
    ) -> Result<TossShortSellingPage, TossError> {
        let path = format!("/api/v1/stocks/{symbol}/short-selling");
        let q = count
            .map(|c| vec![("count", c.to_string())])
            .unwrap_or_default();
        self.get_json(RateGroup::StockTradingTrend, &path, &q, false)
            .await
    }

    /// `GET /api/v1/rankings?type=...&marketCountry=KR&duration=...`
    pub async fn get_rankings(
        &self,
        ranking_type: &str,
        market_country: &str,
        duration: &str,
        count: Option<u32>,
    ) -> Result<TossRankingPage, TossError> {
        let mut q = vec![
            ("type", ranking_type.to_string()),
            ("marketCountry", market_country.to_string()),
            ("duration", duration.to_string()),
        ];
        if let Some(c) = count {
            q.push(("count", c.to_string()));
        }
        self.get_json(RateGroup::Ranking, "/api/v1/rankings", &q, false)
            .await
    }

    /// `GET /api/v1/rankings/investor-trading?count=...`
    pub async fn get_rankings_investor_trading(
        &self,
        count: Option<u32>,
    ) -> Result<TossInvestorRankingPage, TossError> {
        let q = count
            .map(|c| vec![("count", c.to_string())])
            .unwrap_or_default();
        self.get_json(
            RateGroup::Ranking,
            "/api/v1/rankings/investor-trading",
            &q,
            false,
        )
        .await
    }

    /// `GET /api/v1/market-calendar/KR?date=...`
    pub async fn get_market_calendar_kr(
        &self,
        date: Option<&str>,
    ) -> Result<TossMarketCalendar, TossError> {
        let q = date
            .map(|d| vec![("date", d.to_string())])
            .unwrap_or_default();
        self.get_json(
            RateGroup::MarketInfo,
            "/api/v1/market-calendar/KR",
            &q,
            false,
        )
        .await
    }

    /// `GET /api/v1/exchange-rate?baseCurrency=USD&quoteCurrency=KRW`
    pub async fn get_exchange_rate(&self) -> Result<TossExchangeRate, TossError> {
        self.get_json(
            RateGroup::MarketInfo,
            "/api/v1/exchange-rate",
            &[
                ("baseCurrency", "USD".to_string()),
                ("quoteCurrency", "KRW".to_string()),
            ],
            false,
        )
        .await
    }

    /// `GET /api/v1/sectors`
    pub async fn get_sectors(&self) -> Result<TossSectorList, TossError> {
        self.get_json(RateGroup::Sector, "/api/v1/sectors", &[], false)
            .await
    }

    /// `GET /api/v1/sectors/rankings?type=...&marketCountry=...&duration=...`
    pub async fn get_sector_rankings(
        &self,
        ranking_type: &str,
        market_country: &str,
        duration: &str,
    ) -> Result<TossSectorRankingPage, TossError> {
        self.get_json(
            RateGroup::SectorRanking,
            "/api/v1/sectors/rankings",
            &[
                ("type", ranking_type.to_string()),
                ("marketCountry", market_country.to_string()),
                ("duration", duration.to_string()),
            ],
            false,
        )
        .await
    }

    /// `GET /api/v1/market-indicators/prices?symbols=KOSPI,...`
    pub async fn get_market_indicators_prices(
        &self,
        symbols: &[&str],
    ) -> Result<Vec<TossMarketIndicatorPrice>, TossError> {
        let q = symbols.join(",");
        self.get_json(
            RateGroup::MarketIndicator,
            "/api/v1/market-indicators/prices",
            &[("symbols", q)],
            false,
        )
        .await
    }

    /// `GET /api/v1/accounts` — bearer token only, no account header.
    ///
    /// Still refused when `enable_account_readonly` is false, before any socket.
    pub async fn get_accounts(&self) -> Result<Vec<TossAccount>, TossError> {
        if !self.inner.enable_account_readonly {
            return Err(TossError::AccountReadonlyDisabled);
        }
        self.get_json(RateGroup::Account, "/api/v1/accounts", &[], false)
            .await
    }

    /// `GET /api/v1/holdings` — only when `enable_account_readonly == true`.
    pub async fn get_holdings(
        &self,
        symbol: Option<&str>,
    ) -> Result<TossHoldingsOverview, TossError> {
        let q = symbol
            .map(|s| vec![("symbol", s.to_string())])
            .unwrap_or_default();
        self.get_json(RateGroup::Asset, "/api/v1/holdings", &q, true)
            .await
    }
}

fn positive_account_seq(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    let seq = text.parse::<i64>().ok()?;
    (seq > 0).then(|| seq.to_string())
}

/// Current UNIX time in milliseconds.
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Reads `Retry-After` from a response, when present and numeric.
fn retry_after_header(resp: &reqwest::Response) -> Option<u64> {
    resp.headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_paths_pass() {
        for p in [
            "/api/v1/prices",
            "/api/v1/orderbook",
            "/api/v1/trades",
            "/api/v1/candles",
            "/api/v1/price-limits",
            "/api/v1/stocks",
            "/api/v1/stocks/005930/warnings",
            "/api/v1/stocks/005930/investor-trading",
            "/api/v1/stocks/005930/program-trades",
            "/api/v1/stocks/005930/short-selling",
            "/api/v1/rankings",
            "/api/v1/rankings/investor-trading",
            "/api/v1/market-calendar/KR",
            "/api/v1/exchange-rate",
            "/api/v1/sectors",
            "/api/v1/sectors/rankings",
            "/api/v1/market-indicators/prices",
            "/api/v1/market-data/quotes",
            "/api/v1/accounts",
            "/api/v1/holdings",
        ] {
            assert!(assert_read_only_path(p).is_ok(), "{p} must pass");
        }
    }

    #[test]
    fn order_surface_paths_are_rejected() {
        for p in [
            "/api/v1/orders",
            "/api/v1/orders/123",
            "/api/v1/orders/123/modify",
            "/api/v1/orders/123/cancel",
            "/api/v1/conditional-orders",
            "/api/v1/conditional-orders/5/modify",
            "/api/v1/buying-power",
            "/api/v1/sellable-quantity",
            "/api/v1/commissions",
            "/api/v1/transactions",
            "/api/v1/orders?status=OPEN",
        ] {
            let err = assert_read_only_path(p).expect_err(p);
            assert!(matches!(err, TossError::OrderSurfaceForbidden(_)));
        }
    }
}
