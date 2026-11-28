//! Information-quality layer shared by every feed parser.
//!
//! Three pure helpers live here:
//! - [`is_noise_headline`] drops spam/ad/non-issue wire headlines,
//! - [`estimate_polarity`] scores Korean/English macro·geopolitics·
//!   industry·disclosure phrasing into `[-1.0, +1.0]`,
//! - [`extract_ticker_hints`] pulls the 41 tracked KRX tickers (31
//!   companies + 10 ETFs) plus global aliases (NVIDIA, TSMC, Tesla, ...)
//!   out of free text.
//!
//! Feed parsers call these so every connector emits comparable
//! `polarity_hint` / `ticker_hints` values and obvious noise never
//! reaches the heatmap.

/// Korean non-issue/noise headline fragments (보도 비이슈).
const NOISE_KEYWORDS_KR: &[&str] = &[
    "[포토]",
    "[사진]",
    "[영상]",
    "[부고]",
    "[인사]",
    "[동정]",
    "[광고]",
    "[pr]",
    "[이벤트]",
    "[알림]",
    "무료체험",
    "카톡방",
    "리딩방",
    "구독자 이벤트",
];

/// English spam/ad headline fragments.
const NOISE_KEYWORDS_EN: &[&str] = &[
    "[sponsored]",
    "click here",
    "subscribe now",
    "advertisement",
    "giveaway",
    "webinar registration",
];

/// Strong bullish macro/industry/disclosure phrases (+). Matching is
/// case-insensitive on the lowercased text.
const POLARITY_POSITIVE: &[&str] = &[
    "수주",
    "단일판매",
    "공급계약",
    "어닝 서프라이즈",
    "사상 최대",
    "흑자 전환",
    "흑자전환",
    "승인",
    "임상 성공",
    "fda 승인",
    "자사주 소각",
    "배당 확대",
    "목표가 상향",
    "수출 증가",
    "hbm 증설",
    "contract win",
    "fda approves",
    "beats estimates",
    "record revenue",
    "share buyback",
    "upgrade",
    "tariff relief",
    "rate cut",
];

/// Strong bearish financing/disclosure/geopolitics phrases (-).
const POLARITY_NEGATIVE: &[&str] = &[
    "유상증자",
    "전환사채",
    "교환사채",
    "신주인수권부사채",
    "신주인수권",
    "관리종목",
    "감사의견 거절",
    "감사의견 한정",
    "한정의견",
    "상장폐지",
    "영업적자",
    "적자 전환",
    "적자전환",
    "리콜",
    "제재",
    "관세 부과",
    "공습",
    "봉쇄",
    "파업",
    "배임",
    "횡령",
    "offering",
    "dilution",
    "tariff hike",
    "sanction",
    "missile",
    "strike",
    "bankruptcy",
    "recall",
    "miss estimates",
    "misses estimates",
    "downgrade",
];

/// Denial/retraction phrases. When one co-occurs with bearish keywords
/// the negative weight is cancelled (rumor was denied) and a small
/// bounce is returned instead.
const POLARITY_NEGATION: &[&str] = &[
    "부인",
    "사실무근",
    "사실이 아니",
    "계획 없",
    "우려 해소",
    "감사의견 적정",
    "denies",
    "no plans",
    "concerns ease",
    "dismisses rumor",
];

/// One tracked KRX listing: the 6-digit code plus company-name aliases.
struct ListedCompany {
    code: &'static str,
    /// Non-ASCII names match by substring, ASCII names by case-
    /// insensitive word match.
    names: &'static [&'static str],
}

