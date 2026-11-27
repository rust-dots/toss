//! Recommended-pick holding playbook engine (Wave 4, read-only guidance).
//!
//! For every registered holding ([`cockpit_core::WatchlistHolding`] rows the
//! app layer passes in), [`build_holding_playbook`] derives a deterministic
//! action, urgency, price guides and 3-step Korean action guide from:
//!
//! - lit risk cells (incl. the dilution/audit mines `C09-06`/`C09-07`),
//! - P&L (`pnl_pct`, or qualitative thresholds when the avg entry price is
//!   unknown — −3% / +4% / +7%),
//! - the current [`MarketRegime`] from the hourly situation report.
//!
//! **Zero order surface**: every output is a reference playbook only —
//! "실제 주문은 토스 앱/WTS에서 직접 수행".

use serde::{Deserialize, Serialize};

use crate::recommender::risk_cell_alerting;
use crate::situation::{MarketRegime, LIT_THRESHOLD};
use cockpit_core::Heatmap;

/// Dilution mine cell `C09-06` (유증·CB·BW 지뢰).
pub const MINE_C09_06: &str = "C09-06";
/// Audit-opinion mine cell `C09-07` (관리·감사의견 차단).
pub const MINE_C09_07: &str = "C09-07";
/// Short-term overheating alert cell `C10-10` (단기 과열 경보).
pub const OVERHEAT_C10_10: &str = "C10-10";

/// The five playbook actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlaybookAction {
    /// 추세 유지 ( Hold ).
    Hold,
    /// 절반 익절 + 잔여 트레일링 ( TrimProfit ).
    TrimProfit,
    /// 방어 관찰: 비중 축소 검토 ( DefendWatch ).
    DefendWatch,
    /// 손절 경보 ( CutLossAlert ).
    CutLossAlert,
    /// 갈아타기 후보 검토 ( RotateCandidate ).
    RotateCandidate,
}

impl PlaybookAction {
    /// DB/IPC string form.
    pub fn as_str(self) -> &'static str {
        match self {
            PlaybookAction::Hold => "HOLD",
            PlaybookAction::TrimProfit => "TRIM_PROFIT",
            PlaybookAction::DefendWatch => "DEFEND_WATCH",
            PlaybookAction::CutLossAlert => "CUT_LOSS_ALERT",
            PlaybookAction::RotateCandidate => "ROTATE_CANDIDATE",
        }
    }
}

/// Playbook urgency ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlaybookUrgency {
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// Critical.
    Critical,
}

impl PlaybookUrgency {
    /// DB/IPC string form.
    pub fn as_str(self) -> &'static str {
        match self {
            PlaybookUrgency::Low => "LOW",
            PlaybookUrgency::Medium => "MEDIUM",
            PlaybookUrgency::High => "HIGH",
            PlaybookUrgency::Critical => "CRITICAL",
        }
    }
}

/// Rotation / replacement candidate suggested alongside a defensive action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplaceCandidate {
    /// 6-digit short code (0% commission ETF or 1조+ leader).
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// Korean reason for the replacement suggestion.
    pub reason_ko: String,
    /// Confidence in `[0, 1]`.
    pub confidence: f64,
}

