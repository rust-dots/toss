//! Freshness and content gates for the cockpit core.
//!
//! Two gates from the master design (§5.3):
//!
//! 1. **Open DART 60-second fail-closed freshness gate** — when the age of
//!    the last successful DART refresh (`last_dart_ok_age_sec`) exceeds 60
//!    seconds, new `BUY` decisions are blocked. Fail-closed: a stale or
//!    broken feed never lets a fresh BUY through.
//! 2. **Korean negation lexicon filter** — prevents false positives such as
//!    `"유상증자 루머 부인"` (a denial of a dilution rumor) from being
//!    treated as evidence of the rumor itself. A headline containing a
//!    negation/denial marker is not evidence of the (bad) event.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Maximum allowed age (seconds) of the last successful DART refresh.
pub const DART_STALE_AFTER_SEC: i64 = 60;

/// Gate decision outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateDecision {
    /// Gate passed: the signal may proceed.
    Allow,
    /// Blocked because the DART feed is stale (fail-closed).
    BlockedStaleDart,
    /// Blocked because the content matches the negation lexicon.
    BlockedNegation,
}

/// Open DART freshness gate (fail-closed).
#[derive(Debug, Clone)]
pub struct FreshnessGate {
    /// Timestamp of the last successful DART refresh.
    last_dart_ok: Option<DateTime<Utc>>,
    /// Max allowed age in seconds (default 60).
    max_age_sec: i64,
}

/// Outcome of a freshness check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshnessCheck {
    /// Whether the gate allows the action.
    pub allowed: bool,
    /// Decision taken.
    pub decision: GateDecision,
    /// Age of the last successful refresh in seconds, when known.
    pub age_sec: Option<i64>,
}

impl FreshnessGate {
    /// Creates a gate with no successful refresh recorded yet.
    ///
    /// Fail-closed: until the first success is recorded, all BUYs block.
    pub fn new() -> Self {
        Self {
            last_dart_ok: None,
            max_age_sec: DART_STALE_AFTER_SEC,
        }
    }

    /// Records a successful DART refresh at `at`.
    pub fn record_success(&mut self, at: DateTime<Utc>) {
        self.last_dart_ok = Some(at);
    }

    /// Clears the last-success record (e.g. on repeated failures).
    pub fn clear(&mut self) {
        self.last_dart_ok = None;
    }

    /// Age of the last successful refresh in seconds, if any.
    pub fn last_dart_ok_age_sec(&self, now: DateTime<Utc>) -> Option<i64> {
        self.last_dart_ok.map(|ok| (now - ok).num_seconds())
    }

    /// Evaluates the gate at `now` for a BUY-style action.
    pub fn check(&self, now: DateTime<Utc>) -> FreshnessCheck {
        match self.last_dart_ok {
            None => FreshnessCheck {
                allowed: false,
                decision: GateDecision::BlockedStaleDart,
                age_sec: None,
            },
            Some(ok) => {
                let age = (now - ok).num_seconds();
                if age < 0 {
                    // Clock went backwards; treat as stale rather than allow.
                    FreshnessCheck {
                        allowed: false,
                        decision: GateDecision::BlockedStaleDart,
                        age_sec: Some(age),
                    }
                } else if age > self.max_age_sec {
                    FreshnessCheck {
                        allowed: false,
                        decision: GateDecision::BlockedStaleDart,
                        age_sec: Some(age),
                    }
                } else {
                    FreshnessCheck {
                        allowed: true,
                        decision: GateDecision::Allow,
                        age_sec: Some(age),
                    }
                }
            }
        }
    }
}

impl Default for FreshnessGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Korean negation/denial lexicon filter.
///
/// Matches denial/negation markers anywhere in the text: `부인`, `사실무근`,
/// `무관`, `계획 없다`, `아니`, `않았다` etc. If a headline contains a mine
/// keyword (e.g. `유상증자`) **and** a negation marker, it is a denial of
/// the rumor and is blocked from being treated as the mine itself.
#[derive(Debug, Clone)]
pub struct LexiconFilter {
    /// Risk/mine keywords (e.g. `유상증자`, `CB`, `관리종목`).
    mine_keywords: Vec<String>,
    /// Negation/denial markers (e.g. `부인`, `사실무근`).
    negation_markers: Vec<String>,
}

