//! Jev judgment engine: 6 actions × 4 guards × convergence gate (contracts §5).
//!
//! Actions (§5.1) — every action is a *recommendation*, never an order:
//!
//! | Action | Meaning |
//! |---|---|
//! | [`JevAction::Buy`] | "오늘 매수 고려 추천" (#1~#3) |
//! | [`JevAction::Sell`] | "청산 검토 경보" (registered holdings only) |
//! | [`JevAction::Hold`] | 신호 유지, 신규 진입 재고 |
//! | [`JevAction::Neutral`] | 근거 부족 (no central display) |
//! | [`JevAction::Rotate`] | 갈아타기 고려 추천 (another eligible KOSPI leader) |
//! | [`JevAction::RiskOff`] | 전면 현금화 검토 경보 |
//!
//! Guards (§5.3 `guard`): mine cells clear, DART fresh, gate passed, within
//! time lock, recommendation-only (structurally always `true` here).
//!
//! Fail-closed (§5.2): `dart_fresh == false` never yields [`JevAction::Buy`]
//! or [`JevAction::Rotate`] — the action is downgraded to
//! [`JevAction::Hold`]/[`JevAction::Neutral`]. System-risk cells
//! (`C01-08`/`C02-01`/`C04-04`, polarity ≤ −0.50) escalate to
//! [`JevAction::RiskOff`].

use cockpit_core::gate::FreshnessCheck;
use cockpit_core::CellId;
use serde::{Deserialize, Serialize};

/// Cell `C01-08` (VIX / global volatility) — system-risk cell.
pub const CELL_VIX: &str = "C01-08";
/// Cell `C02-01` (Middle-East geopolitics) — system-risk cell.
pub const CELL_GEOPOLITICS: &str = "C02-01";
/// Cell `C04-04` (rates / bond market) — system-risk cell.
pub const CELL_RATES: &str = "C04-04";

/// Convergence-gate mode (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    /// Phase 1 shadow: `U >= 2 && K >= 2`.
    Shadow,
    /// Live: `U >= 4 && K >= 2`, or official disclosure ≥ 1 && `U >= 2`.
    Live,
}

impl GateMode {
    /// Minimum independent sources for the plain gate path.
    pub fn min_u(self) -> u32 {
        match self {
            GateMode::Shadow => 2,
            GateMode::Live => 4,
        }
    }

    /// Minimum distinct categories (always `2`).
    pub fn min_k(self) -> u32 {
        2
    }
}

/// The six Jev actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JevAction {
    /// 오늘 매수 고려 추천 (#1~#3).
    Buy,
    /// 청산 검토 경보 (registered holdings only).
    Sell,
    /// 신호 유지, 신규 진입 재고.
    Hold,
    /// 근거 부족 — 중앙 창 무표출.
    Neutral,
    /// 갈아타기 고려 추천 (다른 업종의 KOSPI 대장주).
    Rotate,
    /// 전면 현금화 검토 경보.
    RiskOff,
}

impl JevAction {
    /// String form used in the DB / IPC (`BUY`, `SELL`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            JevAction::Buy => "BUY",
            JevAction::Sell => "SELL",
            JevAction::Hold => "HOLD",
            JevAction::Neutral => "NEUTRAL",
            JevAction::Rotate => "ROTATE",
            JevAction::RiskOff => "RISK_OFF",
        }
    }

    /// Parses the DB/IPC string form.
    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s {
            "BUY" => Some(JevAction::Buy),
            "SELL" => Some(JevAction::Sell),
            "HOLD" => Some(JevAction::Hold),
            "NEUTRAL" => Some(JevAction::Neutral),
            "ROTATE" => Some(JevAction::Rotate),
            "RISK_OFF" => Some(JevAction::RiskOff),
            _ => None,
        }
    }

    /// Actions that create a new position recommendation.
    pub fn is_entry_action(self) -> bool {
        matches!(self, JevAction::Buy | JevAction::Rotate)
    }
}

/// The four guards attached to every verdict (§5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JevGuardSnapshot {
    /// No mine cell (`C09-06`/`C09-07`) lit for this ticker.
    pub mine_cells_clear: bool,
    /// Open DART refreshed within 60 s (fail-closed gate passed).
    pub dart_fresh: bool,
    /// Convergence gate (`U`,`K`) passed in the current mode.
    pub gate_passed: bool,
    /// Within the `15:10` time lock (phase was `Active` at decision time).
    pub within_time_lock: bool,
    /// Structurally always `true`: outputs are recommendations only.
    pub recommendation_only: bool,
}