/// One holding's read-only playbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoldingPlaybook {
    /// Watchlist row id.
    pub holding_id: i64,
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// `HOLDING` or `WATCH`.
    pub kind: String,
    /// Average entry price (unknown for WATCH rows).
    pub avg_entry_price: Option<f64>,
    /// Latest reference price, when known.
    pub current_price_ref: Option<f64>,
    /// Owned quantity.
    pub quantity: Option<i64>,
    /// P&L percent vs. avg entry, when computable.
    pub pnl_pct: Option<f64>,
    /// The derived action.
    pub action: PlaybookAction,
    /// Urgency.
    pub urgency: PlaybookUrgency,
    /// Reference stop-loss price (display-only).
    pub stop_loss_ref: Option<f64>,
    /// Reference take-profit level 1 (display-only).
    pub take_profit_1_ref: Option<f64>,
    /// Reference take-profit level 2 (display-only).
    pub take_profit_2_ref: Option<f64>,
    /// `NONE`/`WATCH`/`WARN`/`ALERT`.
    pub alert_level: String,
    /// Risk cells currently alerting.
    pub risk_cells_alerting: Vec<String>,
    /// Bullish cells currently lit.
    pub bullish_cells_lit: Vec<String>,
    /// One-line impact from the hourly situation (regime / flips).
    pub hourly_situation_impact_ko: String,
    /// Conditions that would invalidate this playbook.
    pub invalidation_triggers_ko: Vec<String>,
    /// Concrete 3-step Korean action guide.
    pub action_steps_ko: Vec<String>,
    /// Evidence headlines backing this playbook.
    pub evidence_headlines: Vec<crate::situation::EvidenceHeadline>,
    /// Replacement candidate, when a defensive action fires.
    pub replace_candidate: Option<ReplaceCandidate>,
    /// Fixed read-only notice.
    pub read_only_notice_ko: String,
}

/// Aggregated cell context for one holding.
struct CellContext {
    risk_alerting: Vec<String>,
    bullish_lit: Vec<String>,
    mines: Vec<String>,
    overheating: bool,
}

/// Gathers lit risk/bullish/mine cells for the holding.
fn gather_cells(heatmap: &Heatmap, risk_cells: &[String], bullish_cells: &[String]) -> CellContext {
    let risk_alerting: Vec<String> = risk_cells
        .iter()
        .filter(|c| risk_cell_alerting(heatmap, c))
        .cloned()
        .collect();
    let bullish_lit: Vec<String> = bullish_cells
        .iter()
        .filter(|c| {
            c.parse::<cockpit_core::CellId>()
                .ok()
                .and_then(|id| heatmap.cell(id))
                .map(|s| s.attention_score >= LIT_THRESHOLD)
                .unwrap_or(false)
                && polarity_positive(heatmap, c)
        })
        .cloned()
        .collect();
    let mines: Vec<String> = risk_alerting
        .iter()
        .filter(|c| c.as_str() == MINE_C09_06 || c.as_str() == MINE_C09_07)
        .cloned()
        .collect();
    let overheating = risk_cell_alerting(heatmap, OVERHEAT_C10_10)
        || bullish_cells.iter().any(|c| c.as_str() == OVERHEAT_C10_10);
    CellContext {
        risk_alerting,
        bullish_lit,
        mines,
        overheating,
    }
}

/// True when the cell's polarity is bullish (>= +0.25 emerald band).
fn polarity_positive(heatmap: &Heatmap, cell: &str) -> bool {
    cell.parse::<cockpit_core::CellId>()
        .ok()
        .and_then(|id| heatmap.cell(id))
        .map(|s| s.polarity >= 0.25)
        .unwrap_or(false)
}

/// Reference stop-loss pct: −3% base, −2.5% at full confidence.
fn stop_loss_pct(confidence: f64) -> f64 {
    -(3.0 - 0.5 * confidence.clamp(0.0, 1.0))
}

/// Reference take-profit 1 pct: +4% base, +6% at full confidence.
fn take_profit_1_pct(confidence: f64) -> f64 {
    4.0 + 2.0 * confidence.clamp(0.0, 1.0)
}

/// Reference take-profit 2 pct: +7% base, +10% at full confidence.
fn take_profit_2_pct(confidence: f64) -> f64 {
    7.0 + 3.0 * confidence.clamp(0.0, 1.0)
}

/// Rounds a reference price onto the KRX tick grid (5원 단위 이상).
fn round_tick(p: f64) -> f64 {
    if p <= 0.0 {
        return 0.0;
    }
    let step = if p >= 500_000.0 {
        1000.0
    } else if p >= 100_000.0 {
        500.0
    } else if p >= 50_000.0 {
        100.0
    } else if p >= 10_000.0 {
        50.0
    } else if p >= 5_000.0 {
        10.0
    } else {
        5.0
    };
    (p / step).round() * step
}

