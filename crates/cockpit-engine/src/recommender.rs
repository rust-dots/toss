//! Heatmap-weighted recommender + TRACE FLOW (contracts §5.3, §6.2).
//!
//! `generate_recommended_picks` produces today's #1~#3 picks with:
//!
//! 1. **Mine-cell blocking** — a ticker whose risk cells include a lit mine
//!    cell (`C09-06`/`C09-07`, `polarity <= -0.25 && attention_score >=
//!    0.30`) is blocked outright (`abuji §1`, `§7.3 지뢰 종목 추천 금지`).
//! 2. **Briefing × live-heatmap weighted merge** — OpenBot briefing
//!    candidates are scored against live heatmap cells
//!    (`score = 0.55*briefing + 0.45*heat`), then ranked.
//! 3. **Reference price guides** — entry / take-profit (+3.5%~+6%) /
//!    stop-loss (−2.5%~−3%) computed from the live price; display-only, no
//!    order surface.
//!
//! `trace_ticker` returns cause cells and flow arcs for the TRACE FLOW
//! overlay (`weight = attention_score`,
//! `speed_ms = max(250, 1600 - v5m*250)`).

use std::collections::{HashMap, HashSet};

use cockpit_core::gate::FreshnessCheck;
use cockpit_core::{
    is_kospi_blue_chip_eligible, CellId, CellState, Heatmap, StockEligibilityInput,
    MAX_RECOMMENDATIONS,
};
use serde::{Deserialize, Serialize};

use crate::jev::{GateMode, JevAction};
use crate::openbot::OpenBotBriefing;
use crate::timeline::KstMarketPhase;

/// Mine cells (§1 지뢰/차단 셀).
pub const MINE_CELLS: [&str; 2] = ["C09-06", "C09-07"];
/// Overhang / block-deal alert cell (`C09-08`).
pub const OVERHANG_CELL: &str = "C09-08";
/// Minimum bullish polarity threshold (emerald band) for BUY evidence/scoring.
const BULLISH_POLARITY_MIN: f64 = 0.25;
/// Default 14-day ATR fallback (2.5%).
const DEFAULT_ATR_PCT: f64 = 0.025;

/// Pick lifecycle status (contracts §3 `recommended_picks.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PickStatus {
    /// Proposed at generation time.
    Proposed,
    /// Live session.
    Active,
    /// 15:10 lock.
    Locked,
    /// 15:20 same-day flat.
    Expired,
    /// 15:35 scored.
    Scored,
}

impl PickStatus {
    /// DB/IPC string form.
    pub fn as_str(self) -> &'static str {
        match self {
            PickStatus::Proposed => "PROPOSED",
            PickStatus::Active => "ACTIVE",
            PickStatus::Locked => "LOCKED",
            PickStatus::Expired => "EXPIRED",
            PickStatus::Scored => "SCORED",
        }
    }

    /// Initial status for a given phase.
    pub fn initial_for_phase(phase: KstMarketPhase) -> Self {
        match phase {
            KstMarketPhase::PreOpen | KstMarketPhase::Active => PickStatus::Active,
            KstMarketPhase::Locked => PickStatus::Locked,
            KstMarketPhase::EodFlat => PickStatus::Expired,
            KstMarketPhase::Scored => PickStatus::Scored,
        }
    }
}

/// Lightweight ticker metadata passed in lieu of `영인`'s `catalog.rs`
/// (not yet on `main`); mirrors `config/ticker_cell_map.json` entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickerMapEntry {
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// `EQUITY` or `ETF`.
    pub kind: String,
    /// Representative sector window (`C01`..`C10`).
    pub sector_window: String,
    /// Bullish catalyst cells.
    pub bullish_cells: Vec<String>,
    /// Risk cells watched for this ticker.
    pub risk_cells: Vec<String>,
}

/// One recommended pick draft (pre-DB, display-only contract §5.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecommendedPickDraft {
    /// Deterministic pick id `pick_<date>_<rank>`.
    pub id: String,
    /// Pick date `YYYYMMDD`.
    pub pick_date: String,
    /// Rank, 1-based.
    pub rank_no: u8,
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// Jev action (BUY/ROTATE only for entry picks).
    pub jev_action: JevAction,
    /// Evidence cells (cause chain).
    pub trace_cells: Vec<String>,
    /// Korean catalyst summary for the central window.
    pub catalyst_summary_ko: String,
    /// Reference entry guide (display-only).
    pub entry_price_guide: f64,
    /// Reference take-profit guide, +3.5%~+6% over entry.
    pub take_profit_guide: f64,
    /// Reference stop-loss guide, −2.5%~−3% under entry.
    pub stop_loss_guide: f64,
    /// Confidence in `[0, 1]`.
    pub confidence: f64,
    /// DART freshness at generation time.
    pub dart_fresh: bool,
    /// Convergence gate passed.
    pub gate_ok: bool,
    /// Mine cells clear.
    pub mine_cells_clear: bool,
    /// Evidence quality score `0..=100` from heatmap `U`/`K` strength and
    /// official-source backing (0 before Wave 4 payloads).
    #[serde(default)]
    pub quality_score: u8,
    /// Quality grade (`GOLD`/`SILVER`/`BRONZE`/`UNRATED`).
    #[serde(default)]
    pub quality_grade: String,
    /// Independent sources (`U`) aggregated over the pick's trace cells.
    #[serde(default)]
    pub independent_sources_u: u32,
    /// Max distinct categories (`K`) over the pick's trace cells.
    #[serde(default)]
    pub cross_window_k: u32,
    /// True when an official DART disclosure (C09 cell) backs the signal.
    #[serde(default)]
    pub official_source_backed: bool,
    /// Lifecycle status.
    pub status: PickStatus,
}

/// Internal candidate scoring input.
struct ScoredCandidate {
    entry: TickerMapEntry,
    score: f64,
    trace_cells: Vec<String>,
    thesis: String,
    briefing_confidence: Option<f64>,
}

