//! Public KRX delayed/realtime quote and 14-day ATR% client (100% read-only).
//!
//! Fetches public chart OHLCV JSON via HTTP GET only, computes 14-trading-day
//! True Range average as a percentage of `last_price`, and maps KRX 6-digit
//! tickers to Yahoo Finance symbols (`.KQ` for KOSDAQ, `.KS` for KOSPI/ETF).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};

use crate::rest::assert_read_only_path;

/// Browser-compatible User-Agent used for read-only public chart GET requests.
const PUBLIC_QUOTE_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Default 14-day ATR% fallback when fewer than 2 daily bars are available.
const DEFAULT_ATR_PCT: f64 = 0.025;
/// Minimum clamped ATR% (1.2%).
const MIN_ATR_PCT: f64 = 0.012;
/// Maximum clamped ATR% (12.0%).
const MAX_ATR_PCT: f64 = 0.12;
/// Maximum concurrent public chart GET requests.
const MAX_CONCURRENT_FETCHES: usize = 6;

/// Public market quote + 14-day ATR% + 3-month OHLCV snapshot for one KRX ticker.
///
/// New fields use [`Default`] on deserialize so older JSON without them still loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicQuoteSnapshot {
    /// 6-digit KRX ticker code (e.g. `"005930"`).
    pub ticker: String,
    /// Resolved Yahoo symbol (e.g. `"005930.KS"`).
    pub yahoo_symbol: String,
    /// Latest traded / regular market price.
    pub last_price: f64,
    /// Previous completed session close. Never the 3-month window start.
    pub prev_close: f64,
    /// Percent change vs `prev_close`: `(last_price - prev_close) / prev_close * 100.0`.
    pub change_pct: f64,
    /// 14-trading-day ATR as a ratio to `last_price`, clamped to `[0.012, 0.12]`.
    pub atr_14_pct: f64,
    /// Latest session cumulative volume.
    pub volume: u64,
    /// Regular market timestamp epoch seconds.
    pub market_time_epoch: i64,

    /// 52-week high (`meta.fiftyTwoWeekHigh`, else the 3-month high).
    #[serde(default)]
    pub fifty_two_week_high: f64,
    /// 52-week low (`meta.fiftyTwoWeekLow`, else the 3-month low).
    #[serde(default)]
    pub fifty_two_week_low: f64,
    /// Highest daily high inside the fetched window (about 3 months).
    #[serde(default)]
    pub high_3mo: f64,
    /// Lowest daily low inside the fetched window (about 3 months).
    #[serde(default)]
    pub low_3mo: f64,
    /// 20-session simple average of valid daily closes.
    #[serde(default)]
    pub sma_20: f64,
    /// 60-session simple average of valid daily closes.
    #[serde(default)]
    pub sma_60: f64,
    /// Highest daily high over the last 20 valid bars, at least `last_price`.
    #[serde(default)]
    pub high_20d: f64,
    /// Lowest daily low over the last 20 valid bars, at most `last_price`.
    #[serde(default)]
    pub low_20d: f64,
    /// Highest daily high over the last 60 valid bars, at least `last_price`.
    #[serde(default)]
    pub high_60d: f64,
    /// Lowest daily low over the last 60 valid bars, at most `last_price`.
    #[serde(default)]
    pub low_60d: f64,
    /// Mean volume of up to 20 completed sessions before the latest bar.
    #[serde(default)]
    pub avg_volume_20d: f64,
    /// Mean volume of up to 60 completed sessions before the latest bar.
    #[serde(default)]
    pub avg_volume_60d: f64,
    /// `volume / avg_volume_20d`, or `0.0` when the baseline is missing.
    #[serde(default)]
    pub volume_ratio_20d: f64,
    /// Valid daily closes in window order, including the latest bar.
    #[serde(default)]
    pub close_history: Vec<f64>,
    /// Highest high among completed bars before the latest one.
    #[serde(default)]
    pub swing_high: f64,
    /// Lowest low among completed bars before the latest one.
    #[serde(default)]
    pub swing_low: f64,
}

/// Alias used by callers that say "public quote" rather than snapshot.
pub type PublicQuote = PublicQuoteSnapshot;

