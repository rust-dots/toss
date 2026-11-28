//! Read-only recommendation cockpit engine (Phase 1 Wave 1 · 종환).
//!
//! Six modules built strictly on the `main`-branch `cockpit-core` contract:
//!
//! 1. [`openbot`] — atomic SHA-256 verified JSON bridge with DeepSeek
//!    (write `briefing_YYYYMMDD.json.tmp.<pid>` → `sync_all` → `rename`),
//!    plus a synthesized fallback briefing for when OpenBot is down.
//! 2. [`timeline`] — KST market phases for the same-day-flat design:
//!    `15:10` new-pick lock, `15:20` EOD flat, `15:35` forward scoring.
//! 3. [`jev`] — the 6-action judgment (`BUY/SELL/HOLD/NEUTRAL/ROTATE/RISK_OFF`)
//!    with the four guards and the Open DART 60 s fail-closed downgrade.
//! 4. [`recommender`] — mine-cell blocking, briefing × live-heatmap weighted
//!    top #1~#3 picks, reference entry/take-profit/stop-loss guides, and the
//!    `trace_ticker` flow arcs.
//! 5. [`watchlist`] — holding/watch risk-cell alert evaluation with a
//!    replace-hint ticker.
//! 6. [`scoring`] — same-day forward scoring scorecard (`15:35` `SCORED`).
//! 7. [`situation`] — hourly situation-change tracker: market regime
//!    (`RISK_ON`/`NEUTRAL`/`CAUTION`/`RISK_OFF`), cell deltas, sector
//!    shifts and holding alerts.
//! 8. [`playbook`] — read-only holding playbook engine: action, urgency,
//!    price guides and a 3-step Korean action guide per registered holding.
//! 9. [`sector_desk`] — promising sector brain (`오늘 전망 섹터`),
//!    `PRIME_VALUE_VOLUME` valuation+volume highlight, per-ticker mine
//!    isolation, and KRX tick-aligned `DownsideShieldPlan` (`max_loss <= 3%`).
//!
//! **Zero order surface**: this crate never builds, simulates, or transmits
//! orders. Every output is a recommendation or a reference price guide only
//! (`entry_price_guide` etc. are display hints, not order parameters), per
//! `docs/reports/abuji_data_contracts.md` §7.0.

pub mod breaking;
pub mod flow;
pub mod jev;
pub mod openbot;
pub mod playbook;
pub mod recommender;
pub mod scoring;
pub mod sector_desk;
pub mod situation;
pub mod timeline;
pub mod watchlist;

pub use breaking::{
    build_jarvis_command_briefing, evaluate_breaking_and_jarvis, evaluate_breaking_flashes,
    BreakingEngineInput, BreakingFlashVerdict, FlashStockSelection, JarvisCommandBriefing,
    JARVIS_READ_ONLY_NOTICE_KO, MAX_BREAKING_FLASHES, TICK_BREAKING_FLASHES_LIMIT,
};
pub use flow::{
    build_global_money_flow, one_sentence, BlueChipPick, ConvergedSignalItem, FlowSectorSeed,
    GlobalMoneyFlow, SectorFlowItem,
};
pub use jev::{GateMode, JevAction, JevGuardSnapshot, JevVerdict};
pub use openbot::{BriefingCandidate, OpenBotBriefing, RejectedCandidate, SourceRef};
pub use playbook::{
    build_holding_playbook, build_holding_playbook_v2, HoldingPlaybook, PlaybookAction,
    PlaybookUrgency, ReplaceCandidate,
};
pub use recommender::{
    generate_recommended_picks, generate_recommended_picks_v2,
    generate_recommended_picks_with_mine_state, trace_ticker, PickPricingMeta,
    RecommendedPickDraft, TickerMapEntry, TickerTraceResult, TraceFlowArc,
};
pub use scoring::{score_picks, ForwardScoreSummary, PickScoreInput, ScoredRecord};
pub use sector_desk::{
    build_downside_shield_plan, evaluate_promising_sector_desk,
    evaluate_stock_value_volume_and_shield, evaluate_ticker_mine_block,
    is_ticker_mine_blocked_for_buy, is_valid_krx_tick, krx_tick_krw, preview_shield_risk,
    round_krx_tick_down, round_krx_tick_up, DeskSellAlertItem, DownsideShieldPlan, HighlightTier,
    MineBlockVerdict, PromisingSectorDeskReport, QuoteMetricInput, SectorCandidateScore,
    SectorDeskInput, SectorMembership, SectorProspectSummary, SectorQuoteSnapshot,
    SectorStockDeskItem, ShieldBudgetPreview, TickerMineState, TickerQuoteMetrics,
    DEFAULT_MAX_LOSS_CAP_PCT, MIN_RISK_REWARD_RATIO, RISK_BUDGET_KRW,
    SECTOR_DESK_READ_ONLY_NOTICE_KO,
};
pub use situation::{
    classify_heatmap_regime, compute_hourly_situation, CellDeltaItem, CellSnapshotEntry,
    EvidenceHeadline, HourlySituationReport, MarketRegime, SectorShift,
};
pub use timeline::{
    is_eod_alert_window, is_krx_trading_day_kst, is_pick_generation_allowed, kst_phase_at,
    regular_session_open_at, KstMarketPhase,
};
pub use watchlist::{evaluate_holding_risks, WatchlistAlertEval};

use thiserror::Error;

/// Errors surfaced by the cockpit engine.
#[derive(Debug, Error)]
pub enum EngineError {
    /// JSON (de)serialization failure on a briefing or config file.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// Filesystem failure while writing/renaming the OpenBot bridge.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A cell id string did not parse as `C01-01`..`C10-10`.
    #[error("invalid cell id: {0}")]
    CellId(String),
    /// A briefing failed structural validation.
    #[error("invalid briefing: {0}")]
    Briefing(String),
    /// SHA-256 integrity mismatch between payload and `payload_sha256`.
    #[error("sha256 mismatch: expected {expected}, computed {computed}")]
    ShaMismatch {
        /// Digest recorded in the file.
        expected: String,
        /// Digest recomputed over the canonical payload.
        computed: String,
    },
    /// A cell id referenced by a briefing does not exist in the catalog.
    #[error("unknown cell id in briefing: {0}")]
    UnknownCell(String),
}

/// Canonical JSON serialization used for SHA-256 integrity: sorted keys,
/// no trailing whitespace (equivalent to `serde_json::Value` canonical form).
pub(crate) fn canonical_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", inner.join(","))
        }
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let inner: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).expect("key is a string"),
                        canonical_json(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        other => other.to_string(),
    }
}

/// Hex-encodes a SHA-256 digest.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let out = hasher.finalize();
    let mut s = String::with_capacity(out.len() * 2);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_json_is_key_sorted() {
        let v: serde_json::Value =
            serde_json::from_str(r#"{"b":1,"a":{"d":[2,1],"c":null}}"#).unwrap();
        assert_eq!(canonical_json(&v), r#"{"a":{"c":null,"d":[2,1]},"b":1}"#);
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        // sha256("abc")
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