/// Aggregated gate inputs for a ticker over its bullish cells.
struct CellAggregate {
    u_total: u32,
    k_max: u32,
}

/// Returns the cell id and live state only when the cell is bullish
/// (`polarity >= 0.25`), has positive attention (`attention_score > 0.0`), and
/// is not muted (`w_pin > 0.0`).
fn active_bullish_cell<'a>(heatmap: &'a Heatmap, cell: &str) -> Option<(CellId, &'a CellState)> {
    let id: CellId = cell.parse().ok()?;
    if heatmap.pin_weight(id).0 <= 0.0 {
        return None;
    }
    let state = heatmap.cell(id)?;
    if state.polarity >= BULLISH_POLARITY_MIN && state.attention_score > 0.0 {
        Some((id, state))
    } else {
        None
    }
}

fn aggregate_cells(heatmap: &Heatmap, cells: &[String]) -> CellAggregate {
    let mut u_total = 0u32;
    let mut k_max = 0u32;
    for cell in cells {
        if let Some((_, state)) = active_bullish_cell(heatmap, cell) {
            u_total += state.independent_sources;
            k_max = k_max.max(state.categories);
        }
    }
    CellAggregate { u_total, k_max }
}

/// True when a mine cell (`C09-06`/`C09-07`) carries bearish polarity (`<= -0.25`).
pub(crate) fn mine_cells_lit(heatmap: &Heatmap, cells: &[String]) -> bool {
    cells.iter().any(|cell| {
        MINE_CELLS.contains(&cell.as_str())
            && cell
                .parse::<CellId>()
                .ok()
                .and_then(|id| heatmap.cell(id))
                .map(|s| s.polarity <= -0.25)
                .unwrap_or(false)
    })
}

/// True when the given risk cell is "alerting" on the heatmap
/// (`polarity <= -0.25 && attention_score >= 0.30`).
pub(crate) fn risk_cell_alerting(heatmap: &Heatmap, cell: &str) -> bool {
    cell.parse::<CellId>()
        .ok()
        .and_then(|id| heatmap.cell(id))
        .map(|s| s.polarity <= -0.25 && s.attention_score >= 0.30)
        .unwrap_or(false)
}

/// Live heatmap signal strength for a ticker's unmuted bullish cells
/// (`polarity >= 0.25 && w_pin > 0.0`, max attention score, 0.0 when none).
fn heat_score(heatmap: &Heatmap, cells: &[String]) -> f64 {
    cells
        .iter()
        .filter_map(|c| active_bullish_cell(heatmap, c))
        .map(|(_, s)| s.attention_score)
        .fold(0.0_f64, f64::max)
}

/// Risk multiplier applied to a candidate's score from `entry.risk_cells`:
/// - `C09-08` overhang/block-deal alerting (`polarity <= -0.25 && attention >= 0.30`): `0.5x`
/// - Each other unique alerting risk cell in `entry.risk_cells`: `0.85x`
fn risk_penalty_multiplier(heatmap: &Heatmap, risk_cells: &[String]) -> f64 {
    let mut seen = HashSet::new();
    let mut mult = 1.0_f64;
    for cell in risk_cells {
        if !seen.insert(cell.as_str()) {
            continue;
        }
        if MINE_CELLS.contains(&cell.as_str()) {
            continue;
        }
        if !risk_cell_alerting(heatmap, cell) {
            continue;
        }
        if cell == OVERHANG_CELL {
            mult *= 0.5;
        } else {
            mult *= 0.85;
        }
    }
    mult
}

/// Builds candidates from briefing + heatmap and returns them sorted desc by score.
fn cell_is_live(verified: Option<&HashSet<String>>, cell: &str) -> bool {
    verified.map(|set| set.contains(cell)).unwrap_or(true)
}

fn eligible_equity(entry: &TickerMapEntry) -> bool {
    let security = if entry.kind.eq_ignore_ascii_case("ETF") {
        "ETF"
    } else {
        "STOCK"
    };
    is_kospi_blue_chip_eligible(&StockEligibilityInput {
        ticker: &entry.ticker,
        name_ko: &entry.name_ko,
        market: "KOSPI",
        security_type: security,
        leverage_factor: None,
        is_common_share: Some(true),
        is_spac: false,
        is_suspended: false,
        mine_blocked: false,
    })
    .is_ok()
}