/// Maps a 6-digit KRX ticker to its Yahoo Finance chart symbol.
///
/// Every 6-digit code uses the `.KS` suffix. Legacy aliases stay:
/// `"032350"` -> `"017670.KS"`, `"051630"` -> `"064350.KS"`.
/// `"051900"` is LG생활건강 and stays `"051900.KS"`.
pub fn yahoo_symbol_for_krx(ticker: &str) -> String {
    let t = ticker.trim();
    if t.ends_with(".KS") || t.ends_with(".KQ") {
        return t.to_string();
    }
    match t {
        "032350" => "017670.KS".to_string(),
        "064350" | "051630" => "064350.KS".to_string(),
        _ => format!("{t}.KS"),
    }
}

/// Parses a Yahoo Finance v8 `/v8/finance/chart/{symbol}` JSON body into a
/// [`PublicQuoteSnapshot`] with 14-day ATR% calculation.
pub fn parse_yahoo_chart_quote(
    ticker: &str,
    yahoo_symbol: &str,
    body: &str,
) -> Result<PublicQuoteSnapshot, String> {
    let root: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("invalid chart json: {e}"))?;
    let result0 = root
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| "missing chart.result[0]".to_string())?;
    let meta = result0
        .get("meta")
        .ok_or_else(|| "missing chart.result[0].meta".to_string())?;

    let last_price = meta
        .get("regularMarketPrice")
        .and_then(|v| v.as_f64())
        .filter(|p| p.is_finite() && *p > 0.0)
        .ok_or_else(|| "missing positive meta.regularMarketPrice".to_string())?;

    let quote0 = result0
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.as_array())
        .and_then(|arr| arr.first());
    let valid_closes = positive_f64s(quote0.and_then(|q| q.get("close")));
    let valid_highs = positive_f64s(quote0.and_then(|q| q.get("high")));
    let valid_lows = positive_f64s(quote0.and_then(|q| q.get("low")));
    let valid_pos_vols = positive_volumes(quote0.and_then(|q| q.get("volume")));

    let has_timestamps = result0
        .get("timestamp")
        .and_then(|t| t.as_array())
        .map(|a| a.len() >= 2)
        .unwrap_or(false);
    // `chartPreviousClose` on range=3mo is the close at the start of the
    // window, not yesterday. Prefer the previous completed session.
    let prev_close = meta
        .get("regularMarketPreviousClose")
        .and_then(|v| v.as_f64())
        .filter(|p| p.is_finite() && *p > 0.0)
        .or_else(|| {
            meta.get("previousClose")
                .and_then(|v| v.as_f64())
                .filter(|p| p.is_finite() && *p > 0.0)
        })
        .or_else(|| {
            if has_timestamps && valid_closes.len() >= 2 {
                Some(valid_closes[valid_closes.len() - 2])
            } else {
                None
            }
        })
        .or_else(|| {
            meta.get("chartPreviousClose")
                .and_then(|v| v.as_f64())
                .filter(|p| p.is_finite() && *p > 0.0)
        })
        .unwrap_or(last_price);

    let change_pct = if prev_close > 0.0 {
        (last_price - prev_close) / prev_close * 100.0
    } else {
        0.0
    };

    let market_time_epoch = meta
        .get("regularMarketTime")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            result0
                .get("timestamp")
                .and_then(|ts| ts.as_array())
                .and_then(|arr| arr.iter().rev().find_map(|v| v.as_i64()))
        })
        .unwrap_or(0);

    let meta_vol = meta
        .get("regularMarketVolume")
        .and_then(parse_u64_json)
        .unwrap_or(0);
    let tail_vol = quote0
        .and_then(|q| q.get("volume"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().rev().find_map(parse_u64_json))
        .unwrap_or(0);
    let volume = meta_vol.max(tail_vol);

    let atr_14_pct = compute_atr_14_pct(quote0, last_price);
    let stats = ohlcv_stats(
        meta,
        &valid_highs,
        &valid_lows,
        &valid_closes,
        &valid_pos_vols,
        last_price,
        volume,
    );

    Ok(PublicQuoteSnapshot {
        ticker: ticker.to_string(),
        yahoo_symbol: yahoo_symbol.to_string(),
        last_price,
        prev_close,
        change_pct,
        atr_14_pct,
        volume,
        market_time_epoch,
        fifty_two_week_high: stats.fifty_two_week_high,
        fifty_two_week_low: stats.fifty_two_week_low,
        high_3mo: stats.high_3mo,
        low_3mo: stats.low_3mo,
        sma_20: stats.sma_20,
        sma_60: stats.sma_60,
        high_20d: stats.high_20d,
        low_20d: stats.low_20d,
        high_60d: stats.high_60d,
        low_60d: stats.low_60d,
        avg_volume_20d: stats.avg_volume_20d,
        avg_volume_60d: stats.avg_volume_60d,
        volume_ratio_20d: stats.volume_ratio_20d,
        close_history: stats.close_history,
        swing_high: stats.swing_high,
        swing_low: stats.swing_low,
    })
}

