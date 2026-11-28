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

/// Public market quote + 14-day ATR% snapshot for one KRX ticker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicQuoteSnapshot {
    /// 6-digit KRX ticker code (e.g. `"005930"`).
    pub ticker: String,
    /// Resolved Yahoo symbol (e.g. `"005930.KS"`).
    pub yahoo_symbol: String,
    /// Latest traded / regular market price.
    pub last_price: f64,
    /// Previous close price.
    pub prev_close: f64,
    /// Percent change vs `prev_close`: `(last_price - prev_close) / prev_close * 100.0`.
    pub change_pct: f64,
    /// 14-trading-day ATR as a ratio to `last_price`, clamped to `[0.012, 0.12]`.
    pub atr_14_pct: f64,
    /// Latest session volume.
    pub volume: u64,
    /// Regular market timestamp epoch seconds.
    pub market_time_epoch: i64,
}

/// Maps a 6-digit KRX ticker to its Yahoo Finance chart symbol.
///
/// - KOSDAQ (`"247540"`, `"196170"`, `"035760"`) -> `"{ticker}.KQ"`
/// - Legacy SKT (`"032350"`) -> `"017670.KS"`
/// - Hyundai Rotem (`"064350"`, legacy `"051630"`) -> `"064350.KS"`
/// - LS (`"006260"`, legacy `"051900"`) -> `"006260.KS"`
/// - Other 6-digit KRX stocks/ETFs -> `"{ticker}.KS"`
pub fn yahoo_symbol_for_krx(ticker: &str) -> String {
    let t = ticker.trim();
    if t.ends_with(".KS") || t.ends_with(".KQ") {
        return t.to_string();
    }
    match t {
        "032350" => "017670.KS".to_string(),
        "064350" | "051630" => "064350.KS".to_string(),
        "006260" | "051900" => "006260.KS".to_string(),
        "247540" | "196170" | "035760" => format!("{t}.KQ"),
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

    let prev_close = meta
        .get("chartPreviousClose")
        .and_then(|v| v.as_f64())
        .filter(|p| p.is_finite() && *p > 0.0)
        .or_else(|| {
            meta.get("previousClose")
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

    let quote0 = result0
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.as_array())
        .and_then(|arr| arr.first());

    let volume = quote0
        .and_then(|q| q.get("volume"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().rev().find_map(parse_u64_json))
        .or_else(|| meta.get("regularMarketVolume").and_then(parse_u64_json))
        .unwrap_or(0);

    let atr_14_pct = compute_atr_14_pct(quote0, last_price);

    Ok(PublicQuoteSnapshot {
        ticker: ticker.to_string(),
        yahoo_symbol: yahoo_symbol.to_string(),
        last_price,
        prev_close,
        change_pct,
        atr_14_pct,
        volume,
        market_time_epoch,
    })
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
    /// Creates a client targeting `https://query1.finance.yahoo.com` with a
    /// 6-second timeout and a browser User-Agent.
    pub fn new() -> Self {
        Self::with_base_url("https://query1.finance.yahoo.com")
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
        let yahoo_symbol = yahoo_symbol_for_krx(ticker);
        let path = format!("/v8/finance/chart/{yahoo_symbol}?range=1mo&interval=1d");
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
    fn yahoo_symbol_for_krx_maps_kosdaq_legacy_skt_and_kospi() {
        assert_eq!(yahoo_symbol_for_krx("247540"), "247540.KQ");
        assert_eq!(yahoo_symbol_for_krx("196170"), "196170.KQ");
        assert_eq!(yahoo_symbol_for_krx("035760"), "035760.KQ");
        assert_eq!(yahoo_symbol_for_krx("032350"), "017670.KS");
        assert_eq!(yahoo_symbol_for_krx("017670"), "017670.KS");
        assert_eq!(yahoo_symbol_for_krx("005930"), "005930.KS");
        assert_eq!(yahoo_symbol_for_krx("069500"), "069500.KS");
    }

    #[test]
    fn yahoo_symbol_for_krx_maps_rotem_ls_and_legacy_aliases() {
        assert_eq!(yahoo_symbol_for_krx("064350"), "064350.KS");
        assert_eq!(yahoo_symbol_for_krx("051630"), "064350.KS");
        assert_eq!(yahoo_symbol_for_krx("006260"), "006260.KS");
        assert_eq!(yahoo_symbol_for_krx("051900"), "006260.KS");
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
        let methods_bg = methods.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(3) {
                let Ok(stream) = stream else { break };
                let methods_bg = methods_bg.clone();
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
                    } else if path.contains("247540.KQ") {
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
            "247540".to_string(),
            "999999".to_string(),
        ];
        let quotes = client.fetch_quotes(&tickers).await;
        assert_eq!(quotes.len(), 2, "{quotes:?}");
        assert_eq!(quotes["005930"].yahoo_symbol, "005930.KS");
        assert!((quotes["005930"].last_price - 72_500.0).abs() < 1e-9);
        assert_eq!(quotes["247540"].yahoo_symbol, "247540.KQ");
        assert!((quotes["247540"].last_price - 80_000.0).abs() < 1e-9);
        assert!(!quotes.contains_key("999999"));
        let seen_methods = methods.lock().unwrap();
        assert_eq!(seen_methods.len(), 3);
        assert!(seen_methods.iter().all(|m| m == "GET"));
    }
}
