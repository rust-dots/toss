//! Radial intelligence trading cockpit parsers.
//!
//! This crate turns raw bytes from the collector's route families into
//! [`ParsedSignal`]s. Every parser is a pure function over bytes with
//! offline unit tests built from real captured samples
//! (`rea-evidence/*.json`), so `cargo test` never touches the network.
//!
//! Protocol coverage (design doc §2, `connectors/*.spec.json`):
//! - CSV: FRED `fredgraph.csv` multi-series (`fred.rs`),
//! - zip + 61-column TSV: GDELT 2.0 export bulk (`gdelt.rs`),
//! - EUC-KR/CP949 HTML: KRX KIND today-disclosure POST (`krx_kind.rs`),
//! - UTF-8 HTML boards: korea.kr / TrendForce / FSC / MOEF
//!   (`html_feeds.rs`),
//! - JSON feeds: SSE SCFI, SEC EDGAR, Yahoo chart, openFDA,
//!   ClinicalTrials v2, Open DART list/financials, Naver news
//!   (`json_feeds.rs`),
//! - XML RSS/Atom wrappers via [`rss::parse_rss`].

pub mod fred;
pub mod gdelt;
pub mod html_feeds;
pub mod json_feeds;
pub mod krx_kind;
pub mod quality;
pub mod rss;

pub use fred::{parse_fred_multi_csv, split_fred_series_urls, FRED_CSV_SERIES};
pub use gdelt::{parse_gdelt_export_zip, parse_lastupdate_txt, GdeltFiles};
pub use html_feeds::{
    is_soft_error_page, parse_fsc_board_html, parse_korea_gov_press_html, parse_moef_board_html,
    parse_trendforce_news_html,
};
pub use json_feeds::{
    compute_valuation, parse_bok_ecos, parse_clinicaltrials_v2, parse_eia_api, parse_fred_api,
    parse_korea_exim_fx, parse_naver_news, parse_opendart_financials, parse_opendart_list,
    parse_openfda_drugs, parse_sec_edgar_submissions, parse_sse_scfi, parse_yahoo_chart,
    ValuationMetrics,
};
pub use krx_kind::{build_today_disclosure_body, decode_cp949, parse_kind_today_html};
pub use quality::{estimate_polarity, extract_ticker_hints, is_noise_headline};
pub use rss::parse_rss;

/// Errors from parsing raw payloads.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// The payload is a soft error page (title/Error/404/Access Denied)
    /// rather than real data; the caller should retry or back off.
    #[error("soft error page from {0}")]
    SoftErrorPage(String),
    /// The payload shape did not match the expected format.
    #[error("malformed payload: {0}")]
    Malformed(String),
    /// A zip container could not be read.
    #[error("zip error: {0}")]
    Zip(String),
    /// Text could not be decoded.
    #[error("decoding error: {0}")]
    Encoding(String),
    /// JSON deserialization failed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// Unknown or unrouteable site id in `parse_payload`.
    #[error("unknown site id: {0}")]
    UnknownSite(String),
}

/// A normalized signal extracted from one route payload.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParsedSignal {
    /// Human-readable headline.
    pub title: String,
    /// Canonical link back to the source item.
    pub url: String,
    /// Publication/observation timestamp as an ISO-8601-ish string
    /// (`YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`); empty when unknown.
    pub published_at: String,
    /// Ticker hints (e.g. `KRW-BTC`, `NVDA`, `005930`) when derivable.
    pub ticker_hints: Vec<String>,
    /// Directional polarity hint in `[-1.0, 1.0]`; `0.0` is neutral.
    pub polarity_hint: f64,
    /// Short plain-text summary (lead paragraph / description / delta).
    pub summary: String,
    /// Full parsed payload as JSON for downstream cells.
    pub payload_json: String,
}