/// 31 equities, 1:1 with `config/ticker_cell_map.json`.
///
/// English aliases are full legal names. Bare `Samsung` / `Hyundai` are
/// omitted so a Samsung Biologics or Hyundai Rotem headline does not
/// attach `005930` / `005380`. Longer aliases win when they overlap
/// (`삼성전자우` vs `삼성전자`, `LS ELECTRIC` vs `LS`).
const KRX_COMPANIES: &[ListedCompany] = &[
    ListedCompany {
        code: "005930",
        names: &["삼성전자", "Samsung Electronics"],
    },
    ListedCompany {
        code: "000660",
        names: &["SK하이닉스", "SK Hynix"],
    },
    ListedCompany {
        code: "042700",
        names: &["한미반도체", "Hanmi Semiconductor"],
    },
    ListedCompany {
        code: "267260",
        names: &["HD현대일렉트릭", "HD Hyundai Electric"],
    },
    ListedCompany {
        code: "034020",
        names: &["두산에너빌리티", "Doosan Enerbility"],
    },
    ListedCompany {
        code: "009540",
        names: &["HD한국조선해양", "HD Korea Shipbuilding"],
    },
    ListedCompany {
        code: "005380",
        names: &["현대자동차", "현대차", "Hyundai Motor"],
    },
    ListedCompany {
        code: "012450",
        names: &["한화에어로스페이스", "Hanwha Aerospace"],
    },
    ListedCompany {
        code: "051630",
        names: &["현대로템", "Hyundai Rotem"],
    },
    ListedCompany {
        code: "247540",
        names: &["에코프로비엠", "EcoPro BM"],
    },
    ListedCompany {
        code: "373220",
        names: &["LG에너지솔루션", "LG Energy Solution"],
    },
    ListedCompany {
        code: "196170",
        names: &["알테오젠", "Alteogen"],
    },
    ListedCompany {
        code: "207940",
        names: &["삼성바이오로직스", "Samsung Biologics"],
    },
    ListedCompany {
        code: "090430",
        names: &["아모레퍼시픽", "Amorepacific"],
    },
    ListedCompany {
        code: "003230",
        names: &["삼양식품", "Samyang Foods"],
    },
    ListedCompany {
        code: "105560",
        names: &["KB금융", "KB Financial"],
    },
    ListedCompany {
        code: "138040",
        names: &["메리츠금융지주", "메리츠금융", "Meritz Financial"],
    },
    ListedCompany {
        code: "035420",
        names: &["NAVER", "네이버"],
    },
    ListedCompany {
        code: "035720",
        names: &["카카오", "Kakao"],
    },
    ListedCompany {
        code: "005490",
        names: &["POSCO홀딩스", "POSCO Holdings"],
    },
    ListedCompany {
        code: "003670",
        names: &["포스코퓨처엠", "POSCO Future M"],
    },
    ListedCompany {
        code: "010120",
        names: &["LS ELECTRIC", "LS Electric", "LS전기"],
    },
    ListedCompany {
        code: "005935",
        names: &["삼성전자우", "Samsung Electronics Preferred"],
    },
    ListedCompany {
        code: "000990",
        names: &["DB하이텍", "DB HiTek"],
    },
    ListedCompany {
        code: "298040",
        names: &["효성중공업", "Hyosung Heavy Industries"],
    },
    ListedCompany {
        code: "051900",
        names: &["LS"],
    },
    ListedCompany {
        code: "001440",
        names: &["대한전선"],
    },
    ListedCompany {
        code: "009830",
        names: &["한화솔루션", "Hanwha Solutions"],
    },
    ListedCompany {
        code: "017670",
        names: &["SK텔레콤", "에스케이텔레콤", "SK Telecom"],
    },
    ListedCompany {
        code: "329180",
        names: &["HD현대중공업", "HD Hyundai Heavy Industries"],
    },
    ListedCompany {
        code: "035760",
        names: &["CJ ENM"],
    },
];

/// 10 zero-commission ETFs, 1:1 with `config/ticker_cell_map.json`.
const KRX_ETFS: &[ListedCompany] = &[
    ListedCompany {
        code: "091160",
        names: &["KODEX 반도체"],
    },
    ListedCompany {
        code: "471760",
        names: &["TIGER AI반도체핵심공정"],
    },
    ListedCompany {
        code: "487240",
        names: &["KODEX AI전력핵심설비"],
    },
    ListedCompany {
        code: "449450",
        names: &["PLUS K방산"],
    },
    ListedCompany {
        code: "466920",
        names: &["SOL 조선TOP3플러스"],
    },
    ListedCompany {
        code: "305540",
        names: &["TIGER 2차전지테마"],
    },
    ListedCompany {
        code: "244580",
        names: &["KODEX 바이오"],
    },
    ListedCompany {
        code: "466940",
        names: &["TIGER 은행고배당플러스TOP10"],
    },
    ListedCompany {
        code: "069500",
        names: &["KODEX 200"],
    },
    ListedCompany {
        code: "305720",
        names: &["KODEX 2차전지산업"],
    },
];

/// Global alias -> ticker (C03 반도체/완성차 커버).
const GLOBAL_TICKER_ALIASES: &[(&str, &str)] =
    &[("nvidia", "NVDA"), ("tsmc", "TSM"), ("tesla", "TSLA")];