/// Result of evaluating one headline against the lexicon filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconResult {
    has_mine: bool,
    /// Text contains a negation marker.
    pub has_negation: bool,
    /// Mine keyword + negation -> a denial -> blocked.
    pub blocked: bool,
    /// Gate decision.
    pub decision: GateDecision,
}

impl LexiconResult {
    /// Whether the text mentions a mine keyword.
    pub fn has_mine_keyword(&self) -> bool {
        self.has_mine
    }
}

impl LexiconFilter {
    /// Creates a filter with the default Korean negation lexicon.
    pub fn new() -> Self {
        Self {
            mine_keywords: default_mine_keywords(),
            negation_markers: default_negation_markers(),
        }
    }

    /// Overrides the mine keywords.
    pub fn with_mine_keywords(mut self, keywords: Vec<String>) -> Self {
        self.mine_keywords = keywords;
        self
    }

    /// Overrides the negation markers.
    pub fn with_negation_markers(mut self, markers: Vec<String>) -> Self {
        self.negation_markers = markers;
        self
    }

    /// True when the text contains any mine keyword.
    pub fn contains_mine_keyword(&self, text: &str) -> bool {
        self.mine_keywords.iter().any(|k| text.contains(k.as_str()))
    }

    /// True when the text contains any negation marker.
    pub fn contains_negation(&self, text: &str) -> bool {
        self.negation_markers
            .iter()
            .any(|k| text.contains(k.as_str()))
    }

    /// Filter result for one headline.
    ///
    /// `blocked` is true when a mine keyword co-occurs with a negation
    /// marker (a denial — not evidence of the mine).
    pub fn evaluate(&self, text: &str) -> LexiconResult {
        let has_mine = self.contains_mine_keyword(text);
        let has_negation = self.contains_negation(text);
        let blocked = has_mine && has_negation;
        LexiconResult {
            has_mine,
            has_negation,
            blocked,
            decision: if blocked {
                GateDecision::BlockedNegation
            } else {
                GateDecision::Allow
            },
        }
    }
}

impl Default for LexiconFilter {
    fn default() -> Self {
        Self::new()
    }
}

