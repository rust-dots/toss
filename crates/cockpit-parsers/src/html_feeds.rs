//! UTF-8 HTML board parsers: korea.kr, TrendForce, FSC, MOEF.
//!
//! Real samples:
//! - `rea-evidence/korea_gov_dom2.html` (`pressReleaseView.do?newsId=…`
//!   list items with `strong` title, `span.lead`, `span.source` date/dept),
//! - `rea-evidence/korea_gov_dom.html` — a real
//!   `<title>정책브리핑 - Error</title>` soft-error page,
//! - `rea-evidence/trendforce_dom.html` (`/presscenter/news/YYYYMMDD-<id>.html`
//!   `h3 a.title-link` + `h4` date, reCAPTCHA script untouched),
//! - `rea-evidence/jonghwan_kr_finance_press.evidence.json` — FSC
//!   `/no010101/<id>` + `div.day`, MOEF `fn_egov_select('MOSF_<id>')`.

use crate::quality;
use crate::{ParseError, ParsedSignal};

/// Detects soft error pages that must abort the poll (fail-soft).
///
/// Real shapes: `<title>정책브리핑 - Error</title>` (korea.kr),
/// `<title>Error</title>` (egov), `404 Not Found`, `Access Denied`.
pub fn is_soft_error_page(html: &str) -> bool {
    let title = html_title(html).unwrap_or_default();
    if title.contains("Error") || title.contains("404") || title.contains("Not Found") {
        return true;
    }
    let mut end = html.len().min(4096);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let head = &html[..end];
    head.contains("404 Not Found")
        || head.contains("Access Denied")
        || head.contains("ERROR: The requested URL could not be retrieved")
}

/// Extracts `<title>…</title>`.
fn html_title(html: &str) -> Option<String> {
    let start = html.find("<title>")? + "<title>".len();
    let end = html[start..].find("</title>")? + start;
    Some(html[start..end].trim().to_string())
}

/// Extracts `href="…"` values (kept for potential reuse).
#[allow(dead_code)]
fn hrefs(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("href=") {
        let after = &rest[pos + 5..];
        let quote = match after.chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => {
                rest = &after[1..];
                continue;
            }
        };
        let rest2 = &after[1..];
        match rest2.find(quote) {
            Some(end) => {
                out.push(rest2[..end].to_string());
                rest = &rest2[end + 1..];
            }
            None => break,
        }
    }
    out
}

/// Strips HTML tags and unescapes entities.
fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut depth = 0usize;
    for c in html.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Converts `2026.11.27` (korea.kr) into `2026-11-27`.
fn dots_to_dashes(s: &str) -> String {
    s.trim_end_matches('.').replace('.', "-")
}

// ---------------------------------------------------------------------------
// korea.kr press release list
// ---------------------------------------------------------------------------