fn build_candidates(
    heatmap: &Heatmap,
    tickers: &[TickerMapEntry],
    pricing: &HashMap<String, PickPricingMeta>,
    briefing: Option<&OpenBotBriefing>,
    mode: GateMode,
    verified: Option<&HashSet<String>>,
    mine_state: Option<&crate::sector_desk::TickerMineState>,
) -> Vec<ScoredCandidate> {
    let mut candidates: Vec<ScoredCandidate> = Vec::new();

    for entry in tickers {
        if !eligible_equity(entry) {
            continue;
        }
        let bullish: Vec<String> = entry
            .bullish_cells
            .iter()
            .filter(|cell| cell_is_live(verified, cell))
            .cloned()
            .collect();
        let risk: Vec<String> = entry
            .risk_cells
            .iter()
            .filter(|cell| cell_is_live(verified, cell))
            .cloned()
            .collect();
        if bullish.is_empty() {
            continue;
        }
        // Mine-cell blocking (§1): isolate C09-06/C09-07 per ticker when signals exist.
        let mine_blocked = match mine_state {
            Some(state) => {
                let mut scoped = entry.clone();
                scoped.risk_cells = risk.clone();
                state.evaluate_entry(&scoped, heatmap).blocked
            }
            None => mine_cells_lit(heatmap, &risk),
        };
        if mine_blocked {
            continue;
        }

        let heat = heat_score(heatmap, &bullish);
        if heat <= 0.0 {
            continue; // no unmuted bullish live signal at all
        }

        let briefing_candidate =
            briefing.and_then(|b| b.candidates.iter().find(|c| c.ticker == entry.ticker));

        // Weighted merge: 0.55 * briefing + 0.45 * heat (+ optional 0.20 * quality_score/100).
        let base_score = match briefing_candidate {
            Some(c) => 0.55 * c.confidence + 0.45 * heat,
            None => 0.45 * heat,
        };
        let quality_bonus = pricing
            .get(&entry.ticker)
            .and_then(|m| m.quality_score)
            .filter(|q| q.is_finite())
            .map(|q| 0.20 * (q.clamp(0.0, 100.0) / 100.0))
            .unwrap_or(0.0);
        let score = (base_score + quality_bonus) * risk_penalty_multiplier(heatmap, &risk);

        let agg = aggregate_cells(heatmap, &bullish);

        // Gate inputs must clear the *mode* thresholds to produce an entry
        // recommendation; otherwise the ticker stays out of the ranked list.
        let gate_ok = agg.u_total >= mode.min_u() && agg.k_max >= mode.min_k();
        if !gate_ok {
            continue;
        }

        // Trace cells: unmuted bullish cells sorted by attention score (desc).
        let mut trace: Vec<(f64, String)> = bullish
            .iter()
            .filter_map(|c| {
                active_bullish_cell(heatmap, c).map(|(_, s)| (s.attention_score, c.clone()))
            })
            .collect();
        trace.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let trace_cells: Vec<String> = trace.into_iter().map(|(_, c)| c).take(5).collect();

        let thesis = match briefing_candidate {
            Some(c) => c.thesis_ko.clone(),
            None => format!(
                "실시간 히트맵 신호: {} 셀 점등 (attention {:.2})",
                trace_cells.first().map(String::as_str).unwrap_or("-"),
                heat
            ),
        };

        candidates.push(ScoredCandidate {
            entry: entry.clone(),
            score,
            trace_cells,
            thesis,
            briefing_confidence: briefing_candidate.map(|c| c.confidence),
        });
    }

    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.entry.ticker.cmp(&b.entry.ticker))
    });
    candidates
}

/// True when the cell is an official-disclosure window cell (`C09-xx`).
fn is_official_disclosure_cell(cell: &str) -> bool {
    cell.starts_with("C09")
}

/// Aggregated heatmap inputs for one candidate's trace cells.
struct QualityInputs {
    u_total: u32,
    k_max: u32,
    official_backed: bool,
    max_attention: f64,
}

/// Aggregates `U`, `K`, official-disclosure backing and peak attention over
/// the candidate's trace cells.
fn quality_inputs(heatmap: &Heatmap, trace_cells: &[String]) -> QualityInputs {
    let mut u_total = 0u32;
    let mut k_max = 0u32;
    let mut official_backed = false;
    let mut max_attention = 0.0_f64;
    for cell in trace_cells {
        let Ok(id) = cell.parse::<CellId>() else {
            continue;
        };
        if let Some(state) = heatmap.cell(id) {
            u_total += state.independent_sources;
            k_max = k_max.max(state.categories);
            max_attention = max_attention.max(state.attention_score);
            if is_official_disclosure_cell(cell) && state.polarity > 0.0 {
                official_backed = true;
            }
        }
    }
    QualityInputs {
        u_total,
        k_max,
        official_backed,
        max_attention,
    }
}

/// Evidence quality score `0..=100`.
///
/// Weights: independent sources `U` (up to 40), cross-window `K` (up to 25),
/// official DART backing (+20), and signal strength (up to 15). `U`/`K`
/// saturate at the gate levels `U >= 5`, `K >= 3` (the raw-score formula's
/// saturation points in `cockpit-core`).
fn compute_quality_score(q: &QualityInputs) -> u8 {
    let u_part = (q.u_total.min(5) as f64 / 5.0) * 40.0;
    let k_part = (q.k_max.min(3) as f64 / 3.0) * 25.0;
    let official_part = if q.official_backed { 20.0 } else { 0.0 };
    let strength_part = q.max_attention.clamp(0.0, 1.0) * 15.0;
    (u_part + k_part + official_part + strength_part)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// Quality grade bands: `GOLD >= 80`, `SILVER >= 60`, `BRONZE >= 40`.
fn quality_grade(score: u8) -> &'static str {
    if score >= 80 {
        "GOLD"
    } else if score >= 60 {
        "SILVER"
    } else if score >= 40 {
        "BRONZE"
    } else {
        "UNRATED"
    }
}

/// Live pricing and ATR metadata for one ticker (`generate_recommended_picks_v2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PickPricingMeta {
    /// Latest traded reference price.
    pub last_price: f64,
    /// 14-day ATR ratio (e.g. `0.025` for 2.5%).
    pub atr_pct: f64,
    /// Optional pre-computed evidence quality score (`0..=100`).
    #[serde(default)]
    pub quality_score: Option<f64>,
}

/// Generates today's recommended picks (#1~#3) with ATR-adjusted guides and
/// optional evidence quality weighting.
///
/// Guards applied before ranking (contracts §9 검증 게이트):
/// ① mine cells clear ② DART fresh ③ gate (`U`,`K`) passed ④ time lock ok.
#[allow(clippy::too_many_arguments)]
pub fn generate_recommended_picks_v2(
    heatmap: &Heatmap,
    tickers: &[TickerMapEntry],
    pricing: &HashMap<String, PickPricingMeta>,
    briefing: Option<&OpenBotBriefing>,
    dart_check: &FreshnessCheck,
    phase: KstMarketPhase,
    mode: GateMode,
    pick_date: &str,
    verified_cells: Option<&HashSet<String>>,
) -> Vec<RecommendedPickDraft> {
    generate_recommended_picks_with_mine_state(
        heatmap,
        tickers,
        pricing,
        briefing,
        dart_check,
        phase,
        mode,
        pick_date,
        verified_cells,
        None,
    )
}