/// Builds the playbook for one holding (read-only guidance only).
///
/// `pnl_pct` may be `None` when the average entry price is unknown; the
/// qualitative thresholds (−3% / +4% / +7%) still apply via cell evidence
/// and price refs. `replace_hint` (ticker, name, confidence) names the
/// rotation target surfaced for defensive actions.
#[allow(clippy::too_many_arguments)]
pub fn build_holding_playbook(
    holding_id: i64,
    ticker: &str,
    name_ko: &str,
    kind: &str,
    avg_entry_price: Option<f64>,
    current_price_ref: Option<f64>,
    quantity: Option<i64>,
    pnl_pct: Option<f64>,
    heatmap: &Heatmap,
    risk_cells: &[String],
    bullish_cells: &[String],
    regime: MarketRegime,
    situation_flip_ko: Option<&str>,
    evidence_headlines: Vec<crate::situation::EvidenceHeadline>,
    replace_hint: Option<(&str, &str, f64)>,
) -> HoldingPlaybook {
    let ctx = gather_cells(heatmap, risk_cells, bullish_cells);

    // P&L: explicit, or derived from price refs when avg entry is known.
    let pnl = pnl_pct.or_else(|| match (avg_entry_price, current_price_ref) {
        (Some(avg), Some(cur)) if avg > 0.0 => Some((cur / avg - 1.0) * 100.0),
        _ => None,
    });

    // ---- Action ladder (highest urgency first) -------------------------
    let (action, urgency, confidence) = if !ctx.mines.is_empty() {
        // 지뢰셀 점등 → RotateCandidate 또는 CutLossAlert (Critical).
        let a = if pnl.is_some_and(|p| p <= -3.0) {
            PlaybookAction::CutLossAlert
        } else {
            PlaybookAction::RotateCandidate
        };
        (a, PlaybookUrgency::Critical, 0.95)
    } else if risk_at_least(&ctx, 3)
        || pnl.is_some_and(|p| p <= -3.0)
        || (regime == MarketRegime::RiskOff && !ctx.risk_alerting.is_empty())
    {
        // 위험셀 >= 3, pnl <= -3%, 또는 RiskOff + 악재셀.
        let a = if risk_at_least(&ctx, 3) && regime == MarketRegime::RiskOff {
            PlaybookAction::RotateCandidate
        } else {
            PlaybookAction::CutLossAlert
        };
        (a, PlaybookUrgency::Critical, 0.9)
    } else if risk_at_least(&ctx, 2) {
        // 위험셀 == 2 → DefendWatch (High).
        (PlaybookAction::DefendWatch, PlaybookUrgency::High, 0.8)
    } else if pnl.is_some_and(|p| p >= 4.0) || ctx.overheating {
        // +4% 이상 또는 단기과열 → TrimProfit (Medium).
        (PlaybookAction::TrimProfit, PlaybookUrgency::Medium, 0.7)
    } else if !ctx.bullish_lit.is_empty() && ctx.risk_alerting.is_empty() {
        // 강세셀 점등 + 위험셀 0 → Hold (Low).
        (PlaybookAction::Hold, PlaybookUrgency::Low, 0.75)
    } else {
        // 기본: 신호 없음 → Hold (Low).
        (PlaybookAction::Hold, PlaybookUrgency::Low, 0.5)
    };

    // ---- Alert level (watchlist ladder) --------------------------------
    let n_risk = ctx.risk_alerting.len();
    let alert_level = if !ctx.mines.is_empty() || n_risk >= 3 {
        "ALERT"
    } else if n_risk == 2 {
        "WARN"
    } else if n_risk == 1 {
        "WATCH"
    } else {
        "NONE"
    }
    .to_string();

    // ---- Price guides (display-only) -----------------------------------
    let base = current_price_ref.filter(|p| *p > 0.0).or(avg_entry_price);
    let (stop_loss_ref, take_profit_1_ref, take_profit_2_ref) = match base {
        Some(b) if b > 0.0 => (
            Some(round_tick(b * (1.0 + stop_loss_pct(confidence) / 100.0))),
            Some(round_tick(
                b * (1.0 + take_profit_1_pct(confidence) / 100.0),
            )),
            Some(round_tick(
                b * (1.0 + take_profit_2_pct(confidence) / 100.0),
            )),
        ),
        _ => (None, None, None),
    };

    // ---- Replacement candidate ------------------------------------------
    let needs_replace = matches!(
        action,
        PlaybookAction::CutLossAlert | PlaybookAction::RotateCandidate
    );
    let replace_candidate = if needs_replace {
        replace_hint.map(|(t, n, conf)| ReplaceCandidate {
            ticker: t.to_string(),
            name_ko: n.to_string(),
            reason_ko: format!(
                "{name_ko}({ticker}) {action_ko} 조치 검토: 위험 셀 점등 {cells} — {t}({n}) 갈아타기 후보",
                action_ko = action.as_str(),
                cells = if ctx.risk_alerting.is_empty() {
                    "PnL 기준".to_string()
                } else {
                    ctx.risk_alerting.join(", ")
                },
            ),
            confidence: conf.clamp(0.0, 1.0),
        })
    } else {
        None
    };

    // ---- Korean guides ---------------------------------------------------
    let hourly_situation_impact_ko = build_impact_ko(regime, situation_flip_ko, &ctx);
    let invalidation_triggers_ko = build_invalidation_ko(&action, &ctx, regime);
    let action_steps_ko =
        build_action_steps_ko(&action, pnl, stop_loss_ref, take_profit_1_ref, &ctx);

    HoldingPlaybook {
        holding_id,
        ticker: ticker.to_string(),
        name_ko: name_ko.to_string(),
        kind: kind.to_string(),
        avg_entry_price,
        current_price_ref,
        quantity,
        pnl_pct: pnl,
        action,
        urgency,
        stop_loss_ref,
        take_profit_1_ref,
        take_profit_2_ref,
        alert_level,
        risk_cells_alerting: ctx.risk_alerting,
        bullish_cells_lit: ctx.bullish_lit,
        hourly_situation_impact_ko,
        invalidation_triggers_ko,
        action_steps_ko,
        evidence_headlines,
        replace_candidate,
        read_only_notice_ko: READ_ONLY_NOTICE.to_string(),
    }
}