struct OhlcvStats {
    fifty_two_week_high: f64,
    fifty_two_week_low: f64,
    high_3mo: f64,
    low_3mo: f64,
    sma_20: f64,
    sma_60: f64,
    high_20d: f64,
    low_20d: f64,
    high_60d: f64,
    low_60d: f64,
    avg_volume_20d: f64,
    avg_volume_60d: f64,
    volume_ratio_20d: f64,
    close_history: Vec<f64>,
    swing_high: f64,
    swing_low: f64,
}

fn positive_f64s(node: Option<&serde_json::Value>) -> Vec<f64> {
    node.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_f64().filter(|x| x.is_finite() && *x > 0.0))
                .collect()
        })
        .unwrap_or_default()
}

fn positive_volumes(node: Option<&serde_json::Value>) -> Vec<u64> {
    node.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_u64_json)
                .filter(|v| *v > 0)
                .collect()
        })
        .unwrap_or_default()
}

fn mean_of_tail(values: &[f64], window: usize, fallback: f64) -> f64 {
    if values.is_empty() {
        return fallback;
    }
    let slice = &values[values.len().saturating_sub(window)..];
    let mean = slice.iter().sum::<f64>() / (slice.len() as f64);
    if mean.is_finite() && mean > 0.0 {
        mean
    } else {
        fallback
    }
}

fn window_high(values: &[f64], window: usize, last_price: f64) -> f64 {
    values[values.len().saturating_sub(window)..]
        .iter()
        .copied()
        .fold(last_price, f64::max)
}

fn window_low(values: &[f64], window: usize, last_price: f64) -> f64 {
    values[values.len().saturating_sub(window)..]
        .iter()
        .copied()
        .fold(last_price, f64::min)
}

/// Mean of up to `window` positive volumes before the latest positive bar.
///
/// The latest positive bar is treated as the incomplete session so a partial
/// today does not move the baseline. A single positive bar is returned as-is.
fn mean_prior_volume(vols: &[u64], window: usize) -> f64 {
    if vols.len() >= 2 {
        let end = vols.len() - 1;
        let start = end.saturating_sub(window);
        let prior = &vols[start..end];
        if prior.is_empty() {
            return 0.0;
        }
        let sum: u128 = prior.iter().map(|&v| u128::from(v)).sum();
        (sum as f64) / (prior.len() as f64)
    } else if vols.len() == 1 {
        vols[0] as f64
    } else {
        0.0
    }
}

fn completed<T>(items: &[T]) -> &[T] {
    if items.len() >= 2 {
        &items[..items.len() - 1]
    } else {
        items
    }
}

