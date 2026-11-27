//! Async fetchers for unauthenticated public routes and `RawItem`
//! normalization.
//!
//! Supported route families (design doc §2, `route_schema.json` protocols):
//! - `csv`: FRED CSV (`fredgraph.csv`),
//! - `rest_json`: SSE SCFI (`currentIndex?indexName=scfi`), openFDA,
//!   ClinicalTrials v2,
//! - `rss` / `atom` / `rest_xml`: RSS/XML feeds (lightweight element
//!   extraction skeleton, no external XML crate),
//! - `shadow_local`: local shadow feed (no network).
//!
//! Network calls are behind [`Fetcher::fetch`]; parsers are pure functions
//! with offline unit tests so `cargo test` never touches the network.

use std::time::Duration;

use cockpit_core::db::RawItem;
use sha2::{Digest, Sha256};
use url::Url;

/// Timeout applied to every HTTP request.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Errors from fetching/normalization.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// URL failed validation.
    #[error("invalid url: {0}")]
    InvalidUrl(String),
    /// Spec protocol is not fetchable by this fetcher.
    #[error("unsupported protocol for fetch: {0:?}")]
    UnsupportedProtocol(crate::spec::Protocol),
    /// HTTP request failed.
    #[error("http request failed: {0}")]
    Http(#[from] reqwest::Error),
    /// Server returned an error status.
    #[error("http status {status} from {url}")]
    Status {
        /// HTTP status code.
        status: u16,
        /// Request URL.
        url: String,
    },
}

/// Builder for normalized [`RawItem`]s with a stable content hash id.
#[derive(Debug, Clone)]
pub struct RawItemBuilder {
    /// Site id from the connector spec.
    pub site_id: String,
    /// Default category (`C01`..`C10`).
    pub category: String,
}

impl RawItemBuilder {
    /// Creates a builder bound to a spec's site/category.
    pub fn new(site_id: impl Into<String>, category: impl Into<String>) -> Self {
        Self {
            site_id: site_id.into(),
            category: category.into(),
        }
    }

    /// Builds a [`RawItem`] with `id = sha256(site_id|domain|title|url|published)[..16]`.
    pub fn build(
        &self,
        title: impl Into<String>,
        url_str: &str,
        published_at: impl Into<String>,
        payload_json: impl Into<String>,
    ) -> Result<RawItem, FetchError> {
        let title = title.into();
        let url_str = url_str.trim();
        let domain = cockpit_core::dedup::normalize_domain(url_str).unwrap_or_default();
        let published_at = published_at.into();
        let mut hasher = Sha256::new();
        hasher.update(self.site_id.as_bytes());
        hasher.update(b"|");
        hasher.update(domain.as_bytes());
        hasher.update(b"|");
        hasher.update(title.trim().as_bytes());
        hasher.update(b"|");
        hasher.update(url_str.as_bytes());
        hasher.update(b"|");
        hasher.update(published_at.as_bytes());
        let digest = hasher.finalize();
        let id = hex16(&digest);
        Ok(RawItem {
            id,
            site_id: self.site_id.clone(),
            domain,
            title: title.trim().to_string(),
            url: url_str.to_string(),
            published_at,
            category: self.category.clone(),
            payload_json: payload_json.into(),
        })
    }
}

fn hex16(digest: &[u8]) -> String {
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// A parsed observation from a data route (CSV/JSON series point).
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPoint {
    /// Observation date (e.g. `2026-11-26`).
    pub date: String,
    /// Observation value as string (normalized later).
    pub value: String,
}

/// Parsed RSS/Atom feed entries.
#[derive(Debug, Clone, PartialEq)]
pub struct FeedEntry {
    /// Entry title.
    pub title: String,
    /// Entry link.
    pub link: String,
    /// Entry timestamp (raw string; normalized per-feed).
    pub published: String,
}

/// Extracts the last CSV observation (`date,value` with a header row).
///
/// FRED CSV layout: header `observation_date,SP500`, then `2026-11-26,6800.5`.
pub fn parse_csv_series(csv: &str) -> Vec<SeriesPoint> {
    csv.lines()
        .skip(1) // header
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let mut parts = line.split(',');
            let date = parts.next()?.trim().to_string();
            let value = parts.next().unwrap_or("").trim().to_string();
            if date.is_empty() {
                return None;
            }
            Some(SeriesPoint { date, value })
        })
        .collect()
}