/// Fixed read-only notice on every playbook.
pub const READ_ONLY_NOTICE: &str = "참고 대응책 가이드 — 실제 주문은 토스 앱/WTS에서 직접 수행";

/// Count of alerting risk cells excluding the mine cells.
fn non_mine_risk_count(ctx: &CellContext) -> usize {
    ctx.risk_alerting
        .iter()
        .filter(|c| c.as_str() != MINE_C09_06 && c.as_str() != MINE_C09_07)
        .count()
}

/// True when non-mine alerting risk cells reach `n`.
fn risk_at_least(ctx: &CellContext, n: usize) -> bool {
    non_mine_risk_count(ctx) >= n
}

/// Korean one-line impact from the hourly situation.
fn build_impact_ko(regime: MarketRegime, flip_ko: Option<&str>, ctx: &CellContext) -> String {
    let regime_ko = match regime {
        MarketRegime::RiskOn => "RISK_ON(위험선호)",
        MarketRegime::Neutral => "NEUTRAL(중립)",
        MarketRegime::Caution => "CAUTION(주의)",
        MarketRegime::RiskOff => "RISK_OFF(위험회피)",
    };
    let cell_ko = if !ctx.mines.is_empty() {
        format!(" 지뢰 셀({}) 점등.", ctx.mines.join(", "))
    } else if !ctx.risk_alerting.is_empty() {
        format!(" 위험 셀({}) 점등.", ctx.risk_alerting.join(", "))
    } else if !ctx.bullish_lit.is_empty() {
        format!(" 강세 셀({}) 점등.", ctx.bullish_lit.join(", "))
    } else {
        " 점등 셀 없음.".to_string()
    };
    let flip_ko = flip_ko.unwrap_or("");
    format!("정세 {regime_ko}.{cell_ko}{flip_ko}")
}