/// True when `title` is noise/spam/non-issue and should be dropped
/// before it reaches the heatmap.
///
/// Rules: fewer than 6 non-space characters, strings with no letters at
/// all (pure digits/symbols), or any known Korean/English noise
/// fragment.
pub fn is_noise_headline(title: &str) -> bool {
    let compact: String = title.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.chars().count() < 6 {
        return true;
    }
    if !compact.chars().any(char::is_alphabetic) {
        return true;
    }
    let lower = title.to_lowercase();
    NOISE_KEYWORDS_KR
        .iter()
        .chain(NOISE_KEYWORDS_EN.iter())
        .any(|k| lower.contains(k))
}

/// Scores `text` into a polarity hint in `[-1.0, +1.0]`.
///
/// Each bullish/bearish phrase contributes ±0.5, clamped at ±1.0.
/// When a denial phrase (`부인`, `사실무근`, `denies`, `no plans`, ...)
/// co-occurs with bearish phrases the negative weight is cancelled and
/// the score is neutral (`0.0`), not a bullish bounce.
///
/// `한정` is bearish only inside `감사의견 한정` / `한정의견`.
pub fn estimate_polarity(text: &str) -> f64 {
    let lower = text.to_lowercase();
    let mut score = 0i32;
    for kw in POLARITY_POSITIVE {
        if lower.contains(kw) {
            score += 1;
        }
    }
    for kw in POLARITY_NEGATIVE {
        if lower.contains(kw) {
            score -= 1;
        }
    }
    if score < 0 && POLARITY_NEGATION.iter().any(|kw| lower.contains(kw)) {
        return 0.0;
    }
    (score as f64 / 2.0).clamp(-1.0, 1.0)
}

/// Extracts tracked ticker codes / global ticker symbols from free text.
///
/// Returns KRX 6-digit codes (e.g. `005930`) for the 41 tracked
/// listings — matched by code (digit-bounded) or company name — and US
/// ticker aliases (`NVDA`, `TSM`, `TSLA`) when the global names appear.
pub fn extract_ticker_hints(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut spans: Vec<NameSpan> = Vec::new();
    for company in KRX_COMPANIES.iter().chain(KRX_ETFS.iter()) {
        for name in company.names {
            if name.is_ascii() {
                let needle = name.to_lowercase();
                let mut start = 0usize;
                while let Some(pos) = lower[start..].find(&needle) {
                    let abs = start + pos;
                    let end = abs + needle.len();
                    if ascii_bounded(&lower, abs, end) {
                        spans.push(NameSpan {
                            start: abs,
                            end,
                            code: company.code,
                        });
                    }
                    start = abs + 1;
                }
            } else {
                let mut start = 0usize;
                while let Some(pos) = text[start..].find(name) {
                    let abs = start + pos;
                    let end = abs + name.len();
                    spans.push(NameSpan {
                        start: abs,
                        end,
                        code: company.code,
                    });
                    start = end;
                }
            }
        }
    }
    let named = accepted_codes(spans);
    let mut out: Vec<String> = Vec::new();
    for company in KRX_COMPANIES.iter().chain(KRX_ETFS.iter()) {
        if named.contains(company.code) || contains_code(text, company.code) {
            out.push(company.code.to_string());
        }
    }
    for (alias, ticker) in GLOBAL_TICKER_ALIASES {
        if contains_word_ci(&lower, alias) {
            out.push((*ticker).to_string());
        }
    }
    out
}

struct NameSpan {
    start: usize,
    end: usize,
    code: &'static str,
}

/// Longest non-overlapping name spans win, so `삼성전자우` does not also
/// emit `005930` and `LS ELECTRIC` does not also emit bare `LS`.
fn accepted_codes(mut spans: Vec<NameSpan>) -> std::collections::HashSet<&'static str> {
    spans.sort_by(|a, b| {
        (b.end - b.start)
            .cmp(&(a.end - a.start))
            .then(a.start.cmp(&b.start))
            .then(a.code.cmp(b.code))
    });
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut codes = std::collections::HashSet::new();
    for span in spans {
        if taken
            .iter()
            .any(|&(start, end)| span.start < end && start < span.end)
        {
            continue;
        }
        taken.push((span.start, span.end));
        codes.insert(span.code);
    }
    codes
}