/// Parses the korea.kr `/briefing/pressReleaseList.do` list page.
///
/// Items: `<li><a href="/briefing/pressReleaseView.do?newsId=…">
/// <span class="text"><strong>제목</strong><span class="lead">요약</span>
/// <span class="source"><span>YYYY.MM.DD</span><span>부처</span></span>…`.
pub fn parse_korea_gov_press_html(html: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    if is_soft_error_page(html) {
        return Err(ParseError::SoftErrorPage("korea.kr".to_string()));
    }
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("pressReleaseView.do?newsId=") {
        // Item block runs to the matching </li>.
        let after = &rest[pos..];
        let end = match after.find("</li>") {
            Some(e) => e,
            None => break,
        };
        let block = &after[..end];
        rest = &after[end + 5..];

        let news_id: String = block
            .find("newsId=")
            .and_then(|p| {
                let s = &block[p + 7..];
                let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    None
                } else {
                    Some(digits)
                }
            })
            .unwrap_or_default();
        if news_id.is_empty() {
            continue;
        }
        let title = block
            .find("<strong")
            .and_then(|p| {
                let s = &block[p..];
                let gt = s.find('>')?;
                let e = s[gt + 1..].find("</strong>")?;
                Some(strip_tags(&s[gt + 1..gt + 1 + e]))
            })
            .unwrap_or_default();
        let lead = block
            .find("class=\"lead")
            .and_then(|p| {
                let s = &block[p..];
                let gt = s.find('>')?;
                let e = s[gt + 1..].find("</span>")?;
                Some(strip_tags(&s[gt + 1..gt + 1 + e]))
            })
            .unwrap_or_default();
        let (date, dept) = block
            .find("class=\"source\"")
            .and_then(|p| {
                let s = &block[p..];
                // Two spans: date then department.
                let d = s.find('>')?;
                let ds = &s[d + 1..];
                let de = ds.find("</span>")?;
                let date = strip_tags(&ds[..de]);
                let rest_s = &ds[de + 7..];
                let dept = rest_s
                    .find('>')
                    .and_then(|p2| {
                        let rs = &rest_s[p2 + 1..];
                        rs.find("</span>").map(|e2| strip_tags(&rs[..e2]))
                    })
                    .unwrap_or_default();
                Some((date, dept))
            })
            .unwrap_or_default();
        if quality::is_noise_headline(&title) {
            continue;
        }
        let text = format!("{title} {lead}");
        out.push(ParsedSignal {
            title: title.clone(),
            url: format!("https://www.korea.kr/briefing/pressReleaseView.do?newsId={news_id}"),
            published_at: dots_to_dashes(&date),
            ticker_hints: quality::extract_ticker_hints(&text),
            polarity_hint: quality::estimate_polarity(&text),
            summary: if lead.is_empty() { title } else { lead },
            payload_json: serde_json::json!({
                "news_id": news_id,
                "department": dept,
                "date": date,
            })
            .to_string(),
        });
    }
    if out.is_empty() && !html.contains("pressReleaseView.do") {
        return Err(ParseError::Malformed(
            "no press items in korea.kr html".to_string(),
        ));
    }
    Ok(out)
}

/// Keyword polarity for government press titles (kept for reference;
/// the quality layer now drives polarity).
#[allow(dead_code)]
fn gov_press_polarity(title: &str) -> f64 {
    if title.contains("긴급") || title.contains("점검회의") {
        return -0.2;
    }
    if title.contains("지원") || title.contains("투자") || title.contains("확대") {
        return 0.2;
    }
    0.0
}

// ---------------------------------------------------------------------------
// TrendForce press center
// ---------------------------------------------------------------------------

/// Parses the TrendForce press-center list (`/presscenter/news`).
///
/// Items: `h3 > a.title-link` with `href=/presscenter/news/YYYYMMDD-<id>.html`
/// plus an `h4 > strong` date (`27 November 2026`). The reCAPTCHA
/// script/form on the page is intentionally untouched.
pub fn parse_trendforce_news_html(html: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    if is_soft_error_page(html) {
        return Err(ParseError::SoftErrorPage("trendforce.com".to_string()));
    }
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("/presscenter/news/") {
        let after = &rest[pos..];
        // Link must match /presscenter/news/YYYYMMDD-<id>.html
        let link = match take_link(after) {
            Some(l) => l,
            None => {
                rest = &after["/presscenter/news/".len()..];
                continue;
            }
        };
        // Item block to the next <p> end (title + date live before it).
        let block_end = after.find("</p>").unwrap_or(after.len().min(3000));
        let block = &after[..block_end];
        let title = block
            .find("<strong")
            .and_then(|p| {
                let s = &block[p..];
                let gt = s.find('>')?;
                let e = s[gt + 1..].find("</strong>")?;
                Some(strip_tags(&s[gt + 1..gt + 1 + e]))
            })
            .unwrap_or_default();
        let date = block
            .find("<h4")
            .and_then(|p| {
                let s = &block[p..];
                let gt = s.find('>')?;
                let e = s[gt + 1..].find("</h4>")?;
                Some(strip_tags(&s[gt + 1..gt + 1 + e]))
            })
            .unwrap_or_default();
        if !title.is_empty() && !out.iter().any(|s: &ParsedSignal| s.url == full_url(&link)) {
            out.push(ParsedSignal {
                title: title.clone(),
                url: full_url(&link),
                published_at: trendforce_date(&date, &link),
                ticker_hints: quality::extract_ticker_hints(&title),
                polarity_hint: quality::estimate_polarity(&title),
                summary: title,
                payload_json: serde_json::json!({
                    "slug": link,
                    "date_raw": date,
                })
                .to_string(),
            });
        }
        rest = &after[link.len()..];
    }
    if out.is_empty() {
        return Err(ParseError::Malformed(
            "no presscenter links in trendforce html".to_string(),
        ));
    }
    Ok(out)
}