fn default_mine_keywords() -> Vec<String> {
    [
        "유상증자",
        "제3자배정",
        "전환사채",
        "CB",
        "BW",
        "EB",
        "교환사채",
        "신주인수권",
        "관리종목",
        "감사의견",
        "횡령",
        "배임",
        "희석",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn default_negation_markers() -> Vec<String> {
    [
        "부인",
        "사실무근",
        "사실 무근",
        "무관",
        "없다",
        "않았다",
        "않는다",
        "아니",
        "아니라",
        "검토하지 않",
        "검토한 바 없",
        "계획이 없",
        "계획 없",
        "예정이 없",
        "예정 없",
        "확정된 바 없",
        "결정된 바 없",
        "일절",
        "추진 사실 없",
        "루머 일축",
        // Wave 4: broader false-negative protection. These catch the common
        // wire-service phrasings that turn a bad headline into a denial
        // (e.g. "감사의견 적정… 무혐의" style myth-busting wires).
        "사실이 아니",
        "감사의견 적정",
        "조회공시 요구에",
        "denies rumor",
        "false report",
        "no plans to",
        "dismisses report",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(sec: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_800_000_000 + sec, 0).unwrap()
    }

    #[test]
    fn blocks_when_no_success_recorded() {
        let gate = FreshnessGate::new();
        let c = gate.check(at(0));
        assert!(!c.allowed);
        assert_eq!(c.decision, GateDecision::BlockedStaleDart);
        assert_eq!(c.age_sec, None);
    }

    #[test]
    fn allows_fresh_and_blocks_stale() {
        let mut gate = FreshnessGate::new();
        gate.record_success(at(0));
        // Fresh: 0..=60s old.
        assert!(gate.check(at(0)).allowed);
        assert!(gate.check(at(30)).allowed);
        assert!(gate.check(at(60)).allowed);
        // Stale: >60s.
        let c = gate.check(at(61));
        assert!(!c.allowed);
        assert_eq!(c.decision, GateDecision::BlockedStaleDart);
        assert_eq!(c.age_sec, Some(61));
        let c = gate.check(at(600));
        assert!(!c.allowed);
        assert_eq!(c.age_sec, Some(600));
    }

    #[test]
    fn clear_blocks_again() {
        let mut gate = FreshnessGate::new();
        gate.record_success(at(0));
        assert!(gate.check(at(10)).allowed);
        gate.clear();
        assert!(!gate.check(at(11)).allowed);
    }

    #[test]
    fn lexicon_blocks_denial_headlines() {
        let f = LexiconFilter::default();
        let r = f.evaluate("삼성전자, 유상증자 루머 부인");
        assert!(r.has_mine_keyword());
        assert!(r.has_negation);
        assert!(r.blocked);
        assert_eq!(r.decision, GateDecision::BlockedNegation);

        let r = f.evaluate("XX바이오, CB 발행설에 대해 사실무근");
        assert!(r.blocked);

        let r = f.evaluate("OO전자, 유상증자 계획이 없다");
        assert!(r.blocked);
    }

    #[test]
    fn lexicon_allows_real_mines() {
        let f = LexiconFilter::default();
        let r = f.evaluate("XX바이오, 1,000억 규모 제3자배정 유상증자 결정");
        assert!(r.has_mine_keyword());
        assert!(!r.has_negation);
        assert!(!r.blocked);
        let r = f.evaluate("XX전자, 2,000억 CB 발행 결정");
        assert!(r.has_mine_keyword());
        assert!(!r.blocked);
    }

    #[test]
    fn lexicon_ignores_non_mine_text() {
        let f = LexiconFilter::default();
        let r = f.evaluate("반도체 수출 급증");
        assert!(!r.has_mine_keyword());
        assert!(!r.has_negation);
        assert!(!r.blocked);
        // Negation without a mine keyword is not a denial of a mine.
        let r = f.evaluate("경제 위기 없다");
        assert!(!r.has_mine_keyword());
        assert!(r.has_negation);
        assert!(!r.blocked);
    }

    #[test]
    fn lexicon_blocks_false_bad_news_phrasings() {
        let f = LexiconFilter::default();
        // "감사의견 적정" headlines are the *result* of an audit, often
        // mis-read as an audit failure mine; with a mine keyword co-occurring
        // the wire is a denial/reassurance, not the mine itself.
        let r = f.evaluate("OO전자, 감사의견 적정 … 유상증자설 사실이 아니");
        assert!(r.has_mine_keyword());
        assert!(r.has_negation);
        assert!(r.blocked);
        // 조회공시 요구 -> the exchange asked for clarification; wires often
        // pair it with a denial.
        assert!(
            f.evaluate("OO바이오 조회공시 요구에 … 유상증자 무관")
                .blocked
        );
        // English denial wires: a mine keyword (CB/BW/EB) co-occurring with
        // the denial marker is a denial of the mine, not the mine itself.
        assert!(
            f.evaluate("Company X denies rumor of CB share sale")
                .blocked
        );
        assert!(f.evaluate("Company X: false report on CB issuance").blocked);
        assert!(
            f.evaluate("Company X has no plans to issue new CB shares")
                .blocked
        );
        assert!(
            f.evaluate("Company X dismisses report of CB delisting")
                .blocked
        );
        // A real negative adjective is not a denial. `부정` used to be a
        // marker and dropped headlines such as this one.
        let negative = f.evaluate("카카오 유상증자 부정적");
        assert!(negative.has_mine_keyword());
        assert!(!negative.has_negation);
        assert!(!negative.blocked);
        assert!(f.evaluate("카카오 유상증자 루머 일축").blocked);
        assert!(f.evaluate("XX전자 유상증자 추진 사실 없다").blocked);
        // Real mines without any denial phrasing still pass.
        assert!(!f.evaluate("OO전자, 1,000억 유상증자 결정").blocked);
        assert!(
            !f.evaluate("Company X to issue $1B convertible bonds")
                .blocked
        );
        // "감사의견 적정" is a reassurance wire: the audit found no problem,
        // so with a mine keyword co-occurring the headline is a false-alarm
        // bad-news candidate and is blocked from lighting the risk cell.
        assert!(f.evaluate("OO전자, 감사의견 적정 판정").blocked);
    }
}