/// Routes `parse_payload` understands, keyed by site id from
/// `connectors/*.spec.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// FRED CSV (`c01_fred_csv`).
    FredCsv,
    /// FRED series/observations JSON (`c01_fred_api`).
    FredApi,
    /// BOK ECOS statistic search JSON (`c01_bok_ecos`).
    BokEcos,
    /// Korea EXIM exchange-rate JSON (`c01_koreaexim_fx`).
    KoreaEximFx,
    /// EIA Open Data v2 JSON (`c04_eia_api`, `response.data`).
    EiaApi,
    /// GDELT bulk: lastupdate.txt then export zip (`c02_gdelt_v2_bulk`).
    GdeltBulk,
    /// SEC EDGAR submissions JSON (`c03_sec_edgar`).
    SecEdgar,
    /// US Treasury Fiscal Data JSON (`c05_fiscal_data`).
    FiscalData,
    /// openFDA drugs JSON (`c07_openfda`).
    OpenFda,
    /// ClinicalTrials v2 JSON (`c07_clinicaltrials_v2`).
    ClinicalTrials,
    /// Open DART disclosure list (`c09_opendart_list`).
    OpenDartList,
    /// Open DART single-account financials (`c08_opendart_financials`).
    OpenDartFinancials,
    /// Naver news search JSON (`c09_naver_news_api`,
    /// `c02_naver_news_gov`).
    NaverNews,
    /// data.go.kr customs HS trade XML (`c05_customs_hs_monthly`,
    /// `c05_customs_10d`, `c06_battery_materials` key route).
    CustomsTradeXml,
    /// odcloud stock price JSON (`c08_fsc_stock_price`).
    StockPriceJson,
    /// Upbit ticker JSON (`c01_upbit_ws` REST probe fallback /
    /// `parse_upbit_ticker`).
    UpbitTicker,
    /// Binance ticker JSON (`c01_binance_ws` REST probe fallback /
    /// `parse_binance_ticker`).
    BinanceTicker,
    /// USTR press-release HTML fallback (`c02_ustr_rss` when the feed
    /// serves the Drupal press page instead of RSS XML).
    UsTradeHtmlFallback,
    /// Generic RSS/Atom XML wrapper.
    Rss,
}

impl PayloadKind {
    /// Resolves a site id to a payload kind. Unknown ids fall back to the
    /// RSS wrapper, which is the most permissive shape.
    pub fn from_site_id(site_id: &str) -> Option<Self> {
        match site_id {
            "c01_fred_csv" => Some(Self::FredCsv),
            "c01_fred_api" => Some(Self::FredApi),
            "c01_bok_ecos" => Some(Self::BokEcos),
            "c01_koreaexim_fx" => Some(Self::KoreaEximFx),
            "c04_eia_api" => Some(Self::EiaApi),
            "c02_gdelt_v2_bulk" => Some(Self::GdeltBulk),
            "c03_sec_edgar" => Some(Self::SecEdgar),
            "c05_fiscal_data" => Some(Self::FiscalData),
            "c07_openfda" => Some(Self::OpenFda),
            "c07_clinicaltrials_v2" => Some(Self::ClinicalTrials),
            "c09_opendart_list" => Some(Self::OpenDartList),
            "c08_opendart_financials" => Some(Self::OpenDartFinancials),
            "c09_naver_news_api" | "c02_naver_news_gov" => Some(Self::NaverNews),
            "c05_customs_10d" | "c05_customs_hs_monthly" | "c06_battery_materials" => {
                Some(Self::CustomsTradeXml)
            }
            "c08_fsc_stock_price" => Some(Self::StockPriceJson),
            "c01_upbit_ws" => Some(Self::UpbitTicker),
            "c01_binance_ws" => Some(Self::BinanceTicker),
            "c02_ustr_rss" => Some(Self::UsTradeHtmlFallback),
            // C10 Toss/shadow feeds: local/synthetic payloads that the
            // collector never routes through `parse_payload`; map them
            // so no public site id falls through to UnknownSite.
            "c10_shadow_feed" | "c10_toss_openapi_rest" | "c10_toss_openapi_ws" => {
                Some(Self::StockPriceJson)
            }
            "c01_investing_kr_rss"
            | "c01_fed_press"
            | "c01_ecb_rss"
            | "c01_boj_rss"
            | "c02_aljazeera_rss"
            | "c02_bbc_world_rss"
            | "c02_bis_rss"
            | "c02_google_news_geo_rss"
            | "c02_whitehouse_rss"
            | "c03_sec_8k_atom"
            | "c04_eia_rss"
            | "c07_fda_press_rss"
            | "c09_edaily_rss"
            | "c09_einfomax_rss"
            | "c09_hankyung_rss"
            | "c09_mk_rss" => Some(Self::Rss),
            _ => None,
        }
    }
}

