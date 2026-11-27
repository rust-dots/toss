//! KRX KIND today-disclosure parsing (EUC-KR/CP949 HTML over POST).
//!
//! Real evidence:
//! - `rea-evidence/krx_kind.evidence.json#request-91/92` — exact POST form
//!   body captured from a real browser session
//!   (`method=searchTodayDisclosureSub&currentPageSize=15&...&selDate=2026-11-27&...`).
//! - `rea-evidence/jonghwan_krx_kind_post_probe_result2.json` — pure POST
//!   without Akamai tokens returns 200 OK with 15 rows, EUC-KR encoded.
//! - `rea-evidence/kind_today_dom.html` — DOM structure:
//!   `section.scrarea > table.list > tbody > tr#parkman` with
//!   `td.first.txc` (HH:MM), market icon `img.icn_t_*.gif[alt]`, company
//!   `a#companysum[title=회사명]`, disclosure
//!   `a[onclick=openDisclsViewer('rcept_no')][title=공시제목]`.

use encoding_rs::EUC_KR;

use crate::quality;
use crate::{ParseError, ParsedSignal};

/// Decodes an EUC-KR/CP949 byte payload lossily into UTF-8.
pub fn decode_cp949(bytes: &[u8]) -> String {
    let (cow, _encoding_used, _had_errors) = EUC_KR.decode(bytes);
    cow.into_owned()
}

/// Rebuilds the exact `searchTodayDisclosureSub` POST body observed in
/// `krx_kind.evidence.json#request-91/92`.
///
/// Field order and values are identical to the capture; only
/// `currentPageSize` and `selDate` are parameterized.
pub fn build_today_disclosure_body(date_yyyy_mm_dd: &str, page_size: usize) -> String {
    format!(
        "method=searchTodayDisclosureSub&currentPageSize={page_size}&pageIndex=1\
         &orderMode=0&orderStat=D&marketType=&forward=todaydisclosure_sub&searchMode=\
         &searchCodeType=&chose=S&todayFlag=Y&repIsuSrtCd=&kosdaqSegment=\
         &selDate={date_yyyy_mm_dd}&searchCorpName=&copyUrl="
    )
}

/// One parsed disclosure row.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct KindRow {
    /// Disclosure time `HH:MM` (KST).
    pub time: String,
    /// Company name.
    pub corp: String,
    /// Market/flag icons (`코스피`, `코스닥`, `코넥스`, `관리종목`, ...).
    pub market_flags: Vec<String>,
    /// Acceptance no (`rcept_no`, 14 digits) from the viewer onclick.
    pub rcept_no: String,
    /// Disclosure title.
    pub title: String,
}

/// Parses the KIND today-disclosure HTML (bytes may be EUC-KR or UTF-8).
pub fn parse_kind_today_html(bytes: &[u8]) -> Result<Vec<ParsedSignal>, ParseError> {
    let html = decode_kind_bytes(bytes);
    if is_soft_error(&html) {
        return Err(ParseError::SoftErrorPage("kind.krx.co.kr".to_string()));
    }
    let rows = extract_rows(&html);
    if rows.is_empty() {
        return Err(ParseError::Malformed(
            "no disclosure rows in KIND html".to_string(),
        ));
    }
    Ok(rows.iter().map(row_to_signal).collect())
}

/// Decodes KIND bytes: UTF-8 first (browser DOM capture), then EUC-KR
/// (the raw POST response is CP949 per the probe).
fn decode_kind_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => decode_cp949(bytes),
    }
}

/// KIND error shapes (Akamai block page, app error).
fn is_soft_error(html: &str) -> bool {
    html.contains("<title>Application Error")
        || html.contains("<title>Access Denied")
        || html.contains("Request unsuccessful. Incapsula")
}

/// Extracts disclosure rows from the DOM (string-slicing, no regex).
fn extract_rows(html: &str) -> Vec<KindRow> {
    let mut rows = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<tr") {
        let after = &rest[start..];
        let end = match after.find("</tr>") {
            Some(e) => start + e + 5,
            None => break,
        };
        let block = &rest[start..end];
        rest = &rest[end..];
        // Only data rows: a time cell followed by a company anchor.
        let time = match tag_value(block, "class=\"first txc\"") {
            Some(t) if t.len() == 5 && t.as_bytes()[2] == b':' => t,
            _ => continue,
        };
        let corp = attr_after(block, "id=\"companysum\"", "title").unwrap_or_default();
        let market_flags = market_flags(block);
        let (rcept_no, title) = disclosure_link(block).unwrap_or_default();
        rows.push(KindRow {
            time,
            corp,
            market_flags,
            rcept_no,
            title,
        });
    }
    rows
}