/// Full Jev verdict for one ticker evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JevVerdict {
    /// Final action after guards and fail-closed downgrades.
    pub action: JevAction,
    /// The action desired before guard downgrades (for audit).
    pub raw_action: JevAction,
    /// Guard snapshot.
    pub guard: JevGuardSnapshot,
    /// Korean reason line for the central window.
    pub reason_ko: String,
}

/// Input signals for one Jev evaluation.
#[derive(Debug, Clone, Copy)]
pub struct JevInput<'a> {
    /// Ticker under judgment.
    pub ticker: &'a str,
    /// Mine cells (`C09-06`/`C09-07`) currently lit.
    pub mine_cells_lit: bool,
    /// Convergence-gate inputs: independent sources.
    pub independent_sources: u32,
    /// Convergence-gate inputs: distinct categories.
    pub categories: u32,
    /// `true` when ≥ 1 official DART disclosure backs the signal
    /// (unlocks the `Live` gate alternative path).
    pub has_official_disclosure: bool,
    /// Current KST market phase.
    pub phase: crate::timeline::KstMarketPhase,
    /// System-risk cell polarities keyed by cell id (`C01-08`...).
    pub system_risk_polarity: &'a [(CellId, f64)],
}

impl<'a> JevInput<'a> {
    /// Convergence-gate evaluation in the given mode.
    pub fn gate_passed(&self, mode: GateMode) -> bool {
        let u_ok = self.independent_sources >= mode.min_u();
        let k_ok = self.categories >= mode.min_k();
        let official_ok = matches!(mode, GateMode::Live)
            && self.has_official_disclosure
            && self.independent_sources >= 2;
        u_ok && k_ok || official_ok
    }
}

/// Evaluates the Jev judgment for one ticker with an explicit UTC timestamp
/// to enforce KRX weekday trading-day guards in addition to phase locks.
pub fn judge_at(
    input: JevInput<'_>,
    mode: GateMode,
    dart: &FreshnessCheck,
    utc: chrono::DateTime<chrono::Utc>,
) -> JevVerdict {
    if !crate::timeline::is_krx_trading_day_kst(utc) {
        let gate_passed = input.gate_passed(mode);
        let raw_action = if gate_passed {
            JevAction::Buy
        } else {
            JevAction::Neutral
        };
        let guard = JevGuardSnapshot {
            mine_cells_clear: !input.mine_cells_lit,
            dart_fresh: dart.allowed,
            gate_passed,
            within_time_lock: false,
            recommendation_only: true,
        };
        let action = if guard.mine_cells_clear && guard.dart_fresh && gate_passed {
            JevAction::Hold
        } else {
            JevAction::Neutral
        };
        return JevVerdict {
            action,
            raw_action,
            guard,
            reason_ko: "주말 휴장일(KST 토/일): 신규 추천 생성 불가".to_string(),
        };
    }
    judge(input, mode, dart)
}