fn ascii_bounded(lower: &str, start: usize, end: usize) -> bool {
    let before_ok = lower[..start]
        .chars()
        .next_back()
        .map_or(true, |c| !c.is_ascii_alphanumeric());
    let after_ok = lower[end..]
        .chars()
        .next()
        .map_or(true, |c| !c.is_ascii_alphanumeric());
    before_ok && after_ok
}

/// True when `code` (6 digits) appears with non-digit neighbors.
fn contains_code(text: &str, code: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = text[start..].find(code) {
        let abs = start + pos;
        let end = abs + code.len();
        let before_ok = text[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_ascii_digit());
        let after_ok = text[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_ascii_digit());
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// Case-insensitive whole-phrase containment for ASCII needles: the
/// characters right before/after the match must not extend an
/// alphanumeric word (spaces *inside* the needle are fine).
fn contains_word_ci(lower_hay: &str, needle: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = lower_hay[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = lower_hay[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        let after_ok = lower_hay[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_symbol_only_titles_are_noise() {
        assert!(is_noise_headline("급등")); // 2 chars
        assert!(is_noise_headline("삼성전자")); // exactly 4 chars -> < 6
        assert!(is_noise_headline("2026.11.27"));
        assert!(is_noise_headline("!!! 🔥🔥"));
        assert!(is_noise_headline("12345"));
    }

    #[test]
    fn korean_non_issue_headlines_are_noise() {
        for kw in [
            "[포토] 손흥민 인터뷰",
            "[사진] 오늘의 날씨",
            "[영상] 현대차 신차 공개",
            "[부고] ○○○氏 별세",
            "[인사] 국책과장 발령",
            "[동정] 임원 승진",
            "[광고] 최저가 쇼핑",
            "[PR] 체험단 모집",
            "[이벤트] 리트윫 경품",
            "[알림] 점검 안내",
            "무료체험 이벤트 안내입니다",
            "카톡방에서 확인하세요",
            "리딩방 수익률 인증",
            "구독자 이벤트 당첨자 발표",
        ] {
            assert!(is_noise_headline(kw), "{kw} must be noise");
        }
    }

    #[test]
    fn english_spam_headlines_are_noise() {
        for kw in [
            "[Sponsored] Best brokers 2026",
            "Click here to claim",
            "Subscribe now for $1",
            "Advertisement content",
            "iPhone Giveaway ends soon",
            "Webinar registration open",
        ] {
            assert!(is_noise_headline(kw), "{kw} must be noise");
        }
    }

    #[test]
    fn real_headlines_are_not_noise() {
        assert!(!is_noise_headline(
            "삼성전자, HBM 증설 본격화…공급계약 체결"
        ));
        assert!(!is_noise_headline(
            "USTR Invites Public Comment on Proposed Modifications of the Section 301 Action"
        ));
        assert!(!is_noise_headline("현대차 공급계약 체결")); // short but real
    }

    #[test]
    fn bullish_disclosure_phrases_score_positive() {
        assert!(estimate_polarity("삼성전자 대규모 수주 체결") > 0.4);
        assert!(estimate_polarity("공급계약 체결 및 단일판매 계약") >= 0.9);
        assert!(estimate_polarity("FDA approves new drug application") > 0.4);
        assert!(estimate_polarity("Company beats estimates with record revenue") >= 0.9);
        assert!(estimate_polarity("연준 rate cut 기대") > 0.4);
        assert!(estimate_polarity("임상 성공 후 승인 획득") >= 0.9);
    }

    #[test]
    fn bearish_financing_phrases_score_negative() {
        assert!(estimate_polarity("유상증자 결정") <= -0.4);
        assert!(estimate_polarity("전환사채 및 신주인수권부사채 발행") <= -0.9);
        assert!(estimate_polarity("관세 부과와 제재 가능성") <= -0.9);
        assert!(estimate_polarity("Missile launch sparks sanctions talk") <= -0.9);
        assert!(estimate_polarity("Company files bankruptcy after recall") <= -0.9);
        assert!(estimate_polarity("Analyst downgrade: will miss estimates") <= -0.9);
    }

    #[test]
    fn denial_phrases_cancel_bearish_weight() {
        assert_eq!(estimate_polarity("상장폐지 사실무근…회사 부인"), 0.0);
        assert_eq!(estimate_polarity("Company denies recall plans"), 0.0);
        assert_eq!(
            estimate_polarity("유상증자 계획 없다…보도는 사실이 아니"),
            0.0
        );
        assert_eq!(estimate_polarity("관리종목 지정 우려 해소"), 0.0);
    }

    #[test]
    fn qualified_audit_opinion_is_bearish_but_bare_hanjeong_is_not() {
        assert!(estimate_polarity("감사의견 한정") < 0.0);
        assert!(estimate_polarity("한정의견 공시") < 0.0);
        assert_eq!(estimate_polarity("한정판 굿즈 판매"), 0.0);
    }

    #[test]
    fn neutral_text_stays_neutral() {
        assert_eq!(estimate_polarity("오늘 서울은 맑음"), 0.0);
        assert_eq!(estimate_polarity(""), 0.0);
    }

    #[test]
    fn extreme_scores_clamp() {
        let text = "수주 공급계약 승인 사상 최대 흑자 전환 upgrade contract win";
        assert_eq!(estimate_polarity(text), 1.0);
        let bad = "유상증자 전환사채 관리종목 상장폐지 bankruptcy downgrade";
        assert_eq!(estimate_polarity(bad), -1.0);
    }

    #[test]
    fn extracts_korean_company_names() {
        assert_eq!(extract_ticker_hints("삼성전자 실적 발표"), vec!["005930"]);
        assert_eq!(extract_ticker_hints("SK하이닉스 HBM 증설"), vec!["000660"]);
        assert_eq!(
            extract_ticker_hints("현대차와 NAVER의 수출 증가"),
            vec!["005380", "035420"]
        );
        assert_eq!(
            extract_ticker_hints("한화에어로스페이스 수주"),
            vec!["012450"]
        );
    }

    #[test]
    fn extracts_bare_codes_with_digit_boundaries() {
        assert_eq!(extract_ticker_hints("종목 005930 발표"), vec!["005930"]);
        assert_eq!(extract_ticker_hints("KRX-005930 종가"), vec!["005930"]);
        // 7-digit run must not produce a false 6-digit hit.
        assert!(extract_ticker_hints("10059302").is_empty());
    }

    #[test]
    fn extracts_etf_codes() {
        assert_eq!(extract_ticker_hints("091160 순자산"), vec!["091160"]);
        assert_eq!(
            extract_ticker_hints("471760, 069500 비교"),
            vec!["471760", "069500"]
        );
    }

    #[test]
    fn extracts_global_aliases() {
        assert_eq!(extract_ticker_hints("NVIDIA guidance beats"), vec!["NVDA"]);
        assert_eq!(extract_ticker_hints("TSMC monthly revenue"), vec!["TSM"]);
        assert_eq!(
            extract_ticker_hints("Tesla deliveries record"),
            vec!["TSLA"]
        );
        assert_eq!(
            extract_ticker_hints("Samsung Electronics and SK Hynix fabs"),
            vec!["005930", "000660"]
        );
        assert_eq!(extract_ticker_hints("Alteogen biosimilar"), vec!["196170"]);
        assert!(extract_ticker_hints("Samsung guidance only").is_empty());
        assert!(extract_ticker_hints("Hyundai Construction wins a deal").is_empty());
        assert_eq!(
            extract_ticker_hints("Samsung Biologics capacity"),
            vec!["207940"]
        );
        assert_eq!(extract_ticker_hints("Hyundai Rotem order"), vec!["051630"]);
        assert_eq!(extract_ticker_hints("현대로템 수주"), vec!["051630"]);
        assert_eq!(extract_ticker_hints("삼성전자우 배당"), vec!["005935"]);
        assert_eq!(extract_ticker_hints("NAVER와 네이버 실적"), vec!["035420"]);
        assert_eq!(extract_ticker_hints("에스케이텔레콤 배당"), vec!["017670"]);
        assert_eq!(extract_ticker_hints("LS ELECTRIC 수주"), vec!["010120"]);
        assert_eq!(extract_ticker_hints("LS 지주 실적"), vec!["051900"]);
    }

    #[test]
    fn no_hints_for_unrelated_text() {
        assert!(extract_ticker_hints("The quick brown fox").is_empty());
        assert!(extract_ticker_hints("").is_empty());
    }

    #[test]
    fn hints_are_deduplicated() {
        assert_eq!(
            extract_ticker_hints("삼성전자 삼성전자 Samsung Electronics 005930"),
            vec!["005930"]
        );
    }
}