/// Collects market icon `alt` labels in order.
fn market_flags(block: &str) -> Vec<String> {
    let mut flags = Vec::new();
    let mut rest = block;
    while let Some(pos) = rest.find("icn_t_") {
        let after = &rest[pos..];
        match attr_after(after, "icn_t_", "alt") {
            Some(f) => flags.push(f),
            None => break,
        }
        rest = &after["icn_t_".len()..];
    }
    flags
}

/// Extracts `(rcept_no, title)` from the viewer anchor. Real DOM uses
/// `openDisclsViewer('20261127001173','')`; the spec also allows a
/// `dialogOpen('rcept_no=...')` variant.
fn disclosure_link(block: &str) -> Option<(String, String)> {
    let (pos, mlen) = ["openDisclsViewer('", "dialogOpen('"]
        .iter()
        .find_map(|m| block.find(m).map(|p| (p, m.len())))?;
    let after_marker = &block[pos + mlen..];
    let end = after_marker.find('\'')?;
    let mut raw = after_marker[..end].to_string();
    // Strip the `rcept_no=` prefix of the dialogOpen variant.
    if let Some(idx) = raw.find("rcept_no=") {
        raw = raw[idx + "rcept_no=".len()..].to_string();
    }
    // The disclosure title is the `title` attribute of the same anchor;
    // search from the marker (not after it) so `title=` is still in range.
    let title = attr_after(&block[pos..], "openDisclsViewer", "title")
        .or_else(|| attr_after(&block[pos..], "dialogOpen", "title"))
        .unwrap_or_default();
    Some((raw, title))
}

/// Converts a row into a signal with keyword polarity.
fn row_to_signal(r: &KindRow) -> ParsedSignal {
    let polarity = kind_polarity(&r.title, &r.market_flags);
    let url = if r.rcept_no.is_empty() {
        "https://kind.krx.co.kr/disclosure/todaydisclosure.do".to_string()
    } else {
        format!(
            "https://kind.krx.co.kr/common/search/viewer.do?eventImg off&localSiteFile=\
             false&rcept_no={}&index=1",
            r.rcept_no
        )
    };
    let market = r
        .market_flags
        .iter()
        .find(|f| is_market_tag(f))
        .cloned()
        .unwrap_or_default();
    let summary = if market.is_empty() {
        format!("{}: {}", r.corp, r.title)
    } else {
        format!("{} [{}]: {}", r.corp, market, r.title)
    };
    // Company name + title feed the quality-layer ticker extraction
    // (e.g. 삼성전자 -> 005930).
    let ticker_hints = quality::extract_ticker_hints(&format!("{} {}", r.corp, r.title));
    ParsedSignal {
        title: r.title.clone(),
        url,
        published_at: r.time.clone(),
        ticker_hints,
        polarity_hint: polarity,
        summary,
        payload_json: serde_json::to_string(r).unwrap_or_else(|_| "{}".to_string()),
    }
}