/// Same as [`generate_recommended_picks_v2`], with optional per-ticker mine state
/// so untagged or unrelated `C09-06`/`C09-07` signals isolate strictly to named tickers.
#[allow(clippy::too_many_arguments)]
pub fn generate_recommended_picks_with_mine_state(
    heatmap: &Heatmap,
    tickers: &[TickerMapEntry],
    pricing: &HashMap<String, PickPricingMeta>,
    briefing: Option<&OpenBotBriefing>,
    dart_check: &FreshnessCheck,
    phase: KstMarketPhase,
    mode: GateMode,
    pick_date: &str,
    verified_cells: Option<&HashSet<String>>,
    mine_state: Option<&crate::sector_desk::TickerMineState>,
) -> Vec<RecommendedPickDraft> {
    // ④ Time lock + ② DART fail-closed: hard stop for entry picks.
    if !phase.allows_pick_generation() || !dart_check.allowed {
        return Vec::new();
    }

    let candidates = build_candidates(
        heatmap,
        tickers,
        pricing,
        briefing,
        mode,
        verified_cells,
        mine_state,
    );
    let status = PickStatus::initial_for_phase(phase);

    let mut picks = Vec::new();
    for c in &candidates {
        if picks.len() >= MAX_RECOMMENDATIONS {
            break;
        }
        let meta = match pricing.get(&c.entry.ticker) {
            Some(m) if m.last_price.is_finite() && m.last_price > 0.0 => m,
            _ => continue, // no price ⇒ no price guide ⇒ skip before consuming pick slots
        };
        let rank_no = (picks.len() + 1) as u8;
        let confidence = c.briefing_confidence.unwrap_or_else(|| {
            // Heat-only confidence: scale score (≤ 0.45 domain) to [0,1].
            (c.score / 0.45).clamp(0.0, 1.0)
        });
        let atr_pct = if meta.atr_pct.is_finite() && meta.atr_pct > 0.0 {
            meta.atr_pct
        } else {
            DEFAULT_ATR_PCT
        };
        let entry_price_guide = round_price(meta.last_price);
        let tp_ratio = (1.5 * atr_pct).max(0.035);
        let sl_ratio = (1.0 * atr_pct).clamp(0.02, 0.035);
        let qi = quality_inputs(heatmap, &c.trace_cells);
        let quality = compute_quality_score(&qi);
        picks.push(RecommendedPickDraft {
            id: format!("pick_{pick_date}_{rank_no:02}"),
            pick_date: pick_date.to_string(),
            rank_no,
            ticker: c.entry.ticker.clone(),
            name_ko: c.entry.name_ko.clone(),
            jev_action: JevAction::Buy,
            trace_cells: c.trace_cells.clone(),
            catalyst_summary_ko: c.thesis.clone(),
            entry_price_guide,
            take_profit_guide: round_price(entry_price_guide * (1.0 + tp_ratio)),
            stop_loss_guide: round_price(entry_price_guide * (1.0 - sl_ratio)),
            confidence,
            dart_fresh: dart_check.allowed,
            gate_ok: true,
            mine_cells_clear: true,
            quality_score: quality,
            quality_grade: quality_grade(quality).to_string(),
            independent_sources_u: qi.u_total,
            cross_window_k: qi.k_max,
            official_source_backed: qi.official_backed,
            status,
        });
    }
    picks
}

/// Generates today's recommended picks (#1~#3).
///
/// Guards applied before ranking (contracts §9 검증 게이트):
/// ① mine cells clear ② DART fresh ③ gate (`U`,`K`) passed ④ time lock ok.
///
/// When `dart_check.allowed == false` (60 s fail-closed) or the phase is
/// past `Active`, no entry picks are produced and the returned vector is
/// empty (fail-closed, never degrade into weaker entry picks here — the
/// downgrade to HOLD/NEUTRAL lives in [`crate::jev::judge`]).
#[allow(clippy::too_many_arguments)]
pub fn generate_recommended_picks(
    heatmap: &Heatmap,
    tickers: &[TickerMapEntry],
    prices: &HashMap<String, f64>,
    briefing: Option<&OpenBotBriefing>,
    dart_check: &FreshnessCheck,
    phase: KstMarketPhase,
    mode: GateMode,
    pick_date: &str,
) -> Vec<RecommendedPickDraft> {
    let pricing: HashMap<String, PickPricingMeta> = prices
        .iter()
        .map(|(k, &last_price)| {
            (
                k.clone(),
                PickPricingMeta {
                    last_price,
                    atr_pct: DEFAULT_ATR_PCT,
                    quality_score: None,
                },
            )
        })
        .collect();
    generate_recommended_picks_v2(
        heatmap, tickers, &pricing, briefing, dart_check, phase, mode, pick_date, None,
    )
}

/// Rounds a reference price to the 5-won grid typical for KRX quotes.
pub(crate) fn round_price(p: f64) -> f64 {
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

/// Result of tracing one ticker's cause cells (§6.2 `trace_ticker`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickerTraceResult {
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name (map entry name or fallback).
    pub name_ko: String,
    /// Cause cells pushing this ticker (attention desc).
    pub cause_cells: Vec<String>,
    /// Alerting risk cells.
    pub risk_cells: Vec<String>,
    /// Flow arcs for the overlay.
    pub flows: Vec<TraceFlowArc>,
}

/// One TRACE FLOW arc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceFlowArc {
    /// Source cell id.
    pub from_cell: String,
    /// Arc weight = cell attention score.
    pub weight: f64,
    /// Animation speed hint `max(250, 1600 - v5m*250)` ms.
    pub speed_ms: u32,
    /// Polarity of the source cell in `[-1.0, 1.0]`.
    #[serde(default)]
    pub polarity: f64,
}

