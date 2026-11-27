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
pub mod rss;

pub use fred::{parse_fred_multi_csv, split_fred_series_urls};
pub use gdelt::{parse_gdelt_export_zip, parse_lastupdate_txt, GdeltFiles};
pub use html_feeds::{
    is_soft_error_page, parse_fsc_board_html, parse_korea_gov_press_html, parse_moef_board_html,
    parse_trendforce_news_html,
};
pub use json_feeds::{
    compute_valuation, parse_clinicaltrials_v2, parse_naver_news, parse_opendart_financials,
    parse_opendart_list, parse_openfda_drugs, parse_sec_edgar_submissions, parse_sse_scfi,
    parse_yahoo_chart, ValuationMetrics,
};
pub use krx_kind::{build_today_disclosure_body, decode_cp949, parse_kind_today_html};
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
    /// Ticker hints (e.g. `KRW-BTC`, `NVDA`, `069500`) when derivable.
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
    /// GDELT bulk: lastupdate.txt then export zip (`c02_gdelt_v2_bulk`).
    GdeltBulk,
    /// KRX KIND today disclosure (`c09_krx_kind_today`).
    KrxKind,
    /// korea.kr press release list (`c02_korea_gov_press`).
    KoreaGovPress,
    /// TrendForce press center list (`c03_trendforce`).
    Trendforce,
    /// FSC board list (`c08_kr_policy_press` fsc route).
    FscBoard,
    /// MOEF board list (`c08_kr_policy_press` moef route).
    MoefBoard,
    /// SSE SCFI JSON (`c05_sse_scfi`).
    SseScfi,
    /// SEC EDGAR submissions JSON (`c03_sec_edgar`).
    SecEdgar,
    /// Yahoo chart JSON (`c03_yahoo_semi`, `c04_yahoo_commodities`,
    /// `c01_yahoo_macro`).
    YahooChart,
    /// openFDA drugs JSON (`c07_openfda`).
    OpenFda,
    /// ClinicalTrials v2 JSON (`c07_clinicaltrials_v2`).
    ClinicalTrials,
    /// Open DART disclosure list (`c09_opendart_list`).
    OpenDartList,
    /// Open DART single-account financials (`c08_opendart_financials`).
    OpenDartFinancials,
    /// Naver news search JSON (`c09_naver_news_api`).
    NaverNews,
    /// Generic RSS/Atom XML wrapper.
    Rss,
}

impl PayloadKind {
    /// Resolves a site id to a payload kind. Unknown ids fall back to the
    /// RSS wrapper, which is the most permissive shape.
    pub fn from_site_id(site_id: &str) -> Option<Self> {
        match site_id {
            "c01_fred_csv" => Some(Self::FredCsv),
            "c02_gdelt_v2_bulk" => Some(Self::GdeltBulk),
            "c09_krx_kind_today" => Some(Self::KrxKind),
            "c02_korea_gov_press" => Some(Self::KoreaGovPress),
            "c03_trendforce" => Some(Self::Trendforce),
            "c08_kr_policy_press" => Some(Self::FscBoard),
            "c05_sse_scfi" => Some(Self::SseScfi),
            "c03_sec_edgar" => Some(Self::SecEdgar),
            "c03_yahoo_semi" | "c04_yahoo_commodities" | "c01_yahoo_macro" => {
                Some(Self::YahooChart)
            }
            "c07_openfda" => Some(Self::OpenFda),
            "c07_clinicaltrials_v2" => Some(Self::ClinicalTrials),
            "c09_opendart_list" => Some(Self::OpenDartList),
            "c08_opendart_financials" => Some(Self::OpenDartFinancials),
            "c09_naver_news_api" => Some(Self::NaverNews),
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
                if url.contains("pressReleaseList.do") {
                    return html_feeds::parse_korea_gov_press_html(&decode_utf8_lossy(bytes));
                }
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
                gdelt::parse_gdelt_export_zip(bytes, 50)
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
        PayloadKind::KrxKind => krx_kind::parse_kind_today_html(bytes),
        PayloadKind::KoreaGovPress => {
            html_feeds::parse_korea_gov_press_html(&decode_utf8_lossy(bytes))
        }
        PayloadKind::Trendforce => {
            html_feeds::parse_trendforce_news_html(&decode_utf8_lossy(bytes))
        }
        PayloadKind::FscBoard | PayloadKind::MoefBoard => {
            let html = decode_utf8_lossy(bytes);
            if is_soft_error_page(&html) {
                return Err(ParseError::SoftErrorPage(site_id.to_string()));
            }
            if url.contains("moef.go.kr") {
                html_feeds::parse_moef_board_html(&html)
            } else {
                html_feeds::parse_fsc_board_html(&html)
            }
        }
        PayloadKind::SseScfi => json_feeds::parse_sse_scfi(&decode_utf8_lossy(bytes)),
        PayloadKind::SecEdgar => json_feeds::parse_sec_edgar_submissions(&decode_utf8_lossy(bytes)),
        PayloadKind::YahooChart => json_feeds::parse_yahoo_chart(&decode_utf8_lossy(bytes)),
        PayloadKind::OpenFda => json_feeds::parse_openfda_drugs(&decode_utf8_lossy(bytes)),
        PayloadKind::ClinicalTrials => {
            json_feeds::parse_clinicaltrials_v2(&decode_utf8_lossy(bytes))
        }
        PayloadKind::OpenDartList => json_feeds::parse_opendart_list(&decode_utf8_lossy(bytes)),
        PayloadKind::OpenDartFinancials => {
            json_feeds::parse_opendart_financials(&decode_utf8_lossy(bytes))
        }
        PayloadKind::NaverNews => json_feeds::parse_naver_news(&decode_utf8_lossy(bytes)),
        PayloadKind::Rss => rss::parse_rss(&decode_utf8_lossy(bytes)),
    }
}

/// Lossy UTF-8 decode for text protocols.
pub fn decode_utf8_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// True when the first non-space bytes look like an HTML/XML document.
fn looks_like_html(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let head = String::from_utf8_lossy(head);
    let head = head.trim_start();
    head.starts_with('<')
}