/// Takes `/presscenter/news/YYYYMMDD-<id>.html` if it starts with one.
fn take_link(s: &str) -> Option<String> {
    let after = &s["/presscenter/news/".len()..];
    let end = after.find(".html")?;
    let slug = &after[..end];
    let (date, id) = slug.split_once('-')?;
    if date.len() != 8 || !date.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("/presscenter/news/{slug}.html"))
}

fn full_url(link: &str) -> String {
    format!("https://www.trendforce.com{link}")
}

/// `27 November 2026` -> `2026-11-27`; falls back to the slug date.
fn trendforce_date(raw: &str, link: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() == 3 {
        if let Some(mi) = MONTHS.iter().position(|m| *m == parts[1]) {
            if let (Ok(d), Ok(y)) = (parts[0].parse::<u32>(), parts[2].parse::<u32>()) {
                return format!("{y}-{:02}-{d:02}", mi + 1);
            }
        }
    }
    // Fallback: YYYYMMDD from the slug.
    let slug = link.trim_start_matches("/presscenter/news/");
    if slug.len() >= 8 {
        let d = &slug[..8];
        if d.chars().all(|c| c.is_ascii_digit()) {
            return format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8]);
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// FSC board (/no010101)
// ---------------------------------------------------------------------------

/// Parses the FSC press board (`https://www.fsc.go.kr/no010101`).
///
/// Items: `a[href='/no010101/<id>'][title=제목]` + sibling `div.day`
/// (`YYYY-MM-DD`) per `jonghwan_kr_finance_press.evidence.json`.
pub fn parse_fsc_board_html(html: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    if is_soft_error_page(html) {
        return Err(ParseError::SoftErrorPage("fsc.go.kr".to_string()));
    }
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = find_fsc_link(rest) {
        let after = &rest[pos..];
        let id = take_fsc_id(after)?;
        // Title from the anchor's title attribute.
        let title = attr_value(after, "title").unwrap_or_default();
        // Date: nearest div.day inside the same item block.
        let block_end = after.find("</li>").unwrap_or(after.len().min(2500));
        let date = div_day(&after[..block_end]).unwrap_or_default();
        let url = format!("https://www.fsc.go.kr/no010101/{id}");
        if !title.is_empty() && !out.iter().any(|s: &ParsedSignal| s.url == url) {
            out.push(ParsedSignal {
                title: title.clone(),
                url,
                published_at: date,
                ticker_hints: quality::extract_ticker_hints(&title),
                polarity_hint: quality::estimate_polarity(&title),
                summary: title,
                payload_json: serde_json::json!({ "post_id": id }).to_string(),
            });
        }
        rest = &after[id.len() + "/no010101/".len()..];
    }
    if out.is_empty() {
        return Err(ParseError::Malformed(
            "no /no010101/ links in fsc html".to_string(),
        ));
    }
    Ok(out)
}

/// Finds the next `href="…/no010101/<digits>…"` occurrence.
fn find_fsc_link(html: &str) -> Option<usize> {
    let mut search = 0usize;
    while let Some(pos) = html[search..].find("/no010101/") {
        let abs = search + pos;
        // Must be a href and followed by digits: `href="/no010101/…`
        // means the quote is at abs-1, `=` at abs-2, so the prefix starts
        // at abs-6.
        let after_href = &html[abs.saturating_sub(6)..];
        if after_href.starts_with("href=\"") || after_href.starts_with("href='") {
            let digits_pos = abs + "/no010101/".len();
            let after = &html[digits_pos..];
            if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return Some(abs);
            }
        }
        search = abs + "/no010101/".len();
    }
    None
}

/// Takes the numeric post id right after `/no010101/`.
fn take_fsc_id(s: &str) -> Result<String, ParseError> {
    let after = &s["/no010101/".len()..];
    let id: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    if id.is_empty() {
        return Err(ParseError::Malformed("bad fsc post id".to_string()));
    }
    Ok(id)
}