/// Evaluates the Jev judgment for one ticker.
///
/// Ordering: `RISK_OFF` escalation > mine block > time lock > DART
/// fail-closed > gate > raw signal.
pub fn judge(input: JevInput<'_>, mode: GateMode, dart: &FreshnessCheck) -> JevVerdict {
    let gate_passed = input.gate_passed(mode);
    let within_time_lock = input.phase.allows_pick_generation();
    let guard = JevGuardSnapshot {
        mine_cells_clear: !input.mine_cells_lit,
        dart_fresh: dart.allowed,
        gate_passed,
        within_time_lock,
        recommendation_only: true,
    };

    // Raw signal from gate strength.
    let raw_action = if gate_passed {
        JevAction::Buy
    } else {
        JevAction::Neutral
    };

    // 1. System-risk escalation (C01-08 / C02-01 / C04-04 ≤ -0.50).
    let system_risk = input
        .system_risk_polarity
        .iter()
        .any(|(cell, pol)| is_system_risk_cell(*cell) && *pol <= -0.50);
    if system_risk {
        return JevVerdict {
            action: JevAction::RiskOff,
            raw_action,
            guard,
            reason_ko:
                "시스템 리스크 셀 점등(C01-08/C02-01/C04-04, 극성 ≤ -0.50): 전면 현금화 검토 경보"
                    .into(),
        };
    }

    // 2. Mine cells lit: never an entry recommendation.
    if !guard.mine_cells_clear {
        return JevVerdict {
            action: JevAction::Neutral,
            raw_action,
            guard,
            reason_ko: "지뢰 셀(C09-06/C09-07) 점등: 추천 생성 차단".into(),
        };
    }

    // 3. Time lock (15:10 rule).
    if !guard.within_time_lock {
        let reason = match input.phase {
            crate::timeline::KstMarketPhase::Locked => "15:10 신규 추천 잠금(LOCKED)".to_string(),
            crate::timeline::KstMarketPhase::EodFlat => {
                "15:20 당일 완결(EXPIRED): 청산 검토 안내".to_string()
            }
            crate::timeline::KstMarketPhase::Scored => "15:35 이후: 전진 채점 구간".to_string(),
            crate::timeline::KstMarketPhase::PreOpen => {
                "장 시작 전(PreOpen): 추천 생성 불가".to_string()
            }
            crate::timeline::KstMarketPhase::Active => "시간락 가드 통과".to_string(),
        };
        let action = if guard.dart_fresh && gate_passed {
            JevAction::Hold
        } else {
            JevAction::Neutral
        };
        return JevVerdict {
            action,
            raw_action,
            guard,
            reason_ko: reason,
        };
    }

    // 4. DART fail-closed downgrade: stale DART never yields Buy/Rotate.
    if !guard.dart_fresh {
        let action = if guard.gate_passed {
            JevAction::Hold
        } else {
            JevAction::Neutral
        };
        return JevVerdict {
            action,
            raw_action,
            guard,
            reason_ko: "DART 60초 미갱신(Fail-Closed): BUY/ROTATE → HOLD/NEUTRAL 강등".into(),
        };
    }

    // 5. All guards clear.
    JevVerdict {
        action: raw_action,
        raw_action,
        guard,
        reason_ko: if gate_passed {
            "게이트 통과 + 지뢰 무점등 + DART 신선 + 시간락 내: BUY 추천".into()
        } else {
            "근거 부족(게이트 미통과): 중앙 창 무표출".into()
        },
    }
}