/// Korean invalidation triggers per action.
fn build_invalidation_ko(
    action: &PlaybookAction,
    ctx: &CellContext,
    regime: MarketRegime,
) -> Vec<String> {
    let mut v = Vec::new();
    match action {
        PlaybookAction::Hold => {
            v.push(format!(
                "위험 셀 점등 시 (현재 위험 셀 {}개)",
                ctx.risk_alerting.len()
            ));
            if regime == MarketRegime::Caution || regime == MarketRegime::RiskOff {
                v.push("정세 CAUTION/RISK_OFF 전환 시".to_string());
            }
        }
        PlaybookAction::TrimProfit => {
            v.push("단기과열 해제 후 거래대금 급감 시".to_string());
            v.push("체결강도 붕괴(120% 미만) 시".to_string());
        }
        PlaybookAction::DefendWatch => {
            v.push("위험 셀 3개 이상 확대 시".to_string());
            v.push("지뢰 셀(C09-06/C09-07) 점등 시 즉시 재평가".to_string());
        }
        PlaybookAction::CutLossAlert | PlaybookAction::RotateCandidate => {
            v.push("지뢰 셀 극성 호전(+0.25 이상) 시 재평가".to_string());
            v.push("정세 RISK_ON 전환 시 갈아타기 대신 유지 재검토".to_string());
        }
    }
    v
}