/// Value of `name="value"` / `name='value'` at the start of `s`.
fn attr_value(s: &str, name: &str) -> Option<String> {
    let pat = format!("{name}=");
    let pos = s.find(&pat)?;
    let rest = &s[pos + pat.len()..];
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &rest[1..];
    let stop = rest.find(quote)?;
    Some(strip_tags(rest[..stop].trim()))
}

/// First `div.day` content (`YYYY-MM-DD`) in the block.
fn div_day(block: &str) -> Option<String> {
    let pos = block.find("class=\"day\"")?;
    let after = &block[pos..];
    let gt = after.find('>')?;
    let rest = &after[gt + 1..];
    let end = rest.find('<')?;
    Some(rest[..end].trim().to_string())
}

// ---------------------------------------------------------------------------
// MOEF board (nesdta.do)
// ---------------------------------------------------------------------------

/// Parses the MOEF press board
/// (`https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100`).
///
/// Items: `h3 > a[onclick=fn_egov_select('MOSF_<id>')]` with the title as
/// anchor text and `div.boardInfo span.date` (`YYYY.MM.DD.`). The onclick
/// id may be single- or double-quoted (real pages use single quotes).
/// Detail pages are JS form posts, so list title/date are the only
/// signals (per the route spec's `moef_route.note`).
pub fn parse_moef_board_html(html: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    if is_soft_error_page(html) {
        return Err(ParseError::SoftErrorPage("moef.go.kr".to_string()));
    }
    let marker = "fn_egov_select(";
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find(marker) {
        let after = &rest[pos + marker.len()..];
        // Quoted id: 'MOSF_<digits>' or &quot;MOSF_<digits>&quot;.
        let id_start = match after.find("MOSF_") {
            Some(p) => p + "MOSF_".len(),
            None => {
                rest = after;
                continue;
            }
        };
        let id: String = after[id_start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if id.is_empty() {
            rest = &after[id_start..];
            continue;
        }
        // Anchor text ends at </a>.
        let anchor_end = match after.find("</a>") {
            Some(e) => e,
            None => break,
        };
        // Title: text after the onclick close until </a>; strip tags.
        let onclick_end = after[id_start + id.len()..]
            .find(')')
            .map(|p| id_start + id.len() + p)
            .unwrap_or(anchor_end);
        let title_start = after[onclick_end..].find('>').map(|p| onclick_end + p + 1);
        let title = match title_start {
            Some(ts) if ts < anchor_end => strip_tags(&after[ts..anchor_end]),
            _ => String::new(),
        };
        // Date: nearest span.date within the row block.
        let block_end = after.find("</tr>").unwrap_or(after.len().min(2500));
        let date = span_date(&after[..block_end]).unwrap_or_default();
        let url = format!(
            "https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028\
             &menuNo=4010100&nttId={id}"
        );
        if !title.is_empty() && !out.iter().any(|s: &ParsedSignal| s.url == url) {
            out.push(ParsedSignal {
                title: title.clone(),
                url,
                published_at: dots_to_dashes(&date),
                ticker_hints: quality::extract_ticker_hints(&title),
                polarity_hint: quality::estimate_polarity(&title),
                summary: title,
                payload_json: serde_json::json!({ "ntt_id": id, "date_raw": date }).to_string(),
            });
        }
        rest = &after[anchor_end + 4..];
    }
    if out.is_empty() {
        return Err(ParseError::Malformed(
            "no fn_egov_select items in moef html".to_string(),
        ));
    }
    Ok(out)
}

/// First `span.date` / `span class="date"` content in the block.
fn span_date(block: &str) -> Option<String> {
    let pos = block.find("date")?;
    let after = &block[pos..];
    let gt = after.find('>')?;
    let rest = &after[gt + 1..];
    let end = rest.find('<')?;
    let raw = rest[..end].trim();
    if raw.contains('.') && raw.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        Some(raw.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// korea.kr soft-error page (real capture `korea_gov_dom.html`).
    const KOREA_ERROR: &str = "<!DOCTYPE html><html lang=\"ko\"><head>\
<title>정책브리핑 - Error</title></head><body>오류</body></html>";

    /// korea.kr list shape from `korea_gov_dom2.html` (2026-11-27).
    const KOREA_LIST: &str = r#"<div class="list_type"><ul>
<li>
<a href="/briefing/pressReleaseView.do?newsId=156791248&amp;pageIndex=1&amp;repCodeType=&amp;repCode=&amp;startDate=2025-11-27&amp;endDate=2026-11-27&amp;srchWord=&amp;period=">
<span class="text">
<strong style="overflow-wrap: break-word;">제5회 K-디지털 그랜드 챔피언십 개최</strong>
<span class="lead" style="overflow-wrap: break-word;">
K-디지털 그랜드 챔피언십 관련 보도자료 내용입니다.
</span>
<span class="source">
<span>2026.11.27</span>
<span>과학기술정보통신부</span>
</span>
</span>
</a>
</li>
<li>
<a href="/briefing/pressReleaseView.do?newsId=156791247&amp;pageIndex=1">
<span class="text">
<strong>반도체 칩 경진대회 개최</strong>
<span class="lead is-truncated">학생들이 설계한 실물 칩 전시</span>
<span class="source">
<span>2026.11.26</span>
<span>과학기술정보통신부</span>
</span>
</span>
</a>
</li>
</ul></div>"#;

    /// TrendForce list shape from `trendforce_dom.html` (2026-11-27).
    const TREND_LIST: &str = r#"<div class="list-items text-left">
<div class="list-item">
<div class="row">
<div class="col-md-12 margin-t-20 padding-l-r-15">
<h3 class="font-size-18"><a class="title-link" href="/presscenter/news/20261127-13327.html"><strong>Limited Demand Visibility and Growing Supply Chain Caution Heighten Risk of DRAM Contract Price Declines in 2028, Says TrendForce</strong></a></h3>
<h4 class="font-size-16 color-green margin-t-10"><strong>27 November 2026</strong></h4>
<p class="font-size-16">
TrendForce findings indicate supply chain participants have been reassessing.
</p>
</div>
</div>
</div>
<div class="list-item">
<h3 class="font-size-18"><a class="title-link" href="/presscenter/news/20261126-13324.html"><strong>Global NEV Sales Rise 7.6% YoY in 3Q26, Says TrendForce</strong></a></h3>
<h4 class="font-size-16 color-green margin-t-10"><strong>26 November 2026</strong></h4>
<p class="font-size-16">NEV sales details.</p>
</div>
</div>"#;

    /// FSC list shape per `jonghwan_kr_finance_press.evidence.json`.
    const FSC_LIST: &str = r#"<div class="board-list-wrap"><ul>
<li>
<div class="inner">
<div class="cont">
<div class="subject"><a href="/no010101/88261?srchCtgry=&amp;curPage=" title="2026년도 금융회사 지역재투자 평가결과 발표">2026년도 금융회사 지역재투자 평가결과 발표</a></div>
<div class="day">2026-11-27</div>
</div>
</div>
</li>
<li>
<div class="inner">
<div class="cont">
<div class="subject"><a href="/no010101/88256?srchCtgry=" title="금융시장 동향 및 증시안정조치 진행상황 점검">금융시장 동향 및 증시안정조치 진행상황 점검</a></div>
<div class="day">2026-11-27</div>
</div>
</div>
</li>
</ul></div>"#;

    /// MOEF list shape per `jonghwan_moef_nesdta_result.json`. Uses
    /// `r##"…"##` because the markup contains `"#` inside attributes.
    const MOEF_LIST: &str = r##"<ul class="boardType3 explnList">
<li>
<h3><a href="#" onclick="fn_egov_select('MOSF_000000000080084');return false;">시장상황점검회의 개최</a></h3>
<div class="boardInfo">
<span class="date">2026.11.27.</span>
<span class="hit">123</span>
</div>
</li>
<li>
<h3><a href="#" onclick="fn_egov_select('MOSF_000000000080066');return false;">「한중일 및 아세안+3 재무차관 회의」 참석 결과</a></h3>
<div class="boardInfo">
<span class="date">2026.11.26.</span>
</div>
</li>
</ul>"##;

    #[test]
    fn detects_policy_briefing_error_title() {
        assert!(is_soft_error_page(KOREA_ERROR));
    }

    #[test]
    fn detects_plain_error_and_404_titles() {
        assert!(is_soft_error_page("<html><title>Error</title></html>"));
        assert!(is_soft_error_page(
            "<html><title>404 Not Found</title></html>"
        ));
        assert!(is_soft_error_page(
            "<html><body>Access Denied</body></html>"
        ));
    }

    #[test]
    fn normal_page_is_not_soft_error() {
        assert!(!is_soft_error_page(
            "<html><title>보도자료 | 대한민국 정책브리핑</title></html>"
        ));
    }

    /// Regression: a normal page whose 3-byte '한' straddles the
    /// 4096-byte head slice panicked with
    /// `byte index 4096 is not a char boundary`. The head cut must
    /// round down to a char boundary instead.
    #[test]
    fn korean_char_across_4096_boundary_is_not_soft_error() {
        let mut html = String::from("<html><body><p>");
        // Pad so '한' (3 bytes) starts at byte 4095 and spans the cut.
        while html.len() < 4095 {
            html.push('a');
        }
        html.push('한');
        assert!(!html.is_char_boundary(4096));
        html.push_str("</p><p>정상 보도자료 본문입니다.</p></body></html>");
        assert!(!is_soft_error_page(&html));
    }

    #[test]
    fn korea_gov_error_is_parse_error() {
        let err = parse_korea_gov_press_html(KOREA_ERROR).unwrap_err();
        assert!(matches!(err, ParseError::SoftErrorPage(_)));
    }

    #[test]
    fn korea_gov_list_parses() {
        let out = parse_korea_gov_press_html(KOREA_LIST).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "제5회 K-디지털 그랜드 챔피언십 개최");
        assert_eq!(
            out[0].url,
            "https://www.korea.kr/briefing/pressReleaseView.do?newsId=156791248"
        );
        assert_eq!(out[0].published_at, "2026-11-27");
        assert!(out[0].summary.contains("보도자료 내용입니다"));
        assert!(out[0].payload_json.contains("과학기술정보통신부"));
        assert_eq!(out[1].published_at, "2026-11-26");
    }

    #[test]
    fn trendforce_list_parses_five_links() {
        let out = parse_trendforce_news_html(TREND_LIST).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].url,
            "https://www.trendforce.com/presscenter/news/20261127-13327.html"
        );
        assert_eq!(out[0].published_at, "2026-11-27");
        assert!(out[0].title.starts_with("Limited Demand Visibility"));
        assert_eq!(out[1].published_at, "2026-11-26");
    }

    #[test]
    fn trendforce_date_falls_back_to_slug() {
        let html = r#"<h3><a class="title-link" href="/presscenter/news/20261125-13321.html"><strong>Test Title Here</strong></a></h3><p>x</p>"#;
        let out = parse_trendforce_news_html(html).expect("ok");
        assert_eq!(out[0].published_at, "2026-11-25");
    }

    #[test]
    fn trendforce_rejects_bad_slugs() {
        let html = r#"<a href="/presscenter/news/Emerging Technologies">cat</a><h3><a class="title-link" href="/presscenter/news/20261125-13321.html"><strong>Real Item</strong></a></h3><p>x</p>"#;
        let out = parse_trendforce_news_html(html).expect("ok");
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn fsc_list_parses() {
        let out = parse_fsc_board_html(FSC_LIST).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].url, "https://www.fsc.go.kr/no010101/88261");
        assert_eq!(out[0].title, "2026년도 금융회사 지역재투자 평가결과 발표");
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[1].url, "https://www.fsc.go.kr/no010101/88256");
    }

    #[test]
    fn moef_list_parses() {
        let out = parse_moef_board_html(MOEF_LIST).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "시장상황점검회의 개최");
        assert!(out[0].url.contains("nttId=000000000080084"));
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[1].published_at, "2026-11-26");
    }

    #[test]
    fn malformed_pages_error_out() {
        assert!(parse_korea_gov_press_html("<html><body>empty</body></html>").is_err());
        assert!(parse_trendforce_news_html("<html><body>none</body></html>").is_err());
        assert!(parse_fsc_board_html("<html><body>none</body></html>").is_err());
        assert!(parse_moef_board_html("<html><body>none</body></html>").is_err());
    }
}