/// Maps keywords in a disclosure title (and market flags) to a polarity
/// hint in `[-1.0, 1.0]`.
///
/// Strong negatives: 유상증자 / CB / BW / 관리종목 / 상장폐지 / 거래정지.
/// Positives: 공급계약 / 수주 / 신규시설 / 자사주 매입.
fn kind_polarity(title: &str, flags: &[String]) -> f64 {
    if contains_any(
        title,
        &[
            "유상증자",
            "전환사채",
            "교환사채",
            "신주인수권",
            "상장폐지",
            "매매거래정지",
        ],
    ) {
        return -1.0;
    }
    if flags.iter().any(|f| f == "관리종목") {
        return -1.0;
    }
    if contains_any(title, &["CB", "BW"]) {
        return -1.0;
    }
    if contains_any(
        title,
        &["정리매매", "감자", "소송", "압류", "부도", "회생", "퇴출"],
    ) {
        return -0.8;
    }
    if flags.iter().any(|f| {
        matches!(
            f.as_str(),
            "투자주의" | "투자경고" | "투자위험" | "불성실공시법인"
        )
    }) {
        return -0.6;
    }
    if contains_any(
        title,
        &["공급계약", "수주", "신규시설", "자사주매입", "매입결정"],
    ) {
        return 0.8;
    }
    if contains_any(title, &["배당", "흑자전환", "매출", "실적"]) {
        return 0.3;
    }
    0.0
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

/// True for primary-market icons (not ranking/legend badges).
fn is_market_tag(flag: &str) -> bool {
    matches!(flag, "코스피" | "유가증권" | "코스닥" | "코넥스" | "KONEX")
}

/// Value of the tag containing `anchor`: the text between the tag's `>`
/// and the following `<`. E.g. `tag_value(td, "class=\"first txc\"")`
/// yields `20:14` for `<td class="first txc">20:14</td>`.
fn tag_value(block: &str, anchor: &str) -> Option<String> {
    let pos = block.find(anchor)?;
    let after = &block[pos..];
    let gt = after.find('>')?;
    let rest = &after[gt + 1..];
    let lt = rest.find('<')?;
    Some(rest[..lt].trim().to_string())
}

/// Value of attribute `name` on the first tag at/after `anchor`.
fn attr_after(block: &str, anchor: &str, name: &str) -> Option<String> {
    let pos = block.find(anchor)?;
    attr_in(&block[pos..], name)
}

/// Value of attribute `name` in the first tag of `s` (`attr="value"` or
/// `attr='value'`).
fn attr_in(s: &str, name: &str) -> Option<String> {
    // Find `name=` inside a tag: scan up to the tag's closing `>`.
    let end = s.find('>').unwrap_or(s.len());
    let tag = &s[..end];
    let pat = format!("{name}=");
    let pos = tag.find(&pat)?;
    let rest = &tag[pos + pat.len()..];
    let quote = rest.chars().next()?;
    let close = if quote == '"' || quote == '\'' {
        quote
    } else {
        return None;
    };
    let rest = &rest[1..];
    let stop = rest.find(close)?;
    Some(html_unescape(rest[..stop].trim()))
}

/// Resolves the handful of HTML entities KIND uses.
fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row shape from `rea-evidence/kind_today_dom.html` (2026-11-27).
    const SAMPLE_ROWS: &str = "\
<section class=\"scrarea type-00\">
<table class=\"list type-00 mt10\" summary=\"시간, 회사명, 공시제목, 제출인, 차트/주가\">
<thead><tr class=\"first active\" id=\"title-contents\"><th class=\"first\" scope=\"col\" title=\"시간\">시간</th></tr></thead>
<tbody>
<tr id=\"parkman\" class=\"first\">
<td class=\"first txc\">20:14</td>
<td><img src=\"/images/common/icn_t_konex.gif\" class=\"vmiddle legend\" alt=\"코넥스\"> <a id=\"companysum\" href=\"#companysum\" onclick=\"companysummary_open('21231'); return false;\" title=\"오건에코텍\"> 오건에코텍</a> </td>
<td><a href=\"#viewer\" onclick=\"openDisclsViewer('20261127001173','')\" title=\"기타시장안내(정리매매 보류 관련)\">기타시장안내(정리매매 보류 관련)</a></td>
<td>코넥스시장</td>
</tr>
<tr id=\"parkman\" class=\"active\">
<td class=\"first txc\">20:11</td>
<td><img src=\"/images/common/icn_t_ko.gif\" class=\"vmiddle legend\" alt=\"코스닥\"> <a id=\"companysum\" href=\"#companysum\" onclick=\"companysummary_open('03250'); return false;\" title=\"케이엠더블유\"> 케이엠더블유</a> <img src=\"/images/common/icn_t_q150.gif\" class=\"vmiddle legend\" alt=\"KOSDAQ150\"> </td>
<td><a href=\"#viewer\" onclick=\"openDisclsViewer('20261127001178','')\" title=\"공급계약 체결\">공급계약 체결</a></td>
<td>코스닥시장본부</td>
</tr>
<tr id=\"parkman\">
<td class=\"first txc\">20:05</td>
<td><img src=\"/images/common/icn_t_ko.gif\" class=\"vmiddle legend\" alt=\"코스닥\"> <a id=\"companysum\" href=\"#companysum\" onclick=\"companysummary_open('09999'); return false;\" title=\"테스트사\"> 테스트사</a> <img src=\"/images/common/icn_m_c002.gif\" class=\"vmiddle legend\" alt=\"관리종목\"> </td>
<td><a href=\"#viewer\" onclick=\"openDisclsViewer('20261127001161','')\" title=\"유상증자 결정\">유상증자 결정</a></td>
<td>코스닥시장본부</td>
</tr>
</tbody>
</table>
</section>";

    /// Encoding a CP949 sample: raw POST responses are EUC-KR
    /// (`jonghwan_krx_kind_post_probe_result2.json`).
    fn cp949(html: &str) -> Vec<u8> {
        let (cow, _, _) = EUC_KR.encode(html);
        cow.into_owned()
    }

    #[test]
    fn body_matches_captured_form() {
        let body = build_today_disclosure_body("2026-11-27", 15);
        assert_eq!(
            body,
            "method=searchTodayDisclosureSub&currentPageSize=15&pageIndex=1\
             &orderMode=0&orderStat=D&marketType=&forward=todaydisclosure_sub\
             &searchMode=&searchCodeType=&chose=S&todayFlag=Y&repIsuSrtCd=\
             &kosdaqSegment=&selDate=2026-11-27&searchCorpName=&copyUrl="
        );
    }

    #[test]
    fn body_supports_page_size_100() {
        let body = build_today_disclosure_body("2026-11-27", 100);
        assert!(body.contains("currentPageSize=100"));
    }

    #[test]
    fn extracts_time_corp_flags_rcept_title() {
        let rows = extract_rows(SAMPLE_ROWS);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].time, "20:14");
        assert_eq!(rows[0].corp, "오건에코텍");
        assert_eq!(rows[0].market_flags, vec!["코넥스"]);
        assert_eq!(rows[0].rcept_no, "20261127001173");
        assert_eq!(rows[0].title, "기타시장안내(정리매매 보류 관련)");
        // second row has a second legend icon
        assert_eq!(rows[1].market_flags, vec!["코스닥", "KOSDAQ150"]);
    }

    #[test]
    fn parses_utf8_html_into_signals() {
        let out = parse_kind_today_html(SAMPLE_ROWS.as_bytes()).expect("ok");
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].published_at, "20:14");
        assert_eq!(
            out[0].url,
            "https://kind.krx.co.kr/common/search/viewer.do?eventImg off&localSiteFile=\
             false&rcept_no=20261127001173&index=1"
        );
        // 유상증자 + 관리종목 -> strong negative
        assert_eq!(out[2].polarity_hint, -1.0);
        // 공급계약 -> positive
        assert_eq!(out[1].polarity_hint, 0.8);
        assert!(out[0].summary.starts_with("오건에코텍 [코넥스]: "));
        assert!(out[0]
            .payload_json
            .contains("\"rcept_no\":\"20261127001173\""));
    }

    #[test]
    fn parses_cp949_bytes() {
        let out = parse_kind_today_html(&cp949(SAMPLE_ROWS)).expect("ok");
        assert_eq!(out.len(), 3);
        assert!(out[0].summary.starts_with("오건에코텍 [코넥스]: "));
        assert_eq!(out[0].title, "기타시장안내(정리매매 보류 관련)");
    }

    #[test]
    fn header_rows_are_skipped() {
        // Only the thead row: no time cell -> no rows -> Malformed.
        let head_only =
            "<table class=\"list\"><thead><tr><th class=\"first\">시간</th></tr></thead></table>";
        let err = parse_kind_today_html(head_only.as_bytes()).unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn dialogopen_variant_is_supported() {
        let block = "<table><tr>\
                     <td class=\"first txc\">09:01</td>\
                     <td><a id=\"companysum\" title=\"에이비시\">에이비시</a></td>\
                     <td><a onclick=\"dialogOpen('rcept_no=20261127001200')\" title=\"자사주매입 결정\">자사주매입 결정</a></td>\
                     </tr></table>";
        let rows = extract_rows(block);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].rcept_no, "20261127001200");
        assert_eq!(rows[0].title, "자사주매입 결정");
        let out = parse_kind_today_html(block.as_bytes()).expect("ok");
        assert_eq!(out[0].polarity_hint, 0.8);
    }

    #[test]
    fn polarity_neutral_for_routine_filings() {
        let block = "<table><tr>\
                     <td class=\"first txc\">09:01</td>\
                     <td><a id=\"companysum\" title=\"에이비시\">에이비시</a></td>\
                     <td><a onclick=\"openDisclsViewer('20261127001201','')\" title=\"사업보고서\">사업보고서</a></td>\
                     </tr></table>";
        let out = parse_kind_today_html(block.as_bytes()).expect("ok");
        assert_eq!(out[0].polarity_hint, 0.0);
    }

    #[test]
    fn polarity_negative_for_delisting() {
        let block = "<table><tr>\
                     <td class=\"first txc\">09:01</td>\
                     <td><a id=\"companysum\" title=\"에이비시\">에이비시</a></td>\
                     <td><a onclick=\"openDisclsViewer('20261127001202','')\" title=\"상장폐지\">상장폐지</a></td>\
                     </tr></table>";
        let out = parse_kind_today_html(block.as_bytes()).expect("ok");
        assert_eq!(out[0].polarity_hint, -1.0);
    }

    #[test]
    fn cp949_decoder_roundtrip() {
        let decoded = decode_cp949(&cp949("유상증자 결정"));
        assert_eq!(decoded, "유상증자 결정");
    }
}