/// Unified dispatcher: sniffs the payload kind from the site id (and the
/// first bytes when the site serves multiple protocols) and runs the
/// matching parser.
pub fn parse_payload(
    site_id: &str,
    url: &str,
    bytes: &[u8],
) -> Result<Vec<ParsedSignal>, ParseError> {
    let kind = PayloadKind::from_site_id(site_id);
    let kind = match kind {
        Some(k) => k,
        None => {
            // Unknown site ids: fall back to content sniffing for the two
            // most common wrappers so new routes degrade gracefully.
            if looks_like_html(bytes) {
                return rss::parse_rss(&decode_utf8_lossy(bytes));
            }
            return Err(ParseError::UnknownSite(site_id.to_string()));
        }
    };
    match kind {
        PayloadKind::FredCsv => fred::parse_fred_multi_csv(&decode_utf8_lossy(bytes), url),
        PayloadKind::GdeltBulk => {
            // The route serves lastupdate.txt (3 lines) or the export zip
            // itself depending on the poll step; sniff by content.
            if bytes.starts_with(b"PK") {
                gdelt::parse_gdelt_export_zip(bytes, 50).map(|signals| gate_topic(site_id, signals))
            } else {
                let txt = decode_utf8_lossy(bytes);
                let files = gdelt::parse_lastupdate_txt(&txt)?;
                let export_url = files.export.url.clone();
                let summary = format!(
                    "export {} bytes md5 {}, mentions {} bytes, gkg {} bytes",
                    files.export.size_bytes,
                    files.export.md5,
                    files.mentions.size_bytes,
                    files.gkg.size_bytes
                );
                // Without network access here the best we can do is surface
                // the export URL as a signal marker.
                Ok(vec![ParsedSignal {
                    title: format!("GDELT export available: {export_url}"),
                    url: export_url,
                    published_at: String::new(),
                    ticker_hints: Vec::new(),
                    polarity_hint: 0.0,
                    summary,
                    payload_json: serde_json::to_string(&files)?,
                }])
            }
        }
        PayloadKind::SecEdgar => json_feeds::parse_sec_edgar_submissions(&decode_utf8_lossy(bytes)),
        PayloadKind::FiscalData => json_feeds::parse_fiscal_data(&decode_utf8_lossy(bytes)),
        PayloadKind::OpenFda => json_feeds::parse_openfda_drugs(&decode_utf8_lossy(bytes)),
        PayloadKind::ClinicalTrials => {
            json_feeds::parse_clinicaltrials_v2(&decode_utf8_lossy(bytes))
        }
        PayloadKind::OpenDartList => json_feeds::parse_opendart_list(&decode_utf8_lossy(bytes)),
        PayloadKind::OpenDartFinancials => {
            json_feeds::parse_opendart_financials(&decode_utf8_lossy(bytes))
        }
        PayloadKind::NaverNews => json_feeds::parse_naver_news(&decode_utf8_lossy(bytes)),
        PayloadKind::CustomsTradeXml => {
            json_feeds::parse_customs_trade_xml(&decode_utf8_lossy(bytes))
        }
        PayloadKind::StockPriceJson => {
            json_feeds::parse_stock_price_info(&decode_utf8_lossy(bytes))
        }
        PayloadKind::UpbitTicker => json_feeds::parse_upbit_ticker(&decode_utf8_lossy(bytes)),
        PayloadKind::BinanceTicker => json_feeds::parse_binance_ticker(&decode_utf8_lossy(bytes)),
        PayloadKind::FredApi => json_feeds::parse_fred_api(&decode_utf8_lossy(bytes)),
        PayloadKind::BokEcos => json_feeds::parse_bok_ecos(&decode_utf8_lossy(bytes)),
        PayloadKind::KoreaEximFx => json_feeds::parse_korea_exim_fx(&decode_utf8_lossy(bytes)),
        PayloadKind::EiaApi => json_feeds::parse_eia_api(&decode_utf8_lossy(bytes)),
        PayloadKind::UsTradeHtmlFallback => {
            // The route normally serves RSS XML; when the poll lands on
            // the Drupal press page (or any HTML) extract its press
            // links instead of crashing.
            let text = decode_utf8_lossy(bytes);
            if text.trim_start().starts_with('<')
                && !text.contains("<item")
                && !text.contains("<entry")
            {
                return rss::parse_ustr_press_html(&text);
            }
            rss::parse_rss(&text)
        }
        PayloadKind::Rss => {
            rss::parse_rss(&decode_utf8_lossy(bytes)).map(|signals| gate_topic(site_id, signals))
        }
    }
}

