//! Lightweight RSS 2.0 / Atom XML wrapper.
//!
//! Korean/US press feeds (`c09_*_rss`, `c02_*_rss`) share the `<item>`
//! shape; Atom feeds use `<entry>`. Extraction is string-based (no XML
//! crate in the dependency list), which is enough for well-formed feeds
//! and degrades to [`ParseError::Malformed`] on anything else.

use crate::{ParseError, ParsedSignal};

/// Extracts the text content of the first `<tag>…</tag>` (optionally
/// namespaced, e.g. `<dc:creator>`).
fn element(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let open_alt = format!("<{tag} ");
    let start = match (xml.find(&open), xml.find(&open_alt)) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let after = &xml[start..];
    let gt = after.find('>')?;
    let rest = &after[gt + 1..];
    let close = format!("</{tag}>");
    let end = rest.find(&close)?;
    Some(unescape_xml(rest[..end].trim()))
}

/// All block contents of `<tag>…</tag>` occurrences.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        match after.find(&close) {
            Some(end) => {
                out.push(&after[..end]);
                rest = &after[end + close.len()..];
            }
            None => break,
        }
    }
    out
}

/// Resolves the basic XML entities feeds use.
fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Strips CDATA wrappers and HTML tags from an item body.
fn clean_text(s: &str) -> String {
    let s = s
        .trim_start_matches("<![CDATA[")
        .trim_end_matches("]]>")
        .trim();
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parses an RSS 2.0 or Atom feed into signals.
pub fn parse_rss(xml: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let trimmed = xml.trim_start();
    if !trimmed.starts_with("<?xml") && !trimmed.starts_with('<') {
        return Err(ParseError::Malformed("not an xml document".to_string()));
    }
    if is_soft_error_xml(xml) {
        return Err(ParseError::SoftErrorPage("rss feed".to_string()));
    }
    // Atom vs RSS: prefer whichever has entries.
    let item_blocks = elements(xml, "item");
    let entry_blocks = elements(xml, "entry");
    if !entry_blocks.is_empty() && entry_blocks.len() >= item_blocks.len() {
        return entries_to_signals(&entry_blocks, AtomOrRss::Atom);
    }
    if item_blocks.is_empty() {
        return Err(ParseError::Malformed(
            "no <item> or <entry> elements".into(),
        ));
    }
    entries_to_signals(&item_blocks, AtomOrRss::Rss)
}

/// Feed flavor.
enum AtomOrRss {
    /// RSS 2.0 `<item>`.
    Rss,
    /// Atom `<entry>`.
    Atom,
}

fn entries_to_signals(blocks: &[&str], kind: AtomOrRss) -> Result<Vec<ParsedSignal>, ParseError> {
    let mut out = Vec::new();
    for block in blocks {
        let (title_tag, link, date_tag, desc_tag) = match kind {
            AtomOrRss::Rss => ("title", link_href(block), "pubDate", "description"),
            AtomOrRss::Atom => ("title", link_href(block), "updated", "summary"),
        };
        let title = element(block, title_tag)
            .map(|t| clean_text(&t))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let description = element(block, desc_tag)
            .or_else(|| element(block, "content"))
            .map(|d| clean_text(&d))
            .unwrap_or_default();
        let published = element(block, date_tag).unwrap_or_default();
        // Wire-service keyword polarity keeps dedup scoring informative.
        let polarity = rss_polarity(&title);
        out.push(ParsedSignal {
            title: title.clone(),
            url: link,
            published_at: rfc2822_to_iso(&published),
            ticker_hints: Vec::new(),
            polarity_hint: polarity,
            summary: if description.is_empty() {
                title.clone()
            } else {
                description
            },
            payload_json: serde_json::json!({
                "title": title,
                "published_raw": published,
            })
            .to_string(),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("no feed items with titles".into()));
    }
    Ok(out)
}

/// `<link href="…"/>` (Atom) or `<link>…</link>` (RSS).
fn link_href(block: &str) -> String {
    // Atom: <link rel="alternate" href="…"/> — take the first href.
    if let Some(pos) = block.find("<link") {
        let after = &block[pos..];
        if let Some(hpos) = after.find("href=") {
            let rest = &after[hpos + 5..];
            let quote = rest.chars().next();
            if let Some(q @ ('"' | '\'')) = quote {
                let rest = &rest[1..];
                if let Some(end) = rest.find(q) {
                    return unescape_xml(rest[..end].trim());
                }
            }
        }
    }
    element(block, "link").unwrap_or_default()
}

/// Detects soft error pages served as HTML where RSS was expected
/// (`c08_fsc_rss` returns a 404 HTML page with status 200).
fn is_soft_error_xml(xml: &str) -> bool {
    let head = &xml[..xml.len().min(2048)];
    head.contains("404 Not Found")
        || head.contains("Access Denied")
        || head.contains("<html")
            && !head.contains("<item")
            && !head.contains("<entry")
            && head.contains("<title>")
            && (head.contains("Error") || head.contains("error") || head.contains("Not Found"))
}

/// Keyword polarity for wire headlines (English + Korean).
fn rss_polarity(title: &str) -> f64 {
    let lower = title.to_lowercase();
    if lower.contains("plunge")
        || lower.contains("crash")
        || lower.contains("bankrupt")
        || title.contains("급락")
        || title.contains("폭락")
        || title.contains("부도")
        || title.contains("유상증자")
    {
        return -0.8;
    }
    if lower.contains("surge")
        || lower.contains("record high")
        || lower.contains("rally")
        || title.contains("급등")
        || title.contains("상한가")
        || title.contains("수주")
    {
        return 0.7;
    }
    0.0
}

/// `Tue, 27 Nov 2026 09:00:00 +0900` -> `2026-11-27T09:00` (best effort).
fn rfc2822_to_iso(s: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 5 {
        let day = parts[1];
        let mon = MONTHS.iter().position(|m| *m == parts[2]);
        let year = parts[3];
        let time = parts[4];
        if let (Some(mi), Ok(d)) = (mon, day.parse::<u32>()) {
            if year.len() == 4 {
                let hhmm: String = time.chars().take(5).collect();
                return format!("{year}-{:02}-{d:02}T{hhmm}", mi + 1);
            }
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RSS 2.0 shape (한경/매일/이데일리 실측 공통).
    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
<title>한국경제 전체뉴스</title>
<item><title>반도체 수주 급등…KOSPI 상한가</title><link>https://www.hankyung.com/a</link><description><![CDATA[<p>반도체 업황이 개선되고 있다.</p>]]></description><pubDate>Thu, 27 Nov 2026 09:00:00 +0900</pubDate></item>
<item><title>유상증자 결정</title><link>https://www.mk.co.kr/b</link><description>회사가 유상증자를 결정했다.</description><pubDate>Thu, 26 Nov 2026 10:00:00 +0900</pubDate></item>
</channel></rss>"#;

    /// Atom shape.
    const ATOM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
<title>TrendForce</title>
<entry><title>DRAM prices surge in 4Q26</title><link rel="alternate" href="https://www.trendforce.com/news/1.html"/><updated>2026-11-27T00:00:00Z</updated><summary>Memory prices are rising.</summary></entry>
</feed>"#;

    #[test]
    fn parses_rss_items() {
        let out = parse_rss(RSS).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "반도체 수주 급등…KOSPI 상한가");
        assert_eq!(out[0].url, "https://www.hankyung.com/a");
        assert_eq!(out[0].published_at, "2026-11-27T09:00");
        assert!(out[0].polarity_hint > 0.0);
        // CDATA + HTML stripped
        assert!(out[0].summary.contains("반도체 업황"));
        assert_eq!(out[1].polarity_hint, -0.8);
    }

    #[test]
    fn parses_atom_entries() {
        let out = parse_rss(ATOM).expect("ok");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "DRAM prices surge in 4Q26");
        assert_eq!(out[0].url, "https://www.trendforce.com/news/1.html");
        // Atom `updated` is already ISO-8601; passthrough keeps precision.
        assert_eq!(out[0].published_at, "2026-11-27T00:00:00Z");
        assert!(out[0].polarity_hint > 0.0);
    }

    #[test]
    fn rejects_non_xml_and_empty_feeds() {
        assert!(parse_rss("plain text").is_err());
        assert!(parse_rss("<?xml version=\"1.0\"?><rss><channel></channel></rss>").is_err());
    }

    #[test]
    fn detects_html_error_page() {
        let html_error =
            "<html><head><title>Error - 404 Not Found</title></head><body></body></html>";
        let err = parse_rss(html_error).unwrap_err();
        assert!(matches!(err, ParseError::SoftErrorPage(_)));
    }
}