/// True when the cell is one of the system-risk cells (`C01-08`, `C02-01`,
/// `C04-04`).
pub fn is_system_risk_cell(cell: CellId) -> bool {
    let s = cell.to_string();
    s == CELL_VIX || s == CELL_GEOPOLITICS || s == CELL_RATES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{kst_phase_at, KstMarketPhase};
    use chrono::TimeZone;

    fn dart_ok() -> FreshnessCheck {
        FreshnessCheck {
            allowed: true,
            decision: cockpit_core::GateDecision::Allow,
            age_sec: Some(12),
        }
    }

    fn dart_stale() -> FreshnessCheck {
        FreshnessCheck {
            allowed: false,
            decision: cockpit_core::GateDecision::BlockedStaleDart,
            age_sec: Some(90),
        }
    }

    fn input_active() -> JevInput<'static> {
        JevInput {
            ticker: "042700",
            mine_cells_lit: false,
            independent_sources: 3,
            categories: 3,
            has_official_disclosure: false,
            phase: KstMarketPhase::Active,
            system_risk_polarity: &[],
        }
    }

    #[test]
    fn shadow_gate_thresholds() {
        let mut i = input_active();
        i.independent_sources = 2;
        i.categories = 2;
        assert!(i.gate_passed(GateMode::Shadow));
        assert!(!i.gate_passed(GateMode::Live));

        i.independent_sources = 1;
        assert!(!i.gate_passed(GateMode::Shadow));
        i.categories = 1;
        i.independent_sources = 5;
        assert!(!i.gate_passed(GateMode::Shadow)); // K < 2
    }

    #[test]
    fn live_gate_official_disclosure_path() {
        let mut i = input_active();
        i.independent_sources = 2;
        i.categories = 1;
        i.has_official_disclosure = true;
        // K=1 fails the main path; the official path (disclosure >= 1 &&
        // U >= 2) unlocks the Live gate anyway.
        assert!(i.gate_passed(GateMode::Live));
        // Without the disclosure the strict Live path (U>=4, K>=2) fails.
        i.has_official_disclosure = false;
        assert!(!i.gate_passed(GateMode::Live));
    }

    #[test]
    fn active_all_clear_yields_buy() {
        let v = judge(input_active(), GateMode::Shadow, &dart_ok());
        assert_eq!(v.action, JevAction::Buy);
        assert_eq!(v.raw_action, JevAction::Buy);
        assert!(
            v.guard.mine_cells_clear
                && v.guard.dart_fresh
                && v.guard.gate_passed
                && v.guard.within_time_lock
        );
        assert!(v.guard.recommendation_only);
    }

    #[test]
    fn dart_fail_closed_downgrades_buy_to_hold() {
        let v = judge(input_active(), GateMode::Shadow, &dart_stale());
        assert_eq!(v.action, JevAction::Hold);
        assert!(!v.guard.dart_fresh);
        assert!(!v.action.is_entry_action());
    }

    #[test]
    fn dart_fail_closed_downgrades_weak_to_neutral() {
        let mut i = input_active();
        i.independent_sources = 1; // gate fails too
        let v = judge(i, GateMode::Shadow, &dart_stale());
        assert_eq!(v.action, JevAction::Neutral);
    }

    #[test]
    fn locked_phase_blocks_entry_actions() {
        for phase in [
            KstMarketPhase::Locked,
            KstMarketPhase::EodFlat,
            KstMarketPhase::Scored,
        ] {
            let mut i = input_active();
            i.phase = phase;
            let v = judge(i, GateMode::Shadow, &dart_ok());
            assert!(!v.action.is_entry_action(), "{phase:?} must not Buy/Rotate");
        }
    }

    #[test]
    fn mine_cells_lit_blocks_entry() {
        let mut i = input_active();
        i.mine_cells_lit = true;
        let v = judge(i, GateMode::Shadow, &dart_ok());
        assert_eq!(v.action, JevAction::Neutral);
    }

    #[test]
    fn system_risk_escalates_to_risk_off() {
        let cells = [
            (CELL_VIX.parse::<CellId>().unwrap(), -0.62_f64),
            (CELL_GEOPOLITICS.parse::<CellId>().unwrap(), -0.51_f64),
            (CELL_RATES.parse::<CellId>().unwrap(), -0.50_f64),
        ];
        for (cell, pol) in cells {
            let mut i = input_active();
            let risk = [(cell, pol)];
            i.system_risk_polarity = &risk;
            let v = judge(i, GateMode::Shadow, &dart_ok());
            assert_eq!(v.action, JevAction::RiskOff, "cell {cell}");
        }
        // Just above threshold: no escalation.
        let mut i = input_active();
        let vix = CELL_VIX.parse::<CellId>().unwrap();
        let risk = [(vix, -0.49_f64)];
        i.system_risk_polarity = &risk;
        let v = judge(i, GateMode::Shadow, &dart_ok());
        assert_eq!(v.action, JevAction::Buy);
    }

    #[test]
    fn action_str_round_trip() {
        for a in [
            JevAction::Buy,
            JevAction::Sell,
            JevAction::Hold,
            JevAction::Neutral,
            JevAction::Rotate,
            JevAction::RiskOff,
        ] {
            assert_eq!(JevAction::from_str_lossy(a.as_str()), Some(a));
        }
        assert_eq!(JevAction::from_str_lossy("NOPE"), None);
    }

    #[test]
    fn timeline_phase_source_matches() {
        // 2026-11-27 15:12 KST is Locked.
        let utc = chrono::Utc
            .with_ymd_and_hms(2026, 11, 27, 6, 12, 0)
            .unwrap();
        assert_eq!(kst_phase_at(utc), KstMarketPhase::Locked);
    }

    #[test]
    fn judge_at_blocks_entry_on_weekend() {
        // 2026-11-28 10:00 KST (Saturday) -> within_time_lock false, never Buy/Rotate.
        let sat = chrono::DateTime::parse_from_rfc3339("2026-11-28T10:00:00+09:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let v = judge_at(input_active(), GateMode::Shadow, &dart_ok(), sat);
        assert!(!v.guard.within_time_lock);
        assert!(!v.action.is_entry_action());
        assert_eq!(v.action, JevAction::Hold);
    }
}