/// Korean 3-step action guide per action.
fn build_action_steps_ko(
    action: &PlaybookAction,
    pnl: Option<f64>,
    stop_loss_ref: Option<f64>,
    tp1_ref: Option<f64>,
    ctx: &CellContext,
) -> Vec<String> {
    let pnl_ko = pnl
        .map(|p| format!("현재 손익 {p:+.1}%"))
        .unwrap_or_else(|| "평단 미입력: 정성적 기준(−3%/+4%/+7%) 적용".to_string());
    let sl_ko = stop_loss_ref
        .map(|p| format!("{p:.0}원"))
        .unwrap_or_else(|| "−3% 라인".to_string());
    let tp_ko = tp1_ref
        .map(|p| format!("{p:.0}원"))
        .unwrap_or_else(|| "+4% 라인".to_string());

    match action {
        PlaybookAction::Hold => vec![
            format!(
                "1단계: 추세 유지 — {pnl_ko}, 강세 셀({}) 점등 중",
                ctx.bullish_lit.join(", ")
            ),
            format!("2단계: 손절선 상향 — 손절 기준 {}로 트레일링", sl_ko),
            "3단계: 위험 셀 신규 점등 시 즉시 재평가 (알림 유지)".to_string(),
        ],
        PlaybookAction::TrimProfit => vec![
            format!("1단계: 절반 익절 — {pnl_ko}, 1차 목표 {} 도달", tp_ko),
            format!("2단계: 잔여물 트레일링 — 손절선 {}로 상향 유지", sl_ko),
            "3단계: 단기과열 해제 후 재진입 여부 재평가 (추격 매수 금지)".to_string(),
        ],
        PlaybookAction::DefendWatch => vec![
            format!(
                "1단계: 비중 축소 검토 — {pnl_ko}, 위험 셀({})",
                ctx.risk_alerting.join(", ")
            ),
            format!("2단계: 손절선 {} 재확인 및 반등 시 1차 축소", sl_ko),
            "3단계: 위험 셀 3개 이상 확대 시 손절/로테이션 전환".to_string(),
        ],
        PlaybookAction::CutLossAlert => vec![
            format!("1단계: 손절 검토 — {pnl_ko}, 손절 기준 {}", sl_ko),
            "2단계: 물량 분할 정리 — 시초가 갭다운 시 즉시, 아닐 시 반등 분할".to_string(),
            "3단계: 재진입 금지 — 지뢰/위험 셀 해제 후 재평가".to_string(),
        ],
        PlaybookAction::RotateCandidate => vec![
            format!(
                "1단계: 갈아타기 후보 확인 — {pnl_ko}, 지뢰 셀({}) 점등",
                ctx.mines.join(", ")
            ),
            format!("2단계: 기존 종목 정리 — 손절 기준 {} 도달 시 실행", sl_ko),
            "3단계: 대체 후보 진입은 추천 화면의 가격 가이드 참고 (실제 주문은 직접 수행)"
                .to_string(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::situation::MarketRegime;
    use cockpit_core::{AttentionInputs, CellId};

    fn upd(hm: &mut Heatmap, cell: &str, u: u32, k: u32, v: u32, pol: f64) {
        hm.update_cell(
            cell.parse::<CellId>().unwrap(),
            AttentionInputs {
                independent_sources: u,
                categories: k,
                velocity_5m: v,
                polarity: pol,
            },
        );
    }

    fn args(risk: &[&str], bullish: &[&str]) -> (Vec<String>, Vec<String>) {
        (
            risk.iter().map(|s| s.to_string()).collect(),
            bullish.iter().map(|s| s.to_string()).collect(),
        )
    }

    fn build(
        heatmap: &Heatmap,
        risk: &[&str],
        bullish: &[&str],
        pnl: Option<f64>,
        regime: MarketRegime,
    ) -> HoldingPlaybook {
        let (risk_cells, bullish_cells) = args(risk, bullish);
        build_holding_playbook(
            1,
            "005930",
            "삼성전자",
            "HOLDING",
            Some(70_000.0),
            Some(70_000.0),
            Some(10),
            pnl,
            heatmap,
            &risk_cells,
            &bullish_cells,
            regime,
            None,
            Vec::new(),
            Some(("091160", "한전기술", 0.7)),
        )
    }

    #[test]
    fn read_only_notice_is_fixed() {
        let hm = Heatmap::new();
        let p = build(&hm, &["C01-03"], &["C03-02"], None, MarketRegime::Neutral);
        assert_eq!(p.read_only_notice_ko, READ_ONLY_NOTICE);
        assert_eq!(
            p.read_only_notice_ko,
            "참고 대응책 가이드 — 실제 주문은 토스 앱/WTS에서 직접 수행"
        );
    }

    #[test]
    fn mine_cell_lit_yields_critical_rotation_or_cut() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 2, -0.9);
        // pnl fine → RotateCandidate.
        let p = build(&hm, &["C09-06"], &[], Some(1.0), MarketRegime::Neutral);
        assert_eq!(p.action, PlaybookAction::RotateCandidate);
        assert_eq!(p.urgency, PlaybookUrgency::Critical);
        assert!(p.replace_candidate.is_some());
        // pnl <= -3% → CutLossAlert.
        let p2 = build(&hm, &["C09-06"], &[], Some(-4.0), MarketRegime::Neutral);
        assert_eq!(p2.action, PlaybookAction::CutLossAlert);
        assert_eq!(p2.urgency, PlaybookUrgency::Critical);
    }

    #[test]
    fn three_risk_cells_yield_cut_or_rotate_high() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        upd(&mut hm, "C02-04", 5, 2, 1, -0.6);
        upd(&mut hm, "C04-04", 5, 2, 1, -0.4);
        let p = build(
            &hm,
            &["C01-03", "C02-04", "C04-04"],
            &[],
            Some(0.5),
            MarketRegime::Neutral,
        );
        assert_eq!(p.alert_level, "ALERT");
        assert!(matches!(
            p.action,
            PlaybookAction::CutLossAlert | PlaybookAction::RotateCandidate
        ));
        assert!(p.urgency >= PlaybookUrgency::High);
    }

    #[test]
    fn pnl_minus_three_yields_cut_loss_even_without_cells() {
        let hm = Heatmap::new();
        let p = build(&hm, &["C01-03"], &[], Some(-3.5), MarketRegime::Neutral);
        assert_eq!(p.action, PlaybookAction::CutLossAlert);
        assert!(p.urgency >= PlaybookUrgency::High);
    }

    #[test]
    fn riskoff_with_bearish_cell_escalates() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        let p = build(&hm, &["C01-03"], &[], Some(0.0), MarketRegime::RiskOff);
        assert!(matches!(
            p.action,
            PlaybookAction::CutLossAlert | PlaybookAction::RotateCandidate
        ));
        assert!(p.urgency >= PlaybookUrgency::High);
    }

    #[test]
    fn two_risk_cells_yield_defend_watch_high() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.7);
        upd(&mut hm, "C02-04", 5, 2, 1, -0.5);
        let p = build(
            &hm,
            &["C01-03", "C02-04"],
            &[],
            Some(0.0),
            MarketRegime::Neutral,
        );
        assert_eq!(p.action, PlaybookAction::DefendWatch);
        assert_eq!(p.urgency, PlaybookUrgency::High);
        assert_eq!(p.alert_level, "WARN");
        assert!(!p.invalidation_triggers_ko.is_empty());
        let joined = p.action_steps_ko.join(" ");
        assert!(joined.contains("비중 축소") || joined.contains("손절선"));
    }

    #[test]
    fn pnl_plus_four_yields_trim_profit() {
        let hm = Heatmap::new();
        let p = build(
            &hm,
            &["C01-03"],
            &["C03-02"],
            Some(5.0),
            MarketRegime::Neutral,
        );
        assert_eq!(p.action, PlaybookAction::TrimProfit);
        assert_eq!(p.urgency, PlaybookUrgency::Medium);
        let joined = p.action_steps_ko.join(" ");
        assert!(joined.contains("절반 익절"));
        assert!(joined.contains("트레일링"));
    }

    #[test]
    fn overheating_cell_yields_trim_profit() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C10-10", 5, 2, 2, -0.5);
        let p = build(&hm, &["C10-10"], &[], Some(1.0), MarketRegime::Neutral);
        assert_eq!(p.action, PlaybookAction::TrimProfit);
    }

    #[test]
    fn bullish_only_yields_hold_low() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.7);
        let p = build(
            &hm,
            &["C01-03"],
            &["C03-02"],
            Some(1.0),
            MarketRegime::RiskOn,
        );
        assert_eq!(p.action, PlaybookAction::Hold);
        assert_eq!(p.urgency, PlaybookUrgency::Low);
        assert_eq!(p.bullish_cells_lit, vec!["C03-02"]);
        assert!(p.risk_cells_alerting.is_empty());
        let joined = p.action_steps_ko.join(" ");
        assert!(joined.contains("추세 유지"));
        assert!(joined.contains("손절선 상향"));
    }

    #[test]
    fn no_price_still_produces_playbook_with_qualitative_guide() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        upd(&mut hm, "C02-04", 5, 2, 1, -0.6);
        let (risk_cells, bullish_cells) = args(&["C01-03", "C02-04"], &[]);
        let p = build_holding_playbook(
            7,
            "005930",
            "삼성전자",
            "WATCH",
            None, // avg entry unknown
            None, // no price ref
            None,
            None, // pnl unknown
            &hm,
            &risk_cells,
            &bullish_cells,
            MarketRegime::Neutral,
            None,
            Vec::new(),
            None,
        );
        assert_eq!(p.action, PlaybookAction::DefendWatch);
        assert_eq!(p.urgency, PlaybookUrgency::High);
        assert!(p.pnl_pct.is_none() && p.stop_loss_ref.is_none());
        assert_eq!(p.action_steps_ko.len(), 3);
        let joined = p.action_steps_ko.join(" ");
        assert!(joined.contains("정성적 기준") || joined.contains("비중 축소"));
        assert!(p
            .action_steps_ko
            .iter()
            .all(|s| s.starts_with("1단계") || s.starts_with("2단계") || s.starts_with("3단계")));
    }

    #[test]
    fn single_risk_cell_no_price_still_guides() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        let (risk_cells, bullish_cells) = args(&["C01-03"], &[]);
        let p = build_holding_playbook(
            8,
            "005930",
            "삼성전자",
            "WATCH",
            None,
            None,
            None,
            None,
            &hm,
            &risk_cells,
            &bullish_cells,
            MarketRegime::Neutral,
            None,
            Vec::new(),
            None,
        );
        // 위험셀 1개 + 평단/가격 미입력: 정성적 기준 가이드는 반드시 생성.
        assert_eq!(p.action_steps_ko.len(), 3);
        assert!(p.pnl_pct.is_none());
        assert_eq!(p.alert_level, "WATCH");
        assert!(p
            .action_steps_ko
            .iter()
            .all(|s| s.starts_with("1단계") || s.starts_with("2단계") || s.starts_with("3단계")));
    }

    #[test]
    fn price_guides_derived_from_current_price_ref() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.7);
        let (risk_cells, bullish_cells) = args(&["C01-03"], &["C03-02"]);
        let p = build_holding_playbook(
            3,
            "005930",
            "삼성전자",
            "HOLDING",
            None,
            Some(10_000.0),
            Some(10),
            None,
            &hm,
            &risk_cells,
            &bullish_cells,
            MarketRegime::RiskOn,
            None,
            Vec::new(),
            None,
        );
        assert_eq!(p.current_price_ref, Some(10_000.0));
        let sl = p.stop_loss_ref.unwrap();
        let tp1 = p.take_profit_1_ref.unwrap();
        let tp2 = p.take_profit_2_ref.unwrap();
        assert!(sl < 10_000.0 && (sl / 10_000.0 - 1.0) * 100.0 > -3.5);
        assert!(tp1 > 10_000.0 && (tp1 / 10_000.0 - 1.0) * 100.0 < 6.5);
        assert!(tp2 > tp1);
    }

    #[test]
    fn watch_kind_no_panic_and_low_urgency_default() {
        let hm = Heatmap::new();
        let (risk_cells, bullish_cells) = args(&["C01-03"], &["C03-02"]);
        let p = build_holding_playbook(
            9,
            "005930",
            "삼성전자",
            "WATCH",
            None,
            None,
            None,
            None,
            &hm,
            &risk_cells,
            &bullish_cells,
            MarketRegime::Neutral,
            None,
            Vec::new(),
            None,
        );
        // No signals: default Hold/Low with the fixed notice.
        assert_eq!(p.action, PlaybookAction::Hold);
        assert_eq!(p.urgency, PlaybookUrgency::Low);
        assert_eq!(p.kind, "WATCH");
        assert_eq!(p.alert_level, "NONE");
    }

    #[test]
    fn action_str_and_urgency_str() {
        assert_eq!(PlaybookAction::TrimProfit.as_str(), "TRIM_PROFIT");
        assert_eq!(PlaybookAction::DefendWatch.as_str(), "DEFEND_WATCH");
        assert_eq!(PlaybookAction::CutLossAlert.as_str(), "CUT_LOSS_ALERT");
        assert_eq!(PlaybookAction::RotateCandidate.as_str(), "ROTATE_CANDIDATE");
        assert_eq!(PlaybookAction::Hold.as_str(), "HOLD");
        assert_eq!(PlaybookUrgency::Low.as_str(), "LOW");
        assert_eq!(PlaybookUrgency::Medium.as_str(), "MEDIUM");
        assert_eq!(PlaybookUrgency::High.as_str(), "HIGH");
        assert_eq!(PlaybookUrgency::Critical.as_str(), "CRITICAL");
    }

    #[test]
    fn regime_impact_line_is_korean() {
        let hm = Heatmap::new();
        let p = build(&hm, &[], &[], None, MarketRegime::Caution);
        assert!(p.hourly_situation_impact_ko.contains("CAUTION"));
        assert!(p.hourly_situation_impact_ko.contains("정세"));
    }

    #[test]
    fn three_steps_always_present() {
        let hm = Heatmap::new();
        let p = build(&hm, &["C01-03"], &[], Some(-5.0), MarketRegime::RiskOff);
        assert_eq!(p.action_steps_ko.len(), 3);
        assert!(p.evidence_headlines.is_empty());
        assert!(p.replace_candidate.is_some());
    }
}