fn ohlcv_stats(
    meta: &serde_json::Value,
    valid_highs: &[f64],
    valid_lows: &[f64],
    valid_closes: &[f64],
    valid_pos_vols: &[u64],
    last_price: f64,
    volume: u64,
) -> OhlcvStats {
    let high_3mo = valid_highs.iter().copied().fold(last_price, f64::max);
    let low_3mo = valid_lows.iter().copied().fold(last_price, f64::min);
    let fifty_two_week_high = meta
        .get("fiftyTwoWeekHigh")
        .and_then(|v| v.as_f64())
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(high_3mo)
        .max(high_3mo)
        .max(last_price);
    let fifty_two_week_low = meta
        .get("fiftyTwoWeekLow")
        .and_then(|v| v.as_f64())
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(low_3mo)
        .min(low_3mo)
        .min(last_price);

    let avg_volume_20d = mean_prior_volume(valid_pos_vols, 20);
    let volume_ratio_20d = if avg_volume_20d.is_finite() && avg_volume_20d > 0.0 {
        let ratio = (volume as f64) / avg_volume_20d;
        if ratio.is_finite() && ratio >= 0.0 {
            ratio
        } else {
            0.0
        }
    } else {
        0.0
    };

    let prior_highs = completed(valid_highs);
    let prior_lows = completed(valid_lows);
    let swing_high = prior_highs
        .iter()
        .copied()
        .reduce(f64::max)
        .unwrap_or(last_price);
    let swing_low = prior_lows
        .iter()
        .copied()
        .reduce(f64::min)
        .unwrap_or(last_price);

    OhlcvStats {
        fifty_two_week_high,
        fifty_two_week_low,
        high_3mo,
        low_3mo,
        sma_20: mean_of_tail(valid_closes, 20, last_price),
        sma_60: mean_of_tail(valid_closes, 60, last_price),
        high_20d: window_high(valid_highs, 20, last_price),
        low_20d: window_low(valid_lows, 20, last_price),
        high_60d: window_high(valid_highs, 60, last_price),
        low_60d: window_low(valid_lows, 60, last_price),
        avg_volume_20d,
        avg_volume_60d: mean_prior_volume(valid_pos_vols, 60),
        volume_ratio_20d,
        close_history: valid_closes.to_vec(),
        swing_high,
        swing_low,
    }
}

fn parse_u64_json(val: &serde_json::Value) -> Option<u64> {
    val.as_u64().or_else(|| {
        val.as_f64()
            .filter(|f| f.is_finite() && *f >= 0.0)
            .map(|f| f.round() as u64)
    })
}

fn compute_atr_14_pct(quote0: Option<&serde_json::Value>, last_price: f64) -> f64 {
    let Some(q) = quote0 else {
        return DEFAULT_ATR_PCT;
    };
    let (Some(highs), Some(lows), Some(closes)) = (
        q.get("high").and_then(|v| v.as_array()),
        q.get("low").and_then(|v| v.as_array()),
        q.get("close").and_then(|v| v.as_array()),
    ) else {
        return DEFAULT_ATR_PCT;
    };

    let len = highs.len().min(lows.len()).min(closes.len());
    let mut bars: Vec<(f64, f64, f64)> = Vec::with_capacity(len);
    for i in 0..len {
        let (Some(h), Some(l), Some(c)) = (
            highs[i].as_f64().filter(|x| x.is_finite() && *x > 0.0),
            lows[i].as_f64().filter(|x| x.is_finite() && *x > 0.0),
            closes[i].as_f64().filter(|x| x.is_finite() && *x > 0.0),
        ) else {
            continue;
        };
        bars.push((h.max(l), h.min(l), c));
    }

    if bars.len() < 2 || last_price <= 0.0 {
        return DEFAULT_ATR_PCT;
    }

    let mut trs = Vec::with_capacity(bars.len() - 1);
    for i in 1..bars.len() {
        let (high, low, _) = bars[i];
        let prev_close = bars[i - 1].2;
        let tr = (high - low)
            .max((high - prev_close).abs())
            .max((low - prev_close).abs());
        trs.push(tr);
    }

    let start = trs.len().saturating_sub(14);
    let window = &trs[start..];
    let atr_14 = window.iter().sum::<f64>() / (window.len() as f64);
    (atr_14 / last_price).clamp(MIN_ATR_PCT, MAX_ATR_PCT)
}

/// Read-only HTTP GET client for public KRX quotes and 14-day ATR%.
#[derive(Debug, Clone)]
pub struct PublicQuoteClient {
    http: reqwest::Client,
    base_url: String,
}

impl Default for PublicQuoteClient {
    fn default() -> Self {
        Self::new()
    }
}

impl PublicQuoteClient {
    /// Live public quotes do not call an unofficial chart host.
    ///
    /// Tests pass an explicit base URL. Production callers get an inert
    /// client until an official quote route is configured.
    pub fn new() -> Self {
        Self::with_base_url("http://127.0.0.1:9")
    }