/// Lossy UTF-8 decode for text protocols.
pub fn decode_utf8_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Drops off-topic headlines on the three broad world feeds.
fn gate_topic(site_id: &str, signals: Vec<ParsedSignal>) -> Vec<ParsedSignal> {
    match site_id {
        "c02_bbc_world_rss" | "c02_aljazeera_rss" | "c02_gdelt_v2_bulk" => signals
            .into_iter()
            .filter(|signal| topic_keep(site_id, signal))
            .collect(),
        _ => signals,
    }
}

fn topic_keep(site_id: &str, signal: &ParsedSignal) -> bool {
    let blob = format!("{} {} {}", signal.title, signal.summary, signal.url);
    if quality::mentions_geo_trade_energy_semi(&blob) {
        return true;
    }
    site_id == "c02_gdelt_v2_bulk" && gdelt_tone_abs(signal) >= 5.0
}

fn gdelt_tone_abs(signal: &ParsedSignal) -> f64 {
    let Some(rest) = signal.summary.split("tone ").nth(1) else {
        return 0.0;
    };
    let num: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '.')
        .collect();
    num.parse::<f64>().map(f64::abs).unwrap_or(0.0)
}

/// True when the first non-space bytes look like an HTML/XML document.
fn looks_like_html(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let head = String::from_utf8_lossy(head);
    let head = head.trim_start();
    head.starts_with('<')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every site id in `connectors/*.spec.json` must route to a
    /// PayloadKind (no UnknownSite regressions).
    #[test]
    fn all_connector_site_ids_route() {
        let site_ids = [
            "c01_binance_ws",
            "c01_bok_ecos",
            "c01_fred_api",
            "c01_fred_csv",
            "c01_investing_kr_rss",
            "c01_koreaexim_fx",
            "c01_upbit_ws",
            "c01_fed_press",
            "c01_ecb_rss",
            "c01_boj_rss",
            "c02_aljazeera_rss",
            "c02_bbc_world_rss",
            "c02_bis_rss",
            "c02_gdelt_v2_bulk",
            "c02_google_news_geo_rss",
            "c02_naver_news_gov",
            "c02_ustr_rss",
            "c02_whitehouse_rss",
            "c03_sec_edgar",
            "c03_sec_8k_atom",
            "c04_eia_api",
            "c04_eia_rss",
            "c05_customs_10d",
            "c05_customs_hs_monthly",
            "c05_fiscal_data",
            "c06_battery_materials",
            "c07_clinicaltrials_v2",
            "c07_openfda",
            "c08_fsc_stock_price",
            "c07_fda_press_rss",
            "c08_opendart_financials",
            "c09_edaily_rss",
            "c09_einfomax_rss",
            "c09_hankyung_rss",
            "c09_mk_rss",
            "c09_naver_news_api",
            "c09_opendart_list",
            "c10_shadow_feed",
            "c10_toss_openapi_rest",
            "c10_toss_openapi_ws",
        ];
        assert_eq!(site_ids.len(), 40, "connector spec count changed");
        for site_id in site_ids {
            assert!(
                PayloadKind::from_site_id(site_id).is_some(),
                "{site_id} must route to a PayloadKind"
            );
        }
    }

    #[test]
    fn unknown_site_id_still_returns_none_kind() {
        assert_eq!(PayloadKind::from_site_id("c99_made_up"), None);
    }

    #[test]
    fn bbc_payload_keeps_geo_trade_energy_semi_only() {
        let xml = r#"<?xml version="1.0"?><rss><channel>
      <item><title>Celebrity wedding photos</title><link>https://example.com/a</link></item>
      <item><title>US tariff move hits semiconductor exports</title><link>https://example.com/b</link></item>
    </channel></rss>"#;
        let out = parse_payload(
            "c02_bbc_world_rss",
            "https://feeds.bbci.co.uk/news/world/rss.xml",
            xml.as_bytes(),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].title.contains("tariff"));
    }

    #[test]
    fn fiscal_data_payload_reads_average_rate() {
        let body = r#"{"data":[{"record_date":"2026-10-31","security_desc":"Treasury Notes","avg_interest_rate_amt":"4.250"}]}"#;
        let out = parse_payload(
            "c05_fiscal_data",
            "https://api.fiscaldata.treasury.gov/services/api/fiscal_service/v2/accounting/od/avg_interest_rates",
            body.as_bytes(),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].title.contains("4.250"));
        assert_eq!(out[0].published_at, "2026-10-31");
    }

    #[test]
    fn parse_payload_routes_upbit_ticker() {
        let body = br#"[{"market":"KRW-BTC","trade_price":83287000.0,"change_rate":0.0123,"acc_trade_volume_24h":5123.5,"timestamp":1764223200000}]"#;
        let out =
            parse_payload("c01_upbit_ws", "https://api.upbit.com/v1/ticker", body).expect("ok");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].ticker_hints, vec!["KRW-BTC"]);
        assert_eq!(out[0].title, "KRW-BTC 83287000 KRW (+1.23%)");
        assert!(out[0].polarity_hint > 0.4);
        assert!(out[0].published_at.starts_with("20"));
    }

    #[test]
    fn parse_payload_routes_binance_ticker() {
        let body = br#"{"symbol":"BTCUSDT","price":"61680.23","priceChangePercent":"1.25","volume":"1234.5"}"#;
        let out = parse_payload(
            "c01_binance_ws",
            "https://api.binance.com/api/v3/ticker",
            body,
        )
        .expect("ok");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "BTCUSDT 61680.23 USDT (+1.25%)");
        assert_eq!(out[0].ticker_hints, vec!["BTC-USDT"]);
        assert!(out[0].polarity_hint > 0.4);
    }

    #[test]
    fn parse_payload_ustr_html_fallback() {
        let html = b"<html><body><ul class=\"listing\"><li> 2026-11-25 <br>\
<a href=\"/about/policy-offices/press-office/press-releases/2026/november/section-301-brazil\"> \
USTR Invites Public Comment on Proposed Modifications of the Section 301 Action </a></li>\
</ul></body></html>";
        let out = parse_payload("c02_ustr_rss", "https://ustr.gov/rss.xml", html).expect("ok");
        assert_eq!(out.len(), 1);
        assert!(out[0].url.starts_with("https://ustr.gov/"));
        assert_eq!(out[0].published_at, "2026-11-25");
    }

    #[test]
    fn parse_payload_ustr_rss_still_works() {
        let xml = br#"<?xml version="1.0"?><rss version="2.0"><channel><item>\
<title>Weekly Trade Focus: APEC and tariff relief</title>\
<link>https://ustr.gov/about/policy-offices/press-office/blog/1</link>\
<pubDate>Tue, 25 Nov 2026 09:00:00 +0000</pubDate></item></channel></rss>"#;
        let out = parse_payload("c02_ustr_rss", "https://ustr.gov/rss.xml", xml).expect("ok");
        assert_eq!(out.len(), 1);
        assert!(out[0].polarity_hint > 0.0, "tariff relief is bullish");
    }

    #[test]
    fn parse_payload_kr_rss_routes_fill_quality_fields() {
        let xml = String::new()
            + "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><item>"
            + "<title>삼성전자 HBM 증설…단일판매 계약 체결</title>"
            + "<link>https://www.hankyung.com/a</link>"
            + "<pubDate>Thu, 27 Nov 2026 09:00:00 +0900</pubDate></item>"
            + "<item><title>[포토] 오늘의 반도체 공장</title>"
            + "<link>https://www.mk.co.kr/b</link></item></channel></rss>";
        let out = parse_payload(
            "c09_hankyung_rss",
            "https://www.hankyung.com/feed/all-news",
            xml.as_bytes(),
        )
        .expect("ok");
        // Noise headline dropped, quality polarity/ticker filled.
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].ticker_hints, vec!["005930"]);
        assert!(out[0].polarity_hint > 0.4);
    }

    #[test]
    fn official_macro_json_routes_are_wired() {
        let cases = [
            (
                "c01_fred_api",
                r#"{"observations":[{"date":"2026-11-26","value":"4.25"}]}"#,
            ),
            (
                "c01_bok_ecos",
                r#"{"StatisticSearch":{"row":[{"STAT_CODE":"722Y001","ITEM_CODE1":"0101000","TIME":"202511","DATA_VALUE":"2.5"}]}}"#,
            ),
            (
                "c01_koreaexim_fx",
                r#"[{"cur_unit":"USD","deal_bas_r":"1380.5","cur_nm":"달러"}]"#,
            ),
            (
                "c04_eia_api",
                r#"{"response":{"data":[{"period":"2026-10","value":"78.5","series":"PET.RWTC","units":"usd"}]}}"#,
            ),
        ];
        for (site_id, body) in cases {
            let out = parse_payload(site_id, "https://example.test", body.as_bytes())
                .unwrap_or_else(|err| panic!("{site_id} parser failed: {err}"));
            assert!(!out.is_empty(), "{site_id} produced no signals");
            let rendered = format!("{out:?}");
            assert!(
                !rendered.contains("no parser wired"),
                "{site_id} still unwired"
            );
        }
        assert_eq!(
            PayloadKind::from_site_id("c04_eia_api"),
            Some(PayloadKind::EiaApi)
        );
        assert_eq!(
            PayloadKind::from_site_id("c01_bok_ecos"),
            Some(PayloadKind::BokEcos)
        );
        assert_eq!(
            PayloadKind::from_site_id("c01_fred_api"),
            Some(PayloadKind::FredApi)
        );
        assert_eq!(
            PayloadKind::from_site_id("c01_koreaexim_fx"),
            Some(PayloadKind::KoreaEximFx)
        );
    }

    #[test]
    fn parse_payload_unknown_site_falls_back_to_content_sniff() {
        // RSS-shaped bytes: falls back to the RSS wrapper, not UnknownSite.
        let xml = String::new()
            + "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><item>"
            + "<title>삼성전자 공급계약 체결 소식</title>"
            + "<link>https://x.com/1</link></item></channel></rss>";
        let out = parse_payload("c99_new_site", "https://x.com/feed", xml.as_bytes()).expect("ok");
        assert_eq!(out.len(), 1);
        // Truly unknown + non-HTML: explicit UnknownSite error.
        let err =
            parse_payload("c99_new_site", "https://x.com/", "plain bytes".as_bytes()).unwrap_err();
        assert!(matches!(err, ParseError::UnknownSite(_)));
    }
}