/// Extracts the last N CSV observations.
pub fn last_csv_points(csv: &str, n: usize) -> Vec<SeriesPoint> {
    let mut points = parse_csv_series(csv);
    let start = points.len().saturating_sub(n);
    points.drain(..start);
    points
}

/// Extracts a top-level JSON field (string) from a JSON object document.
pub fn json_top_level_field<'a>(json: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    json.get(field)?.as_str()
}

/// Extracts nested string values following dot-separated `items_path`
/// (e.g. `"results"` or `"meta.results"`), returning the located node.
pub fn json_path<'a>(json: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut node = json;
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        node = node.get(seg)?;
    }
    Some(node)
}

/// Normalizes a JSON-array route (SSE SCFI / openFDA / ClinicalTrials
/// skeleton): locates the items array via `items_path` and maps each entry
/// through the extractor field names.
pub fn parse_json_items(
    json: &serde_json::Value,
    items_path: Option<&str>,
    title_field: &str,
    url_field: &str,
    published_field: &str,
) -> Vec<FeedEntry> {
    let items = match items_path {
        Some(p) => json_path(json, p),
        None => Some(json),
    };
    let Some(items) = items else {
        return Vec::new();
    };
    match items {
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|item| {
                let title = item.get(title_field)?.as_str()?.to_string();
                // The link field is required: without it the item cannot be
                // deduplicated or traced back to its source.
                let link = item.get(url_field)?.as_str()?.to_string();
                let published = item
                    .get(published_field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                Some(FeedEntry {
                    title,
                    link,
                    published,
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Minimal RSS 2.0 `<item>` extraction (no external XML crate).
///
/// Handles CDATA sections and entity-free plain text; good enough for the
/// public feeds in scope (korea.kr, TrendForce, Yahoo Finance, ...).
pub fn parse_rss(xml: &str) -> Vec<FeedEntry> {
    let mut entries = Vec::new();
    for item_block in split_blocks(xml, "<item>", "</item>") {
        let title = extract_tag(item_block, "title").unwrap_or_default();
        let link = extract_tag(item_block, "link").unwrap_or_default();
        let published = extract_tag(item_block, "pubDate").unwrap_or_default();
        if !title.is_empty() || !link.is_empty() {
            entries.push(FeedEntry {
                title,
                link,
                published,
            });
        }
    }
    entries
}

/// Minimal Atom `<entry>` extraction.
pub fn parse_atom(xml: &str) -> Vec<FeedEntry> {
    let mut entries = Vec::new();
    for entry_block in split_blocks(xml, "<entry>", "</entry>") {
        let title = extract_tag(entry_block, "title").unwrap_or_default();
        let link = extract_atom_link(entry_block).unwrap_or_default();
        let published = extract_tag(entry_block, "published")
            .or_else(|| extract_tag(entry_block, "updated"))
            .unwrap_or_default();
        if !title.is_empty() || !link.is_empty() {
            entries.push(FeedEntry {
                title,
                link,
                published,
            });
        }
    }
    entries
}

/// Splits an XML document into `start..end` blocks.
fn split_blocks<'a>(xml: &'a str, start: &str, end: &str) -> Vec<&'a str> {
    let mut blocks = Vec::new();
    let mut rest = xml;
    while let Some(s) = rest.find(start) {
        let after_start = s + start.len();
        if let Some(e) = rest[after_start..].find(end) {
            blocks.push(&rest[after_start..after_start + e]);
            rest = &rest[after_start + e + end.len()..];
        } else {
            break;
        }
    }
    blocks
}

/// Extracts `<tag>text</tag>` (with optional attributes on the opening tag)
/// and unwraps CDATA + basic HTML entities.
fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let s = xml.find(&open)? + open.len();
    let s = xml[s..].find('>')? + s + 1;
    let close = format!("</{tag}>");
    let e = xml[s..].find(&close)?;
    Some(decode_xml_text(&xml[s..s + e]))
}

/// Extracts an Atom `<link href="...">` honoring `rel="alternate"`.
fn extract_atom_link(block: &str) -> Option<String> {
    let mut rest = block;
    while let Some(pos) = rest.find("<link") {
        let after = &rest[pos..];
        let end = after.find('>')?;
        let tag = &after[..=end];
        let href = tag
            .split("href=\"")
            .nth(1)
            .and_then(|h| h.split('"').next())
            .unwrap_or("");
        let is_alternate = !tag.contains("rel=") || tag.contains("rel=\"alternate\"");
        if !href.is_empty() && is_alternate {
            return Some(href.to_string());
        }
        rest = &after[end..];
    }
    None
}

fn decode_xml_text(s: &str) -> String {
    let unwrapped = if let Some(inner) = s.strip_prefix("<![CDATA[") {
        inner.strip_suffix("]]>").unwrap_or(inner).to_string()
    } else {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    };
    unwrapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The async fetcher for public routes.
#[derive(Debug, Clone)]
pub struct Fetcher {
    client: reqwest::Client,
}

/// Result of one fetch: body text plus the final URL.
#[derive(Debug, Clone)]
pub struct FetchOutcome {
    /// Response body as text.
    pub body: String,
    /// Final URL after redirects.
    pub final_url: String,
    /// HTTP status code.
    pub status: u16,
}

impl Fetcher {
    /// Creates a fetcher with a default User-Agent and timeout.
    pub fn new() -> Result<Self, FetchError> {
        let client = reqwest::Client::builder()
            .user_agent("radial-cockpit-collector/0.1 (+official public feeds)")
            .timeout(DEFAULT_TIMEOUT)
            .build()?;
        Ok(Self { client })
    }

    /// Validates the URL against the http(s) schemes.
    pub fn validate_url(url_str: &str) -> Result<Url, FetchError> {
        let u = Url::parse(url_str).map_err(|_| FetchError::InvalidUrl(url_str.to_string()))?;
        if u.scheme() != "http" && u.scheme() != "https" {
            return Err(FetchError::InvalidUrl(url_str.to_string()));
        }
        Ok(u)
    }

    /// Fetches a GET route and returns the body text.
    pub async fn fetch(&self, url_str: &str) -> Result<FetchOutcome, FetchError> {
        let url = Self::validate_url(url_str)?;
        let resp = self.client.get(url).send().await?;
        let status = resp.status().as_u16();
        let final_url = resp.url().to_string();
        let body = resp.text().await?;
        if !(200..300).contains(&status) {
            return Err(FetchError::Status {
                status,
                url: final_url,
            });
        }
        Ok(FetchOutcome {
            body,
            final_url,
            status,
        })
    }

    /// Fetches and parses a route according to its spec protocol, returning
    /// normalized feed entries / series points serialized into payload JSON.
    pub async fn fetch_route(
        &self,
        spec: &crate::spec::ConnectorSpec,
    ) -> Result<Vec<FeedEntry>, FetchError> {
        match spec.protocol {
            crate::spec::Protocol::Rss => {
                let out = self.fetch(&spec.url).await?;
                Ok(parse_rss(&out.body))
            }
            crate::spec::Protocol::Atom => {
                let out = self.fetch(&spec.url).await?;
                Ok(parse_atom(&out.body))
            }
            crate::spec::Protocol::RestJson | crate::spec::Protocol::Csv => {
                // Both families are fetched here; JSON routes map to entries
                // via extractors, CSV routes produce one synthetic entry for
                // the latest observation (see `parse_csv_last_entry`).
                let out = self.fetch(&spec.url).await?;
                if spec.protocol == crate::spec::Protocol::Csv {
                    return Ok(parse_csv_last_entry(&out.body, &spec.url));
                }
                let json: serde_json::Value = serde_json::from_str(&out.body)
                    .map_err(|_| FetchError::InvalidUrl(spec.url.clone()))?;
                Ok(parse_json_items(
                    &json,
                    spec.extractors.items_path.as_deref(),
                    spec.extractors.title_field.as_deref().unwrap_or("title"),
                    spec.extractors.url_field.as_deref().unwrap_or("url"),
                    spec.extractors
                        .published_field
                        .as_deref()
                        .unwrap_or("published"),
                ))
            }
            other => Err(FetchError::UnsupportedProtocol(other)),
        }
    }
}

impl Default for Fetcher {
    fn default() -> Self {
        // Builder failure here would be a TLS runtime misconfiguration; the
        // constructor surfaces it as a Result instead.
        Self::new().expect("reqwest client with rustls builds")
    }
}

/// Builds one synthetic entry for the last CSV observation.
pub fn parse_csv_last_entry(csv: &str, source_url: &str) -> Vec<FeedEntry> {
    match last_csv_points(csv, 1).pop() {
        Some(SeriesPoint { date, value }) => vec![FeedEntry {
            title: format!("{source_url} {date}={value}"),
            link: source_url.to_string(),
            published: date,
        }],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_item_builder_hashes_stably() {
        let b = RawItemBuilder::new("fred", "C01");
        let a = b
            .build(
                "CPI report",
                "https://fred.stlouisfed.org/series/CPIAUCSL",
                "2026-11-26",
                "{}",
            )
            .unwrap();
        let c = b
            .build(
                "  CPI report  ",
                "https://fred.stlouisfed.org/series/CPIAUCSL",
                "2026-11-26",
                "{}",
            )
            .unwrap();
        assert_eq!(a.id, c.id, "trim must not change the hash");
        assert_eq!(a.id.len(), 16);
        assert_eq!(a.domain, "stlouisfed.org"); // eTLD+1 of fred.stlouisfed.org
        assert_eq!(a.site_id, "fred");
        assert_eq!(a.category, "C01");
        // Different content -> different hash.
        let d = b
            .build(
                "CPI report2",
                "https://fred.stlouisfed.org/series/CPIAUCSL",
                "2026-11-26",
                "{}",
            )
            .unwrap();
        assert_ne!(a.id, d.id);
    }

    #[test]
    fn csv_series_parses_and_tails() {
        let csv =
            "observation_date,SP500\n2026-11-24,6700.1\n2026-11-25,6710.2\n\n2026-11-26,6720.3\n";
        let all = parse_csv_series(csv);
        assert_eq!(all.len(), 3);
        assert_eq!(
            all[0],
            SeriesPoint {
                date: "2026-11-24".into(),
                value: "6700.1".into()
            }
        );
        let tail = last_csv_points(csv, 2);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[1].date, "2026-11-26");
        assert_eq!(last_csv_points("", 3).len(), 0);
    }

    #[test]
    fn csv_last_entry_synthesizes_feed_entry() {
        let csv = "observation_date,SP500\n2026-11-25,6710.2\n2026-11-26,6720.3\n";
        let entries = parse_csv_last_entry(
            csv,
            "https://fred.stlouisfed.org/graph/fredgraph.csv?id=SP500",
        );
        assert_eq!(entries.len(), 1);
        assert!(entries[0].title.contains("2026-11-26=6720.3"));
        assert_eq!(entries[0].published, "2026-11-26");
    }

    #[test]
    fn json_items_parse_with_path_and_fields() {
        let json: serde_json::Value = serde_json::from_str(
            r#"{"meta": {"results": [
                {"title": "SCFI 1234", "url": "https://en.sse.net.cn/x", "published": "2026-11-26"},
                {"title": "no url", "published": "2026-11-26"}
            ]}}"#,
        )
        .unwrap();
        let items = parse_json_items(&json, Some("meta.results"), "title", "url", "published");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "SCFI 1234");
        assert_eq!(items[0].link, "https://en.sse.net.cn/x");
        // Missing path yields empty.
        assert!(parse_json_items(&json, Some("nope.path"), "title", "url", "published").is_empty());
        // Top-level array without a path.
        let arr: serde_json::Value =
            serde_json::from_str(r#"[{"title": "t", "url": "u"}]"#).unwrap();
        assert_eq!(
            parse_json_items(&arr, None, "title", "url", "published").len(),
            1
        );
    }

    #[test]
    fn json_path_walks_nested_fields() {
        let json: serde_json::Value =
            serde_json::from_str(r#"{"a": {"b": {"c": [1, 2]}}}"#).unwrap();
        let node = json_path(&json, "a.b.c").unwrap();
        assert_eq!(node.as_array().unwrap().len(), 2);
        assert!(json_path(&json, "a.x.c").is_none());
    }

    #[test]
    fn rss_parses_items_with_cdata() {
        let xml = r#"<rss version="2.0"><channel>
            <title>Feed</title>
            <item>
                <title><![CDATA[반도체 수출 급증]]></title>
                <link>https://example.com/a?x=1</link>
                <pubDate>Thu, 26 Nov 2026 09:00:00 GMT</pubDate>
            </item>
            <item>
                <title>두번째 기사</title>
                <link>https://example.com/b</link>
                <pubDate>Thu, 26 Nov 2026 10:00:00 GMT</pubDate>
            </item>
        </channel></rss>"#;
        let items = parse_rss(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "반도체 수출 급증");
        assert_eq!(items[0].link, "https://example.com/a?x=1");
        assert_eq!(items[1].published, "Thu, 26 Nov 2026 10:00:00 GMT");
    }

    #[test]
    fn atom_parses_entries() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry>
                <title>TrendForce DRAM update</title>
                <link rel="alternate" href="https://trendforce.com/news/1"/>
                <link rel="self" href="https://trendforce.com/self/1"/>
                <published>2026-11-26T08:00:00Z</published>
            </entry>
        </feed>"#;
        let entries = parse_atom(xml);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].link, "https://trendforce.com/news/1");
        assert_eq!(entries[0].published, "2026-11-26T08:00:00Z");
    }

    #[test]
    fn decode_xml_text_unwraps_cdata_and_entities() {
        assert_eq!(decode_xml_text("<![CDATA[가 & 나]]>"), "가 & 나");
        assert_eq!(decode_xml_text("A &amp; B"), "A & B");
        assert_eq!(decode_xml_text("&lt;tag&gt;"), "<tag>");
        assert_eq!(decode_xml_text("  여러   칸  "), "여러 칸");
    }

    #[tokio::test]
    async fn fetch_rejects_non_http_schemes() {
        let f = Fetcher::new().unwrap();
        let err = f.fetch("file:///etc/passwd").await.unwrap_err();
        assert!(matches!(err, FetchError::InvalidUrl(_)));
        let err = Fetcher::validate_url("not a url").unwrap_err();
        assert!(matches!(err, FetchError::InvalidUrl(_)));
    }

    #[tokio::test]
    async fn fetch_unroutable_host_fails_cleanly() {
        // Offline-safe: .invalid TLD is guaranteed unresolvable (RFC 2606).
        let f = Fetcher::new().unwrap();
        let result = f.fetch("https://host.invalid/feed").await;
        assert!(result.is_err(), "unresolvable host must error, not panic");
    }

    #[test]
    fn default_fetcher_constructs() {
        let _ = Fetcher::default();
    }
}