    /// Creates a client targeting a custom base URL (used for local mock tests).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .user_agent(PUBLIC_QUOTE_USER_AGENT)
            .build()
            .expect("reqwest client build");
        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
        }
    }

    /// Fetches quotes for `tickers` concurrently (max 6 in-flight GETs),
    /// ignoring per-symbol errors so partial results always return.
    pub async fn fetch_quotes(&self, tickers: &[String]) -> HashMap<String, PublicQuoteSnapshot> {
        let mut seen = HashSet::new();
        let unique: Vec<String> = tickers
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty() && seen.insert(t.clone()))
            .collect();

        if unique.is_empty() {
            return HashMap::new();
        }

        let snapshots = stream::iter(unique.into_iter().map(|ticker| {
            let client = self.clone();
            async move { client.fetch_one_readonly(&ticker).await }
        }))
        .buffer_unordered(MAX_CONCURRENT_FETCHES)
        .collect::<Vec<_>>()
        .await;

        let mut out = HashMap::new();
        for snap in snapshots.into_iter().flatten() {
            out.insert(snap.ticker.clone(), snap);
        }
        out
    }

    async fn fetch_one_readonly(&self, ticker: &str) -> Option<PublicQuoteSnapshot> {
        let host = self.base_url.to_ascii_lowercase();
        if host.contains("finance.yahoo.com")
            || host.contains("query1.finance")
            || host.contains("query2.finance")
            || self.base_url == "http://127.0.0.1:9"
        {
            return None;
        }
        let yahoo_symbol = yahoo_symbol_for_krx(ticker);
        let path = format!("/v8/finance/chart/{yahoo_symbol}?range=3mo&interval=1d");
        // Enforce 100% read-only surface before sending any network request.
        assert_read_only_path(&path).ok()?;
        let url = format!("{}{}", self.base_url, path);
        let resp = self.http.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.text().await.ok()?;
        parse_yahoo_chart_quote(ticker, &yahoo_symbol, &body).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn yahoo_symbol_for_krx_maps_legacy_skt_and_kospi() {
        assert_eq!(yahoo_symbol_for_krx("006400"), "006400.KS");
        assert_eq!(yahoo_symbol_for_krx("068270"), "068270.KS");
        assert_eq!(yahoo_symbol_for_krx("259960"), "259960.KS");
        assert_eq!(yahoo_symbol_for_krx("032350"), "017670.KS");
        assert_eq!(yahoo_symbol_for_krx("017670"), "017670.KS");
        assert_eq!(yahoo_symbol_for_krx("005930"), "005930.KS");
        assert_eq!(yahoo_symbol_for_krx("028260"), "028260.KS");
        assert_eq!(yahoo_symbol_for_krx("051900"), "051900.KS");
    }

    #[test]
    fn yahoo_symbol_for_krx_maps_rotem_ls_and_legacy_aliases() {
        assert_eq!(yahoo_symbol_for_krx("064350"), "064350.KS");
        assert_eq!(yahoo_symbol_for_krx("051630"), "064350.KS");
        assert_eq!(yahoo_symbol_for_krx("006260"), "006260.KS");
        assert_eq!(yahoo_symbol_for_krx("051900"), "051900.KS");
    }

    fn build_chart_json(
        regular_price: f64,
        prev_close: f64,
        market_time: i64,
        bars: &[(f64, f64, f64, u64)],
    ) -> String {
        let highs: Vec<f64> = bars.iter().map(|b| b.0).collect();
        let lows: Vec<f64> = bars.iter().map(|b| b.1).collect();
        let closes: Vec<f64> = bars.iter().map(|b| b.2).collect();
        let volumes: Vec<u64> = bars.iter().map(|b| b.3).collect();
        serde_json::json!({
            "chart": {
                "result": [{
                    "meta": {
                        "regularMarketPrice": regular_price,
                        "chartPreviousClose": prev_close,
                        "regularMarketTime": market_time
                    },
                    "indicators": {
                        "quote": [{
                            "high": highs,
                            "low": lows,
                            "close": closes,
                            "volume": volumes
                        }]
                    }
                }],
                "error": null
            }
        })
        .to_string()
    }

    #[test]
    fn parse_yahoo_chart_quote_computes_14d_atr_fallback_and_clamp() {
        // 15 bars => 14 TR values. Each bar has H=102,000 L=99,000 C=100,000 -> TR = 3,000.
        // ATR14 = 3,000, last_price = 100,000 => atr_14_pct = 0.03.
        let bars15: Vec<(f64, f64, f64, u64)> = (0..15)
            .map(|i| (102_000.0, 99_000.0, 100_000.0, 10_000 + i))
            .collect();
        let body = build_chart_json(100_000.0, 98_000.0, 1_764_300_000, &bars15);
        let snap = parse_yahoo_chart_quote("005930", "005930.KS", &body).unwrap();
        assert_eq!(snap.ticker, "005930");
        assert_eq!(snap.yahoo_symbol, "005930.KS");
        assert!((snap.last_price - 100_000.0).abs() < 1e-9);
        assert!((snap.prev_close - 98_000.0).abs() < 1e-9);
        let expected_chg = (100_000.0 - 98_000.0) / 98_000.0 * 100.0;
        assert!((snap.change_pct - expected_chg).abs() < 1e-9);
        assert!((snap.atr_14_pct - 0.03).abs() < 1e-9);
        assert_eq!(snap.volume, 10_014);
        assert_eq!(snap.market_time_epoch, 1_764_300_000);

        // < 2 daily bars => 0.025 fallback.
        let one_bar = build_chart_json(
            50_000.0,
            49_000.0,
            1_764_300_000,
            &[(51_000.0, 49_000.0, 50_000.0, 500)],
        );
        let fallback = parse_yahoo_chart_quote("005930", "005930.KS", &one_bar).unwrap();
        assert!((fallback.atr_14_pct - 0.025).abs() < 1e-9);

        // Tiny TR clamps to 0.012.
        let flat_bars: Vec<(f64, f64, f64, u64)> = (0..5)
            .map(|_| (100_010.0, 100_000.0, 100_005.0, 100))
            .collect();
        let low_body = build_chart_json(100_000.0, 100_000.0, 1_764_300_000, &flat_bars);
        let low = parse_yahoo_chart_quote("005930", "005930.KS", &low_body).unwrap();
        assert!((low.atr_14_pct - 0.012).abs() < 1e-9);

        // Huge TR clamps to 0.12.
        let wild_bars: Vec<(f64, f64, f64, u64)> = (0..5)
            .map(|_| (125_000.0, 95_000.0, 100_000.0, 100))
            .collect();
        let high_body = build_chart_json(100_000.0, 100_000.0, 1_764_300_000, &wild_bars);
        let high = parse_yahoo_chart_quote("005930", "005930.KS", &high_body).unwrap();
        assert!((high.atr_14_pct - 0.12).abs() < 1e-9);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn public_quote_client_fetches_concurrently_and_ignores_symbol_failures() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let methods = Arc::new(Mutex::new(Vec::<String>::new()));
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let methods_bg = methods.clone();
        let paths_bg = paths.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(3) {
                let Ok(stream) = stream else { break };
                let methods_bg = methods_bg.clone();
                let paths_bg = paths_bg.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    methods_bg.lock().unwrap().push(method);
                    paths_bg.lock().unwrap().push(path.clone());
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                    }
                    let (status, body) = if path.contains("005930.KS") {
                        let bars = vec![(73_000.0, 71_000.0, 72_000.0, 1_000_000); 3];
                        (
                            "200 OK",
                            build_chart_json(72_500.0, 72_000.0, 1_764_300_010, &bars),
                        )
                    } else if path.contains("000660.KS") {
                        let bars = vec![(82_000.0, 78_000.0, 80_000.0, 500_000); 3];
                        (
                            "200 OK",
                            build_chart_json(80_000.0, 79_000.0, 1_764_300_020, &bars),
                        )
                    } else {
                        (
                            "500 Internal Server Error",
                            r#"{"error":"boom"}"#.to_string(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = reader.get_mut().write_all(resp.as_bytes());
                    let _ = reader.get_mut().flush();
                });
            }
        });

        let client = PublicQuoteClient::with_base_url(format!("http://{addr}"));
        let tickers = vec![
            "005930".to_string(),
            "000660".to_string(),
            "999999".to_string(),
        ];
        let quotes = client.fetch_quotes(&tickers).await;
        assert_eq!(quotes.len(), 2, "{quotes:?}");
        assert_eq!(quotes["005930"].yahoo_symbol, "005930.KS");
        assert!((quotes["005930"].last_price - 72_500.0).abs() < 1e-9);
        assert_eq!(quotes["000660"].yahoo_symbol, "000660.KS");
        assert!((quotes["000660"].last_price - 80_000.0).abs() < 1e-9);
        assert!(!quotes.contains_key("999999"));
        let seen_methods = methods.lock().unwrap();
        assert_eq!(seen_methods.len(), 3);
        assert!(seen_methods.iter().all(|m| m == "GET"));
        let seen_paths = paths.lock().unwrap();
        assert!(seen_paths
            .iter()
            .all(|p| p.contains("range=3mo&interval=1d")));
    }

    fn chart_with_meta(
        meta_extra: serde_json::Value,
        bars: &[(f64, f64, f64, u64)],
        timestamps: Option<Vec<i64>>,
    ) -> String {
        let highs: Vec<f64> = bars.iter().map(|b| b.0).collect();
        let lows: Vec<f64> = bars.iter().map(|b| b.1).collect();
        let closes: Vec<f64> = bars.iter().map(|b| b.2).collect();
        let volumes: Vec<u64> = bars.iter().map(|b| b.3).collect();
        let mut meta = serde_json::json!({
            "regularMarketPrice": bars.last().map(|b| b.2).unwrap_or(1.0),
        });
        if let Some(obj) = meta_extra.as_object() {
            for (k, v) in obj {
                meta[k] = v.clone();
            }
        }
        let mut result = serde_json::json!({
            "meta": meta,
            "indicators": {
                "quote": [{
                    "high": highs,
                    "low": lows,
                    "close": closes,
                    "volume": volumes
                }]
            }
        });
        if let Some(ts) = timestamps {
            result["timestamp"] = serde_json::json!(ts);
        }
        serde_json::json!({ "chart": { "result": [result], "error": null } }).to_string()
    }

    #[test]
    fn three_month_bars_do_not_use_chart_previous_close_as_yesterday() {
        let bars = [
            (101.0, 99.0, 100.0, 1_000),
            (111.0, 109.0, 110.0, 1_000),
            (121.0, 119.0, 120.0, 1_000),
            (131.0, 129.0, 130.0, 1_000),
        ];
        let body = chart_with_meta(
            serde_json::json!({
                "regularMarketPrice": 130.0,
                "chartPreviousClose": 50.0
            }),
            &bars,
            Some(vec![1, 2, 3, 4]),
        );
        let snap = parse_yahoo_chart_quote("005930", "005930.KS", &body).unwrap();
        assert!((snap.prev_close - 120.0).abs() < 1e-9);
        let expected = (130.0 - 120.0) / 120.0 * 100.0;
        assert!((snap.change_pct - expected).abs() < 1e-9);
        assert_eq!(snap.close_history, vec![100.0, 110.0, 120.0, 130.0]);
    }

    #[test]
    fn regular_market_previous_close_beats_bar_and_chart_previous_close() {
        let bars = [(10.0, 8.0, 9.0, 100), (12.0, 9.0, 11.0, 100)];
        let body = chart_with_meta(
            serde_json::json!({
                "regularMarketPrice": 11.0,
                "regularMarketPreviousClose": 10.5,
                "previousClose": 10.25,
                "chartPreviousClose": 4.0
            }),
            &bars,
            Some(vec![10, 20]),
        );
        let snap = parse_yahoo_chart_quote("005930", "005930.KS", &body).unwrap();
        assert!((snap.prev_close - 10.5).abs() < 1e-9);

        let body = chart_with_meta(
            serde_json::json!({
                "regularMarketPrice": 11.0,
                "previousClose": 10.25,
                "chartPreviousClose": 4.0
            }),
            &bars,
            Some(vec![10, 20]),
        );
        let snap = parse_yahoo_chart_quote("005930", "005930.KS", &body).unwrap();
        assert!((snap.prev_close - 10.25).abs() < 1e-9);
    }

    #[test]
    fn intraday_volume_is_excluded_from_avg_volume_20d() {
        let mut bars = vec![(10.0, 9.0, 10.0, 1_000u64); 20];
        bars.push((11.0, 9.0, 10.0, 9_000));
        let body = chart_with_meta(
            serde_json::json!({
                "regularMarketPrice": 10.0,
                "chartPreviousClose": 10.0,
                "regularMarketVolume": 9_000
            }),
            &bars,
            Some((0..21).collect()),
        );
        let snap = parse_yahoo_chart_quote("005380", "005380.KS", &body).unwrap();
        assert_eq!(snap.volume, 9_000);
        assert!((snap.avg_volume_20d - 1_000.0).abs() < 1e-9);
        assert!((snap.volume_ratio_20d - 9.0).abs() < 1e-9);
        assert!((snap.avg_volume_60d - 1_000.0).abs() < 1e-9);
    }

    #[test]
    fn three_month_ohlcv_stats_cover_20d_60d_and_swing() {
        let mut bars = Vec::new();
        for i in 0..70 {
            let close = 100.0 + i as f64;
            bars.push((close + 5.0, close - 2.0, close, 2_000u64));
        }
        let last = 169.0;
        let body = chart_with_meta(
            serde_json::json!({
                "regularMarketPrice": last,
                "chartPreviousClose": 1.0,
                "fiftyTwoWeekHigh": 250.0,
                "fiftyTwoWeekLow": 40.0
            }),
            &bars,
            Some((0..70).map(|i| i as i64).collect()),
        );
        let snap = parse_yahoo_chart_quote("000660", "000660.KS", &body).unwrap();
        assert_eq!(snap.close_history.len(), 70);
        assert!((snap.prev_close - 168.0).abs() < 1e-9);
        let sma20: f64 = (150..170).map(|i| i as f64).sum::<f64>() / 20.0;
        assert!((snap.sma_20 - sma20).abs() < 1e-6);
        let sma60: f64 = (110..170).map(|i| i as f64).sum::<f64>() / 60.0;
        assert!((snap.sma_60 - sma60).abs() < 1e-6);
        assert!((snap.high_3mo - (169.0 + 5.0)).abs() < 1e-9);
        assert!((snap.low_3mo - (100.0 - 2.0)).abs() < 1e-9);
        assert!((snap.fifty_two_week_high - 250.0).abs() < 1e-9);
        assert!((snap.fifty_two_week_low - 40.0).abs() < 1e-9);
        assert!((snap.high_20d - 174.0).abs() < 1e-9);
        assert!(snap.low_20d <= last);
        assert!((snap.swing_high - 173.0).abs() < 1e-9);
        assert!((snap.swing_low - 98.0).abs() < 1e-9);
        assert!(snap.high_60d >= snap.high_20d);
        assert!(snap.low_60d <= snap.low_20d);
    }

    #[test]
    fn empty_and_malformed_chart_bodies_fail_and_old_json_still_loads() {
        assert!(parse_yahoo_chart_quote("005930", "005930.KS", "").is_err());
        assert!(parse_yahoo_chart_quote("005930", "005930.KS", "{").is_err());
        assert!(parse_yahoo_chart_quote("005930", "005930.KS", "{}").is_err());
        assert!(parse_yahoo_chart_quote(
            "005930",
            "005930.KS",
            r#"{"chart":{"result":[{"meta":{}}]}}"#
        )
        .is_err());

        let old = r#"{
            "ticker":"005930",
            "yahoo_symbol":"005930.KS",
            "last_price":1.0,
            "prev_close":1.0,
            "change_pct":0.0,
            "atr_14_pct":0.025,
            "volume":1,
            "market_time_epoch":1
        }"#;
        let snap: PublicQuoteSnapshot = serde_json::from_str(old).unwrap();
        assert_eq!(snap.ticker, "005930");
        assert_eq!(snap.avg_volume_20d, 0.0);
        assert_eq!(snap.volume_ratio_20d, 0.0);
        assert!(snap.close_history.is_empty());
        assert_eq!(snap.fifty_two_week_high, 0.0);
        assert_eq!(snap.sma_60, 0.0);
    }
}