/// Traces the cause cells and flow arcs for one ticker (§4 ②).
pub fn trace_ticker(
    code: &str,
    ticker_entry: Option<&TickerMapEntry>,
    heatmap: &Heatmap,
) -> TickerTraceResult {
    let (name_ko, bullish, risk) = match ticker_entry {
        Some(e) => (
            e.name_ko.clone(),
            e.bullish_cells.clone(),
            e.risk_cells.clone(),
        ),
        None => (String::new(), Vec::new(), Vec::new()),
    };

    let mut cause: Vec<(f64, u32, f64, String)> = bullish
        .iter()
        .filter_map(|c| {
            active_bullish_cell(heatmap, c)
                .map(|(_, s)| (s.attention_score, s.velocity_5m, s.polarity, c.clone()))
        })
        .collect();
    cause.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
    });

    let mut flows = Vec::new();
    let mut cause_cells = Vec::new();
    for (weight, v5m, polarity, cell) in cause {
        let speed_ms = 1600u32.saturating_sub(v5m * 250).max(250);
        flows.push(TraceFlowArc {
            from_cell: cell.clone(),
            weight,
            speed_ms,
            polarity,
        });
        cause_cells.push(cell);
    }

    let risk_cells: Vec<String> = risk
        .into_iter()
        .filter(|c| risk_cell_alerting(heatmap, c))
        .collect();

    TickerTraceResult {
        ticker: code.to_string(),
        name_ko,
        cause_cells,
        risk_cells,
        flows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cockpit_core::gate::{FreshnessCheck, GateDecision};
    use cockpit_core::AttentionInputs;
    use std::collections::HashMap;

    fn hm() -> Heatmap {
        Heatmap::new()
    }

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

    fn entry(ticker: &str, name: &str, bullish: &[&str], risk: &[&str]) -> TickerMapEntry {
        TickerMapEntry {
            ticker: ticker.into(),
            name_ko: name.into(),
            kind: "EQUITY".into(),
            sector_window: "C03".into(),
            bullish_cells: bullish.iter().map(|s| s.to_string()).collect(),
            risk_cells: risk.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn dart_ok() -> FreshnessCheck {
        FreshnessCheck {
            allowed: true,
            decision: GateDecision::Allow,
            age_sec: Some(10),
        }
    }

    fn dart_stale() -> FreshnessCheck {
        FreshnessCheck {
            allowed: false,
            decision: GateDecision::BlockedStaleDart,
            age_sec: Some(120),
        }
    }

    fn prices(list: &[&str]) -> HashMap<String, f64> {
        list.iter()
            .enumerate()
            .map(|(i, t)| (t.to_string(), 10_000.0 + (i as f64) * 1_000.0))
            .collect()
    }

    #[test]
    fn generates_top3_with_price_guides() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.6);
        upd(&mut heatmap, "C03-01", 4, 3, 2, 0.5);
        upd(&mut heatmap, "C10-06", 3, 2, 1, 0.4);

        let tickers = vec![
            entry("042700", "한미반도체", &["C03-02", "C10-06"], &["C01-03"]),
            entry("005930", "삼성전자", &["C03-01"], &["C01-03"]),
        ];
        let px = prices(&["042700", "005930"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks.len(), 2, "{picks:?}");
        assert_eq!(picks[0].rank_no, 1);
        assert_eq!(picks[0].ticker, "042700"); // two lit cells outrank one
        assert_eq!(picks[0].jev_action, JevAction::Buy);
        // Entry 10000 + 3.5~6% → TP > entry; SL < entry.
        assert!(picks[0].take_profit_guide > picks[0].entry_price_guide);
        assert!(picks[0].stop_loss_guide < picks[0].entry_price_guide);
        let tp_pct = (picks[0].take_profit_guide / picks[0].entry_price_guide - 1.0) * 100.0;
        assert!((3.0..=6.5).contains(&tp_pct), "tp_pct {tp_pct}");
        let sl_pct = (picks[0].stop_loss_guide / picks[0].entry_price_guide - 1.0) * 100.0;
        assert!((-3.5..=-2.0).contains(&sl_pct), "sl_pct {sl_pct}");
        // Gate inputs aggregated from the heatmap cells.
        assert!(picks[0].gate_ok && picks[0].dart_fresh && picks[0].mine_cells_clear);
        assert_eq!(picks[0].status, PickStatus::Active);
    }

    #[test]
    fn mine_cell_lit_blocks_ticker() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.6);
        // C09-06 lit as a mine: polarity -0.6, attention 0.9.
        upd(&mut heatmap, "C09-06", 5, 3, 3, -0.6);

        let blocked = vec![entry("035720", "카카오", &["C03-02"], &["C09-06"])];
        let px = prices(&["035720"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &blocked,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert!(picks.is_empty(), "mine-lit ticker must be blocked");

        // Same ticker with the mine cell dark proceeds.
        let mut heatmap2 = hm();
        upd(&mut heatmap2, "C03-02", 5, 3, 3, 0.6);
        upd(&mut heatmap2, "C09-06", 5, 3, 3, 0.0); // polarity positive: not a mine
        let picks2 = generate_recommended_picks(
            &heatmap2,
            &blocked,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks2.len(), 1);
    }

    #[test]
    fn dart_stale_blocks_all_picks() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.6);
        let tickers = vec![entry("005930", "삼성전자", &["C03-02"], &["C01-03"])];
        let px = prices(&["005930"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_stale(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert!(picks.is_empty(), "fail-closed: no picks on stale DART");
    }

    #[test]
    fn time_lock_blocks_picks_after_15_10() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.6);
        let tickers = vec![entry("005930", "삼성전자", &["C03-02"], &["C01-03"])];
        let px = prices(&["005930"]);
        for phase in [
            KstMarketPhase::Locked,
            KstMarketPhase::EodFlat,
            KstMarketPhase::Scored,
            KstMarketPhase::PreOpen,
        ] {
            let picks = generate_recommended_picks(
                &heatmap,
                &tickers,
                &px,
                None,
                &dart_ok(),
                phase,
                GateMode::Shadow,
                "20261127",
            );
            assert!(picks.is_empty(), "{phase:?} must block new picks");
        }
    }

    #[test]
    fn briefing_confidence_blends_with_heat() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.7);
        let tickers = vec![entry("042700", "한미반도체", &["C03-02"], &["C01-03"])];
        let px = prices(&["042700"]);

        let mut b = crate::openbot::synthesize_fallback_briefing("20261127", "x", vec![], vec![]);
        b.candidates.push(crate::openbot::BriefingCandidate {
            ticker: "042700".into(),
            name_ko: "한미반도체".into(),
            thesis_ko: "HBM 테스터 수주 증가".into(),
            catalyst_cells: vec!["C03-02".into()],
            entry_price_guide: 10_000.0,
            take_profit_guide: 10_600.0,
            stop_loss_guide: 9_700.0,
            confidence: 0.72,
            source_refs: vec![],
        });

        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            Some(&b),
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks.len(), 1);
        // Blended confidence equals briefing confidence (0.72).
        assert!((picks[0].confidence - 0.72).abs() < 1e-9);
        assert!(picks[0].catalyst_summary_ko.contains("HBM"));
    }

    #[test]
    fn weak_gate_signals_do_not_rank() {
        let mut heatmap = hm();
        // U=1, K=1: below even Shadow thresholds.
        upd(&mut heatmap, "C03-02", 1, 1, 1, 0.9);
        let tickers = vec![entry("005930", "삼성전자", &["C03-02"], &["C01-03"])];
        let px = prices(&["005930"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert!(picks.is_empty());
    }

    #[test]
    fn trace_ticker_returns_flows_and_risk_cells() {
        let mut heatmap = hm();
        // High velocity → fast arcs; zero velocity → 1600ms.
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.9);
        upd(&mut heatmap, "C10-06", 3, 2, 0, 0.5);
        upd(&mut heatmap, "C01-03", 4, 2, 2, -0.8); // risk cell alerting

        let e = entry(
            "005930",
            "삼성전자",
            &["C03-02", "C10-06"],
            &["C01-03", "C09-08"],
        );
        let r = trace_ticker("005930", Some(&e), &heatmap);
        assert_eq!(r.ticker, "005930");
        assert_eq!(r.name_ko, "삼성전자");
        assert_eq!(r.cause_cells, vec!["C03-02", "C10-06"]);
        assert_eq!(r.risk_cells, vec!["C01-03"]);
        assert_eq!(r.flows.len(), 2);
        assert!(
            (r.flows[0].weight
                - heatmap
                    .cell("C03-02".parse().unwrap())
                    .unwrap()
                    .attention_score)
                .abs()
                < 1e-9
        );
        // v5m=3 → 1600-750=850ms; v5m=0 → 1600ms.
        assert_eq!(r.flows[0].speed_ms, 850);
        assert_eq!(r.flows[1].speed_ms, 1600);
        // Unmapped ticker: empty trace, no panic.
        let none = trace_ticker("999999", None, &heatmap);
        assert!(none.cause_cells.is_empty() && none.flows.is_empty());
    }

    #[test]
    fn trace_speed_never_below_250ms() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.9); // v5m=3 saturates clamp at 1.0
        let e = entry("005930", "삼성전자", &["C03-02"], &[]);
        let r = trace_ticker("005930", Some(&e), &heatmap);
        assert!(r.flows[0].speed_ms >= 250);
    }

    #[test]
    fn status_initial_for_phase() {
        assert_eq!(
            PickStatus::initial_for_phase(KstMarketPhase::Active),
            PickStatus::Active
        );
        assert_eq!(
            PickStatus::initial_for_phase(KstMarketPhase::Locked),
            PickStatus::Locked
        );
        assert_eq!(
            PickStatus::initial_for_phase(KstMarketPhase::EodFlat),
            PickStatus::Expired
        );
        assert_eq!(
            PickStatus::initial_for_phase(KstMarketPhase::Scored),
            PickStatus::Scored
        );
    }

    #[test]
    fn round_price_uses_krx_grid() {
        // 10,000~50,000원 구간은 50원 틱: 10,004 → 10,000.
        assert!((round_price(10_004.0) - 10_000.0).abs() < 1e-9);
        assert!((round_price(10_030.0) - 10_050.0).abs() < 1e-9);
        // 50,000~100,000원 구간은 100원 틱.
        assert!((round_price(72_350.0) - 72_400.0).abs() < 1e-9);
        // 100,000~500,000원 구간은 500원 틱.
        assert!((round_price(150_123.0) - 150_000.0).abs() < 1e-9);
        // 500,000원 이상은 1,000원 틱.
        assert!((round_price(612_345.0) - 612_000.0).abs() < 1e-9);
        // 5,000~10,000원 구간은 10원 틱.
        assert!((round_price(5_555.0) - 5_560.0).abs() < 1e-9);
    }

    #[test]
    fn quality_meta_reflects_heatmap_strength() {
        let mut heatmap = hm();
        // Strong signal: U=5, K=3 saturated on a C09 official cell.
        upd(&mut heatmap, "C09-02", 5, 3, 3, 0.7);
        let tickers = vec![entry("042700", "한미반도체", &["C09-02"], &["C01-03"])];
        let px = prices(&["042700"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks.len(), 1);
        let p = &picks[0];
        assert_eq!(p.independent_sources_u, 5);
        assert_eq!(p.cross_window_k, 3);
        assert!(p.official_source_backed, "C09 positive polarity backs it");
        assert!(p.quality_score >= 80, "score {}", p.quality_score);
        assert_eq!(p.quality_grade, "GOLD");
    }

    #[test]
    fn quality_meta_weaker_signal_scores_lower_and_defaults_serialize() {
        let mut heatmap = hm();
        // Weak signal: U=2, K=2, no official cell.
        upd(&mut heatmap, "C03-02", 2, 2, 1, 0.5);
        let tickers = vec![entry("005930", "삼성전자", &["C03-02"], &["C01-03"])];
        let px = prices(&["005930"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks.len(), 1);
        let p = &picks[0];
        assert_eq!(p.independent_sources_u, 2);
        assert_eq!(p.cross_window_k, 2);
        assert!(!p.official_source_backed);
        assert!(p.quality_score < 80, "score {}", p.quality_score);
        assert_ne!(p.quality_grade, "GOLD");

        // #[serde(default)]: an old Wave-3 payload without the 5 fields
        // deserializes with zero-value defaults (compat guarantee).
        let legacy = r#"{
            "id": "pick_20261127_01",
            "pick_date": "20261127",
            "rank_no": 1,
            "ticker": "005930",
            "name_ko": "삼성전자",
            "jev_action": "BUY",
            "trace_cells": ["C03-02"],
            "catalyst_summary_ko": "테스트",
            "entry_price_guide": 10000.0,
            "take_profit_guide": 10400.0,
            "stop_loss_guide": 9700.0,
            "confidence": 0.5,
            "dart_fresh": true,
            "gate_ok": true,
            "mine_cells_clear": true,
            "status": "ACTIVE"
        }"#;
        let draft: RecommendedPickDraft = serde_json::from_str(legacy).unwrap();
        assert_eq!(draft.quality_score, 0);
        assert_eq!(draft.quality_grade, "");
        assert_eq!(draft.independent_sources_u, 0);
        assert_eq!(draft.cross_window_k, 0);
        assert!(!draft.official_source_backed);
    }

    #[test]
    fn quality_grade_bands() {
        assert_eq!(quality_grade(100), "GOLD");
        assert_eq!(quality_grade(80), "GOLD");
        assert_eq!(quality_grade(79), "SILVER");
        assert_eq!(quality_grade(60), "SILVER");
        assert_eq!(quality_grade(59), "BRONZE");
        assert_eq!(quality_grade(40), "BRONZE");
        assert_eq!(quality_grade(39), "UNRATED");
        assert_eq!(quality_grade(0), "UNRATED");
    }

    #[test]
    fn crimson_and_muted_cells_excluded_from_buy_and_trace() {
        let mut heatmap = hm();
        // Bearish crimson cell inside bullish_cells (polarity = -0.7).
        upd(&mut heatmap, "C03-01", 5, 3, 3, -0.7);
        // Weak neutral cell below +0.25 emerald threshold (polarity = 0.1).
        upd(&mut heatmap, "C03-03", 5, 3, 3, 0.1);
        // Muted cell (w_pin = 0.0) even with bullish polarity.
        let muted_id = "C03-02".parse::<CellId>().unwrap();
        heatmap.set_pin(muted_id, cockpit_core::PinWeight::MUTE);
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.8);

        let tickers = vec![entry(
            "005930",
            "삼성전자",
            &["C03-01", "C03-02", "C03-03"],
            &["C01-03"],
        )];
        let px = prices(&["005930"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert!(
            picks.is_empty(),
            "bearish/neutral/muted cells must never generate BUY picks: {picks:?}"
        );

        let tr_none = trace_ticker("005930", Some(&tickers[0]), &heatmap);
        assert!(tr_none.cause_cells.is_empty(), "{tr_none:?}");
        assert!(tr_none.flows.is_empty(), "{tr_none:?}");

        // Now add a valid emerald cell and verify only that cell appears with real polarity.
        upd(&mut heatmap, "C10-06", 5, 3, 2, 0.72);
        let tickers2 = vec![entry(
            "005930",
            "삼성전자",
            &["C03-01", "C03-02", "C10-06"],
            &["C01-03"],
        )];
        let picks2 = generate_recommended_picks(
            &heatmap,
            &tickers2,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks2.len(), 1);
        assert_eq!(picks2[0].trace_cells, vec!["C10-06"]);

        let tr = trace_ticker("005930", Some(&tickers2[0]), &heatmap);
        assert_eq!(tr.cause_cells, vec!["C10-06"]);
        assert_eq!(tr.flows.len(), 1);
        assert!((tr.flows[0].polarity - 0.72).abs() < 1e-9);
    }

    #[test]
    fn mine_polarity_blocks_c09_08_halves_and_risk_cells_penalize() {
        // 1) Mine cell with polarity <= -0.25 blocks even if attention < 0.30.
        let mut hm_mine = hm();
        upd(&mut hm_mine, "C03-02", 5, 3, 3, 0.8);
        upd(&mut hm_mine, "C09-07", 1, 1, 0, -0.35); // raw score = 0.18 < 0.30
        let mine_tickers = vec![entry("035720", "카카오", &["C03-02"], &["C09-07"])];
        let px_mine = prices(&["035720"]);
        let blocked = generate_recommended_picks(
            &hm_mine,
            &mine_tickers,
            &px_mine,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert!(
            blocked.is_empty(),
            "C09-06/C09-07 polarity <= -0.25 must block regardless of attention score"
        );

        // 2) C09-08 overhang halves score (0.5x), general alerting risk cell applies 0.85x.
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 5, 3, 3, 0.8); // equal bullish signal for all 3
        upd(&mut heatmap, "C09-08", 4, 2, 2, -0.6); // overhang lit
        upd(&mut heatmap, "C01-03", 4, 2, 2, -0.5); // general risk lit

        let tickers = vec![
            entry("000660", "SK하이닉스", &["C03-02"], &["C09-08"]), // 0.5x penalty
            entry("005930", "삼성전자", &["C03-02"], &["C01-03"]),   // 0.85x penalty
            entry("042700", "한미반도체", &["C03-02"], &["C02-03"]), // clean (1.0x)
        ];
        let px = prices(&["000660", "005930", "042700"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
        );
        assert_eq!(picks.len(), 2);
        assert_eq!(picks[0].ticker, "042700");
        assert_eq!(picks[1].ticker, "005930");
    }

    #[test]
    fn v2_atr_price_guides_and_quality_score_ranking() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 4, 2, 2, 0.7);
        let tickers = vec![
            entry("005930", "삼성전자", &["C03-02"], &[]),
            entry("000660", "SK하이닉스", &["C03-02"], &[]),
            entry("042700", "한미반도체", &["C03-02"], &[]),
        ];
        let mut pricing = HashMap::new();
        pricing.insert(
            "005930".to_string(),
            PickPricingMeta {
                last_price: 100_000.0,
                atr_pct: 0.015, // TP max(0.0225, 0.035)=3.5%, SL clamp(0.015,0.02,0.035)=2.0%
                quality_score: Some(30.0),
            },
        );
        pricing.insert(
            "000660".to_string(),
            PickPricingMeta {
                last_price: 100_000.0,
                atr_pct: 0.06, // TP max(0.09, 0.035)=9.0%, SL clamp(0.06,0.02,0.035)=3.5%
                quality_score: Some(95.0),
            },
        );
        pricing.insert(
            "042700".to_string(),
            PickPricingMeta {
                last_price: 100_000.0,
                atr_pct: 0.025, // TP max(0.0375, 0.035)=3.75%, SL clamp(0.025,0.02,0.035)=2.5%
                quality_score: Some(65.0),
            },
        );

        let picks = generate_recommended_picks_v2(
            &heatmap,
            &tickers,
            &pricing,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261127",
            None,
        );
        assert_eq!(picks.len(), 2);
        // Quality score breaks equal-heat tie cleanly: 95 > 65 > 30.
        assert_eq!(picks[0].ticker, "000660");
        assert_eq!(picks[1].ticker, "042700");

        // 000660: entry=100,000 -> TP +9.0% = 109,000, SL -3.5% = 96,500.
        assert!((picks[0].take_profit_guide - 109_000.0).abs() < 1e-9);
        assert!((picks[0].stop_loss_guide - 96_500.0).abs() < 1e-9);
        // 042700: entry=100,000 -> TP +3.75% = 103,750 -> round_price(500) = 104,000; SL -2.5% = 97,500.
        assert!((picks[1].take_profit_guide - 104_000.0).abs() < 1e-9);
        assert!((picks[1].stop_loss_guide - 97_500.0).abs() < 1e-9);
    }

    #[test]
    fn skips_unpriced_candidates_before_enforcing_two_pick_cap() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 4, 2, 2, 0.7);
        let tickers = vec![
            entry("000990", "DB하이텍", &["C03-02"], &[]),
            entry("009150", "삼성전기", &["C03-02"], &[]),
            entry("005930", "삼성전자", &["C03-02"], &[]),
            entry("000660", "SK하이닉스", &["C03-02"], &[]),
        ];
        // Only 005930 and 000660 have valid prices; unpriced earlier-sorted tickers
        // must be skipped rather than consuming the MAX_RECOMMENDATIONS slots.
        let px = prices(&["005930", "000660"]);
        let picks = generate_recommended_picks(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261128",
        );
        assert_eq!(picks.len(), 2);
        assert_eq!(picks[0].rank_no, 1);
        assert_eq!(picks[0].ticker, "000660");
        assert_eq!(picks[1].rank_no, 2);
        assert_eq!(picks[1].ticker, "005930");
    }

    #[test]
    fn isolated_mine_state_blocks_only_named_ticker_not_unrelated_equities() {
        let mut heatmap = hm();
        upd(&mut heatmap, "C03-02", 4, 2, 2, 0.7);
        upd(&mut heatmap, "C06-01", 4, 2, 2, 0.7);
        upd(&mut heatmap, "C09-06", 3, 1, 1, -1.0);
        let tickers = vec![
            entry("005930", "삼성전자", &["C03-02"], &["C09-06", "C09-07"]),
            entry("003670", "포스코퓨처엠", &["C06-01"], &["C09-06", "C09-07"]),
        ];
        let mut px = HashMap::new();
        for ticker in ["005930", "003670"] {
            px.insert(
                ticker.to_string(),
                PickPricingMeta {
                    last_price: 70_000.0,
                    atr_pct: 0.025,
                    quality_score: None,
                },
            );
        }
        let mine_signals = vec![cockpit_core::RawItemSignalRow {
            item_hash: "mine-003670".to_string(),
            site_id: "c09_krx_kind_today".to_string(),
            category: "C09".to_string(),
            route_tier: "T2_REA_PUBLIC_XHR".to_string(),
            title: "[003670] 포스코퓨처엠 유증·CB 발행 공시".to_string(),
            url: "https://kind.krx.co.kr/item".to_string(),
            published_at: "2026-11-28T10:00:00Z".to_string(),
            cell_ids_json: r#"["C09-06"]"#.to_string(),
            ticker_hints_json: r#"["003670"]"#.to_string(),
            polarity: -0.9,
            trust_weight: 0.9,
            quality_score: 90,
            quality_grade: "A".to_string(),
            cluster_u: 1,
            ingested_at: "2026-11-28T10:01:00Z".to_string(),
        }];
        let mine_state = crate::sector_desk::TickerMineState::from_signals(&mine_signals, &tickers);
        let picks = generate_recommended_picks_with_mine_state(
            &heatmap,
            &tickers,
            &px,
            None,
            &dart_ok(),
            KstMarketPhase::Active,
            GateMode::Shadow,
            "20261128",
            None,
            Some(&mine_state),
        );
        assert_eq!(picks.len(), 1);
        assert_eq!(picks[0].ticker, "005930");
    }
}
