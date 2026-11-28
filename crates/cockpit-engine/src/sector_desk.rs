//! Promising Sector Brain (`오늘 전망 섹터`), Volume+Value Highlight (`PRIME_VALUE_VOLUME`),
//! per-ticker DART mine isolation, and KRX tick-aligned `DownsideShieldPlan`.
//!
//! **Zero order surface (100% read-only)**: every struct and function in this
//! module produces analytical scores, sector rankings, and risk-capped price
//! guides only. Actual trading decisions and manual execution stay strictly
//! outside this application in Toss / WTS.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use cockpit_core::catalog::normalize_ticker_code;
use cockpit_core::{
    is_kospi_blue_chip_eligible, Catalog, CellId, Heatmap, RawItemSignalRow, StockEligibilityInput,
    WatchlistHolding, MAX_RECOMMENDATIONS,
};
use serde::{Deserialize, Serialize};

use crate::flow::BlueChipPick;
use crate::jev::GateMode;
use crate::playbook::{HoldingPlaybook, PlaybookAction};
use crate::recommender::{
    mine_cells_lit, risk_cell_alerting, RecommendedPickDraft, TickerMapEntry, MINE_CELLS,
    OVERHANG_CELL,
};
use crate::situation::{HourlySituationReport, MarketRegime, LIT_THRESHOLD};
use crate::timeline::KstMarketPhase;

/// Fixed read-only advisory notice included in every sector desk report.
pub const SECTOR_DESK_READ_ONLY_NOTICE_KO: &str =
    "100% 읽기 전용 섹터 전략 데스크 — 손실 제한(-3% 이하) 참고 가이드만 제공하며 실제 매매는 토스증권 앱/WTS에서 직접 수행합니다.";

/// Hard maximum downside loss percentage cap per entry (`<= 3.0%`).
pub const DEFAULT_MAX_LOSS_CAP_PCT: f64 = 3.0;

/// Minimum required risk/reward ratio (`>= 1.80`).
pub const MIN_RISK_REWARD_RATIO: f64 = 1.80;

/// Fixed KRW risk budget used for read-only share sizing (`suggested_qty_for_100k_risk`).
pub const RISK_BUDGET_KRW: u64 = 100_000;

/// Overheat alert cell `C10-10`.
const OVERHEAT_CELL: &str = "C10-10";
/// Volume surge cell `C10-07`.
const VOLUME_SURGE_CELL: &str = "C10-07";
/// Default 14-day ATR ratio when quote metrics omit ATR.
const DEFAULT_ATR_PCT: f64 = 0.025;
/// Minimum clamped 14-day ATR ratio (`1.2%`).
const MIN_ATR_PCT: f64 = 0.012;
/// Maximum clamped 14-day ATR ratio (`12.0%`).
const MAX_ATR_PCT: f64 = 0.12;
/// Minimum viable KRX price for downside shield construction.
const MIN_SHIELD_PRICE_KRW: f64 = 34.0;

/// Canonical 9 fundamental sector windows (`C01..C09`) ordered by tie-break priority.
const SECTOR_METADATA: [(&str, &str, u8); 9] = [
    ("C03", "AI·반도체·클라우드", 0),
    ("C04", "전력망·원전·에너지·원자재", 1),
    ("C05", "조선·모빌리티·우주·로봇", 2),
    ("C02", "지정학·안보·K-방산", 3),
    ("C06", "2차전지·EV·첨단소재", 4),
    ("C07", "바이오·K-소비재·콘텐츠", 5),
    ("C08", "금융·밸류업·주주환원", 6),
    ("C09", "공시·어닝·수주 모멘텀", 7),
    ("C01", "글로벌 매크로·금리·환율", 8),
];

/// Returns the KRX minimum tick increment in KRW per OpenAPI v1.2.31 rules.
///
/// - ETFs (`is_etf == true`): `< 2,000 -> 1`, `>= 2,000 -> 5`
/// - Common equities (`is_etf == false`):
///   - `< 2,000 -> 1`
///   - `< 5,000 -> 5`
///   - `< 20,000 -> 10`
///   - `< 50,000 -> 50`
///   - `< 200,000 -> 100`
///   - `< 500,000 -> 500`
///   - `>= 500,000 -> 1,000`
pub fn krx_tick_krw(price: u64, is_etf: bool) -> u64 {
    if is_etf {
        if price < 2_000 {
            1
        } else {
            5
        }
    } else if price < 2_000 {
        1
    } else if price < 5_000 {
        5
    } else if price < 20_000 {
        10
    } else if price < 50_000 {
        50
    } else if price < 200_000 {
        100
    } else if price < 500_000 {
        500
    } else {
        1_000
    }
}

/// Returns `true` when `price > 0` lies cleanly on the KRX tick grid.
pub fn is_valid_krx_tick(price: u64, is_etf: bool) -> bool {
    if price == 0 {
        return false;
    }
    let step = krx_tick_krw(price, is_etf);
    price % step == 0
}

/// Rounds `price` **down** onto the KRX tick grid (used for support-seeking safe entry).
pub fn round_krx_tick_down(price: f64, is_etf: bool) -> u64 {
    if !price.is_finite() || price < 1.0 {
        return 0;
    }
    let floor_int = price.floor() as u64;
    let step = krx_tick_krw(floor_int, is_etf);
    (floor_int / step) * step
}

/// Rounds `price` **up** onto the KRX tick grid (used for hard-stop floor and R:R targets).
pub fn round_krx_tick_up(price: f64, is_etf: bool) -> u64 {
    if !price.is_finite() || price <= 0.0 {
        return 0;
    }
    let ceil_int = (price.ceil() as u64).max(1);
    let step = krx_tick_krw(ceil_int, is_etf);
    ceil_int.div_ceil(step) * step
}

fn prev_krx_tick(price: u64, is_etf: bool) -> u64 {
    if price <= 1 {
        return 0;
    }
    round_krx_tick_down((price - 1) as f64, is_etf)
}

fn next_krx_tick(price: u64, is_etf: bool) -> u64 {
    round_krx_tick_up((price.saturating_add(1)) as f64, is_etf)
}

/// How a ticker belongs to a sector window (`Primary` vs `CatalystLinked`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SectorMembership {
    /// Ticker's primary `sector_window` equals the evaluated sector window.
    Primary,
    /// Ticker has bullish catalyst cell links into this sector (fallback for `C09`/`C01`).
    CatalystLinked,
}

impl SectorMembership {
    /// Wire/API string form.
    pub fn as_str(self) -> &'static str {
        match self {
            SectorMembership::Primary => "PRIMARY",
            SectorMembership::CatalystLinked => "CATALYST_LINKED",
        }
    }
}

/// Highlight tier for sector constituent stocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HighlightTier {
    /// Active volume (`>= 1.2x`) + genuine undervaluation (`PRIME_VALUE_VOLUME`).
    PrimeValueVolume,
    /// Bullish sector leader without disqualifying risks (`SECTOR_LEADER`).
    SectorLeader,
    /// Overextended, overheated (`C10-10`), or quiet-volume name awaiting pullback (`WAIT_PULLBACK`).
    WaitPullback,
    /// Blocked by per-ticker DART mine (`C09-06`/`C09-07`) or severe overhang (`MINE_BLOCKED`).
    MineBlocked,
}

impl HighlightTier {
    /// Wire/DB string representation.
    pub fn as_str(self) -> &'static str {
        match self {
            HighlightTier::PrimeValueVolume => "PRIME_VALUE_VOLUME",
            HighlightTier::SectorLeader => "SECTOR_LEADER",
            HighlightTier::WaitPullback => "WAIT_PULLBACK",
            HighlightTier::MineBlocked => "MINE_BLOCKED",
        }
    }
}

/// Pure-Rust market quote and optional 3-month OHLCV enrichment snapshot per ticker.
///
/// Missing 3-month OHLCV fields gracefully degrade using `Option` fallbacks so
/// offline/shadow modes continue scoring cleanly without external API keys.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SectorQuoteSnapshot {
    /// Latest traded / regular market price (KRW).
    pub last_price: f64,
    /// Previous session close price (`Option` fallback when omitted).
    #[serde(default)]
    pub prev_close: Option<f64>,
    /// Daily percent change (`Option` fallback computed from `last_price` & `prev_close`).
    #[serde(default)]
    pub change_pct: Option<f64>,
    /// Current session cumulative volume.
    #[serde(default)]
    pub volume: u64,
    /// 20-day average volume baseline (excluding partial intraday bar).
    #[serde(default)]
    pub avg_volume_20d: Option<f64>,
    /// Precomputed relative volume ratio `volume / avg_volume_20d`.
    #[serde(default)]
    pub volume_ratio_20d: Option<f64>,
    /// 20-day simple moving average of daily closes.
    #[serde(default)]
    pub sma_20: Option<f64>,
    /// 20-day rolling highest high.
    #[serde(default)]
    pub high_20d: Option<f64>,
    /// 20-day rolling swing low (`low_20d`).
    #[serde(default)]
    pub swing_low_20d: Option<f64>,
    /// 60-day (~3-month) swing low.
    #[serde(default)]
    pub swing_low_60d: Option<f64>,
    /// 52-week high price.
    #[serde(default)]
    pub high_52w: Option<f64>,
    /// 52-week low price.
    #[serde(default)]
    pub low_52w: Option<f64>,
    /// 14-day Average True Range in KRW.
    #[serde(default)]
    pub atr_14: Option<f64>,
    /// 14-day ATR as a fraction of `last_price` (clamped to `[0.012, 0.12]`).
    #[serde(default)]
    pub atr_14_pct: Option<f64>,
}

/// Alias matching coordinator input terminology.
pub type QuoteMetricInput = SectorQuoteSnapshot;
/// Alias matching council spec DTO naming.
pub type TickerQuoteMetrics = SectorQuoteSnapshot;

impl SectorQuoteSnapshot {
    /// Builds a minimal price-only snapshot when 3-month OHLCV history is unavailable.
    pub fn price_only(last_price: f64) -> Self {
        Self {
            last_price,
            ..Self::default()
        }
    }
}

/// Precomputed read-only budget loss/upside preview for a fixed KRW notional budget.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShieldBudgetPreview {
    /// Simulated capital budget in KRW (e.g. 100,000 / 500,000 / 1,000,000).
    pub budget_krw: u64,
    /// Whole shares purchasable at `safe_entry_price_krw`.
    pub max_shares: u64,
    /// Capital deployed (`max_shares * safe_entry_price_krw`).
    pub invested_krw: u64,
    /// Maximum KRW loss if stopped out at `stop_loss_price_krw`.
    pub max_loss_krw: u64,
    /// Expected KRW profit if `target_price_krw` is reached.
    pub expected_target_profit_krw: u64,
    /// `max_loss_krw / budget_krw * 100.0`.
    pub budget_loss_pct: f64,
}

/// Closed-form downside-capped entry/stop/target strategy plan for one ticker.
///
/// Guarantees `0.0 < max_loss_pct <= 3.0`, `risk_reward_ratio >= 1.80`, and
/// exact KRX tick-grid validity across all price tiers and asset classes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownsideShieldPlan {
    /// KRX tick-aligned safe entry price (pulled down toward support if chasing).
    pub safe_entry_price_krw: u64,
    /// Structural support level anchoring the hard stop.
    pub support_price_krw: u64,
    /// Hard stop-loss price aligned UP on the KRX tick grid (`max_loss_pct <= 3.0`).
    pub stop_loss_price_krw: u64,
    /// Primary take-profit price (`>= safe_entry + 1.80 * risk_per_share`).
    pub target_price_krw: u64,
    /// Secondary stretch take-profit price (`>= 2.60x R:R`).
    pub secondary_target_price_krw: u64,
    /// Maximum KRW risk per 1 share (`safe_entry_price_krw - stop_loss_price_krw`).
    pub max_loss_per_share_krw: u64,
    /// Expected KRW reward per 1 share at primary target.
    pub reward_per_share_krw: u64,
    /// `max_loss_per_share_krw / safe_entry_price_krw * 100.0` in `(0.0, 3.0]`.
    pub max_loss_pct: f64,
    /// Primary upside percentage `(target_price_krw - safe_entry_price_krw) / safe_entry_price_krw * 100.0`.
    pub upside_pct: f64,
    /// Secondary upside percentage.
    pub secondary_upside_pct: f64,
    /// `reward_per_share_krw / max_loss_per_share_krw` (`>= 1.80`).
    pub risk_reward_ratio: f64,
    /// Effective KRX tick increment at `safe_entry_price_krw`.
    pub tick_size_krw: u64,
    /// `true` when ticker is an ETF (`>= 2,000 -> 5원` tick grid).
    pub is_etf: bool,
    /// `true` when chasing surge (`sma20_gap_pct > 6.0` or `change_pct > 7.0`) triggered entry capping.
    pub is_chase_capped: bool,
    /// `true` when ticker is `MineBlocked` (new entry forbidden).
    pub entry_blocked: bool,
    /// Suggested whole-share count risking at most `100,000` KRW (`0` when `entry_blocked`).
    pub suggested_qty_for_100k_risk: u64,
    /// Sample 100,000 KRW notional risk preview.
    pub sample_100k: ShieldBudgetPreview,
    /// Sample 500,000 KRW notional risk preview.
    pub sample_500k: ShieldBudgetPreview,
    /// Sample 1,000,000 KRW notional risk preview.
    pub sample_1m: ShieldBudgetPreview,
    /// Concise Korean downside-shield strategy guidance.
    pub shield_strategy_ko: String,
}

impl DownsideShieldPlan {
    /// Safe entry price as `f64` KRW.
    pub fn safe_entry_price(&self) -> f64 {
        self.safe_entry_price_krw as f64
    }

    /// Structural support price as `f64` KRW.
    pub fn support_price(&self) -> f64 {
        self.support_price_krw as f64
    }

    /// Hard stop-loss price as `f64` KRW.
    pub fn hard_stop_price(&self) -> f64 {
        self.stop_loss_price_krw as f64
    }

    /// Primary target price as `f64` KRW.
    pub fn target_price(&self) -> f64 {
        self.target_price_krw as f64
    }
}

/// Compact candidate valuation+volume score projection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectorCandidateScore {
    /// 6-digit normalized KRX ticker code.
    pub ticker: String,
    /// Mutually exclusive highlight tier.
    pub highlight_tier: HighlightTier,
    /// Continuous `[0.0, 1.0]` active volume score.
    pub volume_score: f64,
    /// Continuous `[0.0, 1.0]` undervaluation score.
    pub undervaluation_score: f64,
    /// Geometric synergy score in `[0.0, 1.0]`.
    pub value_volume_score: f64,
    /// Live bullish heatmap attention over ticker's `bullish_cells`.
    pub bullish_heat: f64,
    /// Relative volume ratio (`volume / avg_volume_20d`).
    pub volume_ratio_20d: f64,
    /// Percentage distance from `sma_20`.
    pub sma20_gap_pct: f64,
    /// Percentage discount from 52-week high.
    pub fifty_two_week_discount_pct: f64,
    /// Position inside 20-day high/low range (`[0.0, 1.0]`).
    pub range_pos_20d: f64,
    /// Concise Korean badge rationale.
    pub highlight_reason_ko: String,
}

/// Sector-desk view for one constituent stock or sector ETF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectorStockDeskItem {
    /// 6-digit normalized KRX ticker code.
    pub ticker: String,
    /// Korean display name.
    pub name_ko: String,
    /// `"EQUITY"` or `"ETF"`.
    pub kind: String,
    /// `true` when `kind == "ETF"`.
    pub is_etf: bool,
    /// Ticker's primary `sector_window`.
    pub primary_sector_window: String,
    /// Membership type (`Primary` vs `CatalystLinked`).
    pub membership: SectorMembership,
    /// `true` when `membership == SectorMembership::Primary`.
    pub is_primary_member: bool,
    /// `true` when user currently holds this ticker (`WatchlistHolding.kind == "HOLDING"`).
    pub is_held: bool,
    /// Highlight tier (`PRIME_VALUE_VOLUME` / `SECTOR_LEADER` / `WAIT_PULLBACK` / `MINE_BLOCKED`).
    pub highlight_tier: HighlightTier,
    /// Latest price (0.0 if missing).
    pub last_price: f64,
    /// 1-day percentage change.
    pub change_pct: f64,
    /// Latest cumulative volume.
    pub volume: u64,
    /// 20-day average volume baseline.
    pub avg_volume_20d: f64,
    /// Relative volume ratio `volume / avg_volume_20d`.
    pub volume_ratio_20d: f64,
    /// Effective 20-day SMA reference.
    pub sma_20: f64,
    /// `(last_price - sma_20) / sma_20 * 100.0`.
    pub sma20_gap_pct: f64,
    /// Effective 52-week high reference.
    pub fifty_two_week_high: f64,
    /// Effective 52-week low reference.
    pub fifty_two_week_low: f64,
    /// 20-day swing low reference.
    pub swing_low_20d: f64,
    /// 60-day swing low reference.
    pub swing_low_60d: f64,
    /// `(fifty_two_week_high - last_price) / fifty_two_week_high * 100.0`.
    pub fifty_two_week_discount_pct: f64,
    /// Position within 20-day (or fallback 60d/52w) range in `[0.0, 1.0]`.
    pub range_pos_20d: f64,
    /// Clamped 14-day ATR fraction.
    pub atr_14_pct: f64,
    /// Continuous `[0.0, 1.0]` active volume score.
    pub volume_score: f64,
    /// Continuous `[0.0, 1.0]` undervaluation score.
    pub undervaluation_score: f64,
    /// Geometric synergy score in `[0.0, 1.0]`.
    pub value_volume_score: f64,
    /// Live bullish heatmap attention over ticker's `bullish_cells`.
    pub bullish_heat: f64,
    /// Bullish cells currently lit on the live heatmap.
    pub lit_bullish_cells: Vec<String>,
    /// Risk cells currently alerting on the live heatmap (plus per-ticker mine cells).
    pub alerting_risk_cells: Vec<String>,
    /// Specific Korean mine-block reason when isolated per-ticker or untagged.
    pub mine_block_reason_ko: Option<String>,
    /// Concise Korean badge reason explaining the assigned `highlight_tier`.
    pub highlight_reason_ko: String,
    /// Downside-capped plan (`None` only when `last_price` is missing/invalid).
    pub downside_shield: Option<DownsideShieldPlan>,
}

impl SectorStockDeskItem {
    /// Extracts a compact [`SectorCandidateScore`] view from this desk item.
    pub fn candidate_score(&self) -> SectorCandidateScore {
        SectorCandidateScore {
            ticker: self.ticker.clone(),
            highlight_tier: self.highlight_tier,
            volume_score: self.volume_score,
            undervaluation_score: self.undervaluation_score,
            value_volume_score: self.value_volume_score,
            bullish_heat: self.bullish_heat,
            volume_ratio_20d: self.volume_ratio_20d,
            sma20_gap_pct: self.sma20_gap_pct,
            fifty_two_week_discount_pct: self.fifty_two_week_discount_pct,
            range_pos_20d: self.range_pos_20d,
            highlight_reason_ko: self.highlight_reason_ko.clone(),
        }
    }
}

/// Ranked summary for one of the 9 fundamental sectors (`C01..C09`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectorProspectSummary {
    /// Sector window id (`"C01"`..`"C09"`).
    pub sector_id: String,
    /// Korean sector label.
    pub sector_name_ko: String,
    /// 1-based rank across all 9 fundamental sectors.
    pub rank: u8,
    /// Composite promising sector score in `[0.0, 100.0]`.
    pub prospect_score: f64,
    /// `true` for rank 1 (`오늘 전망 섹터 #1`).
    pub is_top_sector: bool,
    /// `true` when sector is active/switchable with live catalysts or Prime picks.
    pub is_active_sector: bool,
    /// Weighted bullish cell heat component in `[0.0, 1.0]`.
    pub heat_component: f64,
    /// Independent source & cross-window component in `[0.0, 1.0]`.
    pub source_u_component: f64,
    /// 1-hour sector shift momentum component in `[0.0, 1.0]`.
    pub shift_1h_component: f64,
    /// Constituent volume + undervaluation component in `[0.0, 1.0]`.
    pub value_volume_component: f64,
    /// DART mine & bearish cell multiplier in `[0.15, 1.00]`.
    pub risk_penalty_multiplier: f64,
    /// Aggregated independent sources `U` across active bullish cells in this sector.
    pub independent_sources_u: u32,
    /// 1H attention delta from `HourlySituationReport::sector_shifts`.
    pub delta_score_1h: f64,
    /// `"BULLISH"` | `"BEARISH"` | `"MIXED"`.
    pub bias_1h: String,
    /// Top lit bullish cell IDs in this sector window.
    pub lit_bullish_cells: Vec<String>,
    /// Alerting bearish/risk cell IDs in this sector window.
    pub alerting_risk_cells: Vec<String>,
    /// Count of `PRIME_VALUE_VOLUME` stocks inside this sector.
    pub prime_value_volume_count: usize,
    /// Count of `Primary` constituents in this sector.
    pub primary_constituent_count: usize,
    /// Count of `CatalystLinked` constituents included in this sector.
    pub catalyst_linked_count: usize,
    /// Total constituent tickers evaluated for this sector.
    pub constituent_count: usize,
    /// Korean one-line sector thesis.
    pub thesis_ko: String,
    /// At most two eligible names for this sector.
    pub lead_picks: Vec<BlueChipPick>,
}

/// Held-stock defensive sell/trim/rotate alert surfaced in the center desk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeskSellAlertItem {
    /// 6-digit normalized KRX ticker code.
    pub ticker: String,
    /// Korean display name.
    pub name_ko: String,
    /// Playbook action string (`CUT_LOSS_ALERT` / `TRIM_PROFIT` / `ROTATE_CANDIDATE` / `DEFEND_WATCH`).
    pub action: String,
    /// Urgency string (`LOW` / `MEDIUM` / `HIGH` / `CRITICAL`).
    pub urgency: String,
    /// Current unrealized P&L percentage when known.
    pub pnl_pct: Option<f64>,
    /// Reference stop-loss level from holding playbook.
    pub stop_loss_ref: Option<f64>,
    /// Reference take-profit 1 level from holding playbook.
    pub take_profit_1_ref: Option<f64>,
    /// Watchlist alert level (`NONE` / `WATCH` / `WARN` / `ALERT`).
    pub alert_level: String,
    /// Concise Korean rationale.
    pub reason_ko: String,
}

/// Full read-only Promising Sector Desk payload (`GET /api/sector-desk`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromisingSectorDeskReport {
    /// ISO-8601 UTC generation timestamp.
    pub generated_at: String,
    /// Current KST market phase string.
    pub kst_phase: String,
    /// Current market regime.
    pub regime: MarketRegime,
    /// `true` when Open DART freshness check passed.
    pub dart_fresh: bool,
    /// `true` when regime, KST phase, and DART freshness allow new entry analysis.
    pub entry_allowed: bool,
    /// Korean block explanation when `entry_allowed == false`.
    pub entry_block_reason_ko: Option<String>,
    /// Automatically selected `#1` promising sector id (`"C01"`..`"C09"`).
    pub top_sector_id: String,
    /// Currently displayed sector (`selected_sector_override` or `top_sector_id`).
    pub active_sector_id: String,
    /// All 9 sectors ranked descending by `prospect_score`.
    pub sectors: Vec<SectorProspectSummary>,
    /// Constituents of `active_sector_id` sorted by `HighlightTier` & `value_volume_score`.
    pub active_sector_stocks: Vec<SectorStockDeskItem>,
    /// Global `PRIME_VALUE_VOLUME` highlights across active sectors (up to 2).
    pub prime_value_volume_picks: Vec<SectorStockDeskItem>,
    /// Urgent held-stock sell/trim/rotate alerts for the Sell Desk.
    pub sell_desk_alerts: Vec<DeskSellAlertItem>,
    /// Mandatory read-only advisory disclaimer.
    pub read_only_notice_ko: String,
}

/// Borrowed inputs to [`evaluate_promising_sector_desk`].
#[derive(Debug, Clone)]
pub struct SectorDeskInput<'a> {
    /// Live 100-cell heatmap state.
    pub heatmap: &'a Heatmap,
    /// 41-ticker (or custom) universe metadata.
    pub tickers: &'a [TickerMapEntry],
    /// Quote & 3-month OHLCV snapshots keyed by 6-digit ticker code.
    pub quotes: &'a HashMap<String, SectorQuoteSnapshot>,
    /// Recent quality-gated signal rows (used for per-ticker DART mine isolation).
    pub signals: &'a [RawItemSignalRow],
    /// Active watchlist & holding rows.
    pub holdings: &'a [WatchlistHolding],
    /// Computed holding playbooks.
    pub playbooks: &'a [HoldingPlaybook],
    /// Latest hourly situation report (supplies `sector_shifts`).
    pub situation: Option<&'a HourlySituationReport>,
    /// Today's recommended pick drafts.
    pub recommended_picks: &'a [RecommendedPickDraft],
    /// Current market regime.
    pub regime: MarketRegime,
    /// Current KST market phase.
    pub phase: KstMarketPhase,
    /// Convergence gate mode.
    pub gate_mode: GateMode,
    /// `true` when Open DART freshness gate allows new entries.
    pub dart_fresh: bool,
    /// Optional UI-selected sector (`"C01"`..`"C09"`) to switch the center desk.
    pub selected_sector_override: Option<&'a str>,
    /// Evaluation UTC timestamp.
    pub now: DateTime<Utc>,
}

/// Structured per-ticker mine-isolation verdict (`C09-06` dilution / `C09-07` audit-halt).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MineBlockVerdict {
    /// Normalized 6-digit ticker code.
    pub ticker: String,
    /// `true` when new buy consideration for this ticker is blocked by a mine signal/cell.
    pub blocked: bool,
    /// Specific mine cell ids blocking this ticker (`C09-06` and/or `C09-07`).
    pub triggered_cells: Vec<String>,
    /// `true` when a signal explicitly named or tagged this ticker.
    pub is_direct_company_mention: bool,
    /// `true` when an untagged signal or heatmap-only alert triggered via `risk_cells`.
    pub is_untagged_market_mine: bool,
    /// Korean reason when `blocked == true`.
    pub reason_ko: Option<String>,
}

/// Per-ticker & synthetic-heatmap mine-cell (`C09-06`/`C09-07`) tracker so one company's
/// dilution/audit disclosure or non-catalog small-cap KIND notice never poisons unrelated KRX equities.
#[derive(Debug, Clone)]
pub struct TickerMineState {
    specific_mine_cells: HashMap<String, Vec<String>>,
    specific_mine_titles: HashMap<String, String>,
    any_c09_06_signals: bool,
    any_c09_07_signals: bool,
}

impl TickerMineState {
    /// Builds per-ticker mine state from quality-scored signals and catalog universe.
    pub fn from_signals(signals: &[RawItemSignalRow], universe: &[TickerMapEntry]) -> Self {
        let catalog = Catalog::default_embedded();
        let search_universe = merge_catalog_universe(universe, &catalog);
        let mut state = Self {
            specific_mine_cells: HashMap::new(),
            specific_mine_titles: HashMap::new(),
            any_c09_06_signals: false,
            any_c09_07_signals: false,
        };

        for row in signals {
            if row.quality_grade == "REJECT" || row.polarity > -0.30 {
                continue;
            }
            let cells = resolve_matched_cells(row, &catalog);
            let has_06 = cells.iter().any(|c| c == "C09-06");
            let has_07 = cells.iter().any(|c| c == "C09-07");
            if !has_06 && !has_07 {
                continue;
            }
            state.any_c09_06_signals |= has_06;
            state.any_c09_07_signals |= has_07;

            let mentions = resolve_direct_mentions(row, &search_universe);
            if !mentions.is_empty() {
                for ticker in mentions {
                    let entry = state.specific_mine_cells.entry(ticker.clone()).or_default();
                    if has_06 && !entry.contains(&"C09-06".to_string()) {
                        entry.push("C09-06".to_string());
                    }
                    if has_07 && !entry.contains(&"C09-07".to_string()) {
                        entry.push("C09-07".to_string());
                    }
                    state
                        .specific_mine_titles
                        .entry(ticker)
                        .or_insert_with(|| row.title.trim().to_string());
                }
            }
        }

        state
    }

    /// Evaluates whether a specific [`TickerMapEntry`] is blocked from new buy consideration.
    pub fn evaluate_entry(&self, entry: &TickerMapEntry, heatmap: &Heatmap) -> MineBlockVerdict {
        let norm_ticker = normalize_ticker_code(&entry.ticker);
        let mut triggered = Vec::new();
        let mut is_direct = false;
        let mut is_untagged = false;

        if let Some(cells) = self.specific_mine_cells.get(&norm_ticker) {
            is_direct = true;
            for c in cells {
                if !triggered.contains(c) {
                    triggered.push(c.clone());
                }
            }
        }

        let watches_06 = entry.risk_cells.iter().any(|c| c == "C09-06");
        let watches_07 = entry.risk_cells.iter().any(|c| c == "C09-07");

        if !self.any_c09_06_signals && watches_06 && mine_cell_lit_single(heatmap, "C09-06") {
            is_untagged = true;
            if !triggered.contains(&"C09-06".to_string()) {
                triggered.push("C09-06".to_string());
            }
        }
        if !self.any_c09_07_signals && watches_07 && mine_cell_lit_single(heatmap, "C09-07") {
            is_untagged = true;
            if !triggered.contains(&"C09-07".to_string()) {
                triggered.push("C09-07".to_string());
            }
        }

        let blocked = !triggered.is_empty();
        let reason_ko = if !blocked {
            None
        } else if is_direct {
            let title_hint = self
                .specific_mine_titles
                .get(&norm_ticker)
                .filter(|t| !t.is_empty())
                .map(|t| format!(" — '{}'", truncate_chars(t, 28)))
                .unwrap_or_default();
            Some(format!(
                "종목 직접 지뢰 경보({}){title_hint}",
                triggered.join(", ")
            ))
        } else {
            Some(format!(
                "공통 지뢰 경보({}) 감시 차단",
                triggered.join(", ")
            ))
        };

        MineBlockVerdict {
            ticker: norm_ticker,
            blocked,
            triggered_cells: triggered,
            is_direct_company_mention: is_direct,
            is_untagged_market_mine: is_untagged,
            reason_ko,
        }
    }
}

/// Evaluates whether `ticker` is blocked from new buy consideration due to `C09-06`/`C09-07`
/// with strict per-ticker isolation against `signals` and `heatmap`.
pub fn evaluate_ticker_mine_block(
    ticker: &str,
    signals: &[RawItemSignalRow],
    heatmap: &Heatmap,
    universe: &[TickerMapEntry],
) -> MineBlockVerdict {
    let norm = normalize_ticker_code(ticker);
    let catalog = Catalog::default_embedded();
    let merged = merge_catalog_universe(universe, &catalog);
    let state = TickerMineState::from_signals(signals, &merged);

    if let Some(entry) = merged
        .iter()
        .find(|e| normalize_ticker_code(&e.ticker) == norm)
    {
        return state.evaluate_entry(entry, heatmap);
    }

    let synthetic = TickerMapEntry {
        ticker: norm,
        name_ko: String::new(),
        kind: "EQUITY".to_string(),
        sector_window: String::new(),
        bullish_cells: Vec::new(),
        risk_cells: vec!["C09-06".to_string(), "C09-07".to_string()],
    };
    state.evaluate_entry(&synthetic, heatmap)
}

/// Convenience boolean wrapper around [`evaluate_ticker_mine_block`] for Order Gate Layer 2.
pub fn is_ticker_mine_blocked_for_buy(
    ticker: &str,
    signals: &[RawItemSignalRow],
    heatmap: &Heatmap,
    universe: &[TickerMapEntry],
) -> bool {
    evaluate_ticker_mine_block(ticker, signals, heatmap, universe).blocked
}

/// Previews whole-share sizing and exact KRW risk/upside for any capital budget.
pub fn preview_shield_risk(plan: &DownsideShieldPlan, budget_krw: u64) -> ShieldBudgetPreview {
    if plan.entry_blocked || plan.safe_entry_price_krw == 0 || budget_krw == 0 {
        return ShieldBudgetPreview {
            budget_krw,
            max_shares: 0,
            invested_krw: 0,
            max_loss_krw: 0,
            expected_target_profit_krw: 0,
            budget_loss_pct: 0.0,
        };
    }

    let max_shares = budget_krw / plan.safe_entry_price_krw;
    let invested_krw = max_shares.saturating_mul(plan.safe_entry_price_krw);
    let max_loss_krw = max_shares.saturating_mul(plan.max_loss_per_share_krw);
    let expected_target_profit_krw = max_shares.saturating_mul(plan.reward_per_share_krw);
    let budget_loss_pct = if budget_krw > 0 {
        (max_loss_krw as f64) / (budget_krw as f64) * 100.0
    } else {
        0.0
    };

    ShieldBudgetPreview {
        budget_krw,
        max_shares,
        invested_krw,
        max_loss_krw,
        expected_target_profit_krw,
        budget_loss_pct,
    }
}

/// Computes the deterministic KRX tick-aligned [`DownsideShieldPlan`] for one ticker.
///
/// Guarantees `0.0 < max_loss_pct <= 3.0`, `risk_reward_ratio >= 1.80`, and
/// `is_valid_krx_tick(price, is_etf)` on all computed prices whenever `last_price >= 34.0`.
pub fn build_downside_shield_plan(
    metrics: &SectorQuoteSnapshot,
    is_etf: bool,
    tier: HighlightTier,
) -> Option<DownsideShieldPlan> {
    if !metrics.last_price.is_finite() || metrics.last_price < MIN_SHIELD_PRICE_KRW {
        return None;
    }

    let resolved = resolve_quote_metrics(metrics);
    let p = resolved.last_price;
    let atr_pct = resolved.atr_14_pct;
    let sma_20 = resolved.sma_20;
    let gap_pct = resolved.sma20_gap_pct;
    let change_pct = resolved.change_pct;
    let prev_close = resolved.prev_close;

    // 1. Anti-chase safe entry price aligned DOWN onto the KRX tick grid.
    let (raw_entry, is_chase_capped) = if gap_pct > 6.0 || change_pct > 7.0 {
        let sma_cap = if resolved.has_explicit_sma20 && sma_20 > 0.0 {
            sma_20 * 1.025
        } else {
            p * 0.970
        };
        let surge_cap = if change_pct > 7.0 && prev_close > 0.0 && prev_close < p {
            prev_close * 1.035
        } else {
            p
        };
        let capped = p.min(sma_cap).min(surge_cap);
        let strict_capped = if capped >= p * 0.999 {
            p * 0.970
        } else {
            capped
        };
        (strict_capped.max(MIN_SHIELD_PRICE_KRW), true)
    } else if gap_pct > 2.5 {
        let pull = (p - 0.35 * p * atr_pct).max(sma_20);
        (pull.min(p).max(MIN_SHIELD_PRICE_KRW), false)
    } else {
        (p, false)
    };

    let mut safe_entry_krw = round_krx_tick_down(raw_entry, is_etf);
    if is_chase_capped {
        let last_tick_down = round_krx_tick_down(p, is_etf);
        if safe_entry_krw >= last_tick_down && last_tick_down > MIN_SHIELD_PRICE_KRW as u64 {
            safe_entry_krw = prev_krx_tick(last_tick_down, is_etf);
        }
    }
    if safe_entry_krw < MIN_SHIELD_PRICE_KRW as u64 {
        return None;
    }

    let entry_f = safe_entry_krw as f64;
    let atr_e = entry_f * atr_pct;
    let one_tick_below = prev_krx_tick(safe_entry_krw, is_etf);
    if one_tick_below == 0 {
        return None;
    }

    // 2. Structural support inside [0.980 * E, 0.996 * E], aligned DOWN.
    let support_candidates: [f64; 4] = [
        resolved.raw_sma_20.unwrap_or(0.0),
        resolved.raw_swing_low_20d.unwrap_or(0.0),
        resolved.raw_swing_low_60d.unwrap_or(0.0),
        resolved.raw_low_52w.unwrap_or(0.0),
    ];
    let best_structural = support_candidates
        .into_iter()
        .filter(|&lvl| lvl.is_finite() && lvl >= entry_f * 0.980 && lvl <= entry_f * 0.996)
        .fold(None::<f64>, |acc, x| Some(acc.map_or(x, |cur| cur.max(x))));

    let raw_support = best_structural.unwrap_or(entry_f - 0.70 * atr_e);
    let support_krw =
        round_krx_tick_down(raw_support.clamp(entry_f * 0.975, entry_f * 0.995), is_etf)
            .min(one_tick_below)
            .max(1);

    // 3. Hard stop-loss aligned UP inside [-3.00%, -1.50%] from safe_entry_krw.
    let min_stop_floor_krw = ((97_u128 * (safe_entry_krw as u128)).div_ceil(100)) as u64;
    let desired_stop_f = match best_structural {
        Some(_) => (support_krw as f64) - 0.35 * atr_e,
        None => entry_f * (1.0 - (1.05 * atr_pct).clamp(0.015, 0.030)),
    };
    let clamped_stop_f = desired_stop_f.clamp(min_stop_floor_krw as f64, entry_f * (1.0 - 0.015));
    let mut stop_loss_krw = round_krx_tick_up(clamped_stop_f, is_etf).min(one_tick_below);

    // Enforce exact IEEE-754 <= 3.0% cap even at small price grids.
    while stop_loss_krw < one_tick_below
        && (((safe_entry_krw.saturating_sub(stop_loss_krw)) as f64) / entry_f * 100.0)
            > DEFAULT_MAX_LOSS_CAP_PCT
    {
        stop_loss_krw = next_krx_tick(stop_loss_krw, is_etf).min(one_tick_below);
    }

    let max_loss_per_share_krw = safe_entry_krw.saturating_sub(stop_loss_krw).max(1);
    let max_loss_pct = (max_loss_per_share_krw as f64) / entry_f * 100.0;

    // 4. Primary & secondary take-profit targets aligned UP (>= 1.80x R:R guaranteed).
    let min_rr_krw = safe_entry_krw
        .saturating_add(((9_u128 * (max_loss_per_share_krw as u128)).div_ceil(5)) as u64);
    let atr_target_f = entry_f * (1.0 + (1.6 * atr_pct).clamp(0.035, 0.085));
    let sma_magnet_f = if resolved.has_explicit_sma20 && sma_20 > entry_f * 1.035 {
        sma_20.min(entry_f * 1.075)
    } else {
        0.0
    };
    let mut target_krw = round_krx_tick_up(
        (min_rr_krw as f64).max(atr_target_f).max(sma_magnet_f),
        is_etf,
    );
    while ((target_krw.saturating_sub(safe_entry_krw) as f64) / (max_loss_per_share_krw as f64))
        < MIN_RISK_REWARD_RATIO
    {
        target_krw = next_krx_tick(target_krw, is_etf);
    }

    let min_rr2_krw = safe_entry_krw
        .saturating_add(((13_u128 * (max_loss_per_share_krw as u128)).div_ceil(5)) as u64);
    let atr_target2_f = entry_f * (1.0 + (2.4 * atr_pct).clamp(0.055, 0.12));
    let secondary_target_krw = round_krx_tick_up((min_rr2_krw as f64).max(atr_target2_f), is_etf)
        .max(next_krx_tick(target_krw, is_etf));

    let reward_per_share_krw = target_krw.saturating_sub(safe_entry_krw);
    let upside_pct = (reward_per_share_krw as f64) / entry_f * 100.0;
    let secondary_upside_pct =
        (secondary_target_krw.saturating_sub(safe_entry_krw) as f64) / entry_f * 100.0;
    let risk_reward_ratio = (reward_per_share_krw as f64) / (max_loss_per_share_krw as f64);
    let tick_size_krw = krx_tick_krw(safe_entry_krw, is_etf);
    let entry_blocked = tier == HighlightTier::MineBlocked;

    let suggested_qty_for_100k_risk = if entry_blocked || max_loss_per_share_krw == 0 {
        0
    } else {
        RISK_BUDGET_KRW / max_loss_per_share_krw
    };

    let shield_strategy_ko = match tier {
        HighlightTier::MineBlocked => {
            "지뢰 셀 점등(유증·감사의견·대규모 오버행) — 신규 매수 절대 금지, 보유 시 즉시 청산·대체 검토"
                .to_string()
        }
        HighlightTier::WaitPullback if is_chase_capped => format!(
            "이격 과열({gap_pct:+.1}%) 추격 금지 — 지지선 {safe_entry_krw}원 눌림 대기, 이탈 손절 {stop_loss_krw}원(-{max_loss_pct:.2}%)"
        ),
        HighlightTier::PrimeValueVolume => format!(
            "거래량 {vr:.1}x·52주 고점대비 -{disc:.0}% 저평가 — {safe_entry_krw}원 이하 분할 진입, {stop_loss_krw}원(-{max_loss_pct:.2}%) 칼손절 / 목표 {target_krw}원(손익비 {risk_reward_ratio:.2})",
            vr = resolved.volume_ratio_20d,
            disc = resolved.fifty_two_week_discount_pct,
        ),
        _ => format!(
            "지지선 {support_krw}원 방어 기준 — {safe_entry_krw}원 이하 진입, 손절 {stop_loss_krw}원(-{max_loss_pct:.2}%)·목표 {target_krw}원(손익비 {risk_reward_ratio:.2})"
        ),
    };

    let mut plan = DownsideShieldPlan {
        safe_entry_price_krw: safe_entry_krw,
        support_price_krw: support_krw,
        stop_loss_price_krw: stop_loss_krw,
        target_price_krw: target_krw,
        secondary_target_price_krw: secondary_target_krw,
        max_loss_per_share_krw,
        reward_per_share_krw,
        max_loss_pct,
        upside_pct,
        secondary_upside_pct,
        risk_reward_ratio,
        tick_size_krw,
        is_etf,
        is_chase_capped,
        entry_blocked,
        suggested_qty_for_100k_risk,
        sample_100k: ShieldBudgetPreview {
            budget_krw: 100_000,
            max_shares: 0,
            invested_krw: 0,
            max_loss_krw: 0,
            expected_target_profit_krw: 0,
            budget_loss_pct: 0.0,
        },
        sample_500k: ShieldBudgetPreview {
            budget_krw: 500_000,
            max_shares: 0,
            invested_krw: 0,
            max_loss_krw: 0,
            expected_target_profit_krw: 0,
            budget_loss_pct: 0.0,
        },
        sample_1m: ShieldBudgetPreview {
            budget_krw: 1_000_000,
            max_shares: 0,
            invested_krw: 0,
            max_loss_krw: 0,
            expected_target_profit_krw: 0,
            budget_loss_pct: 0.0,
        },
        shield_strategy_ko,
    };

    plan.sample_100k = preview_shield_risk(&plan, 100_000);
    plan.sample_500k = preview_shield_risk(&plan, 500_000);
    plan.sample_1m = preview_shield_risk(&plan, 1_000_000);

    Some(plan)
}

/// Evaluates one ticker's `volume_score`, `undervaluation_score`, `value_volume_score`,
/// `HighlightTier`, and `DownsideShieldPlan`.
pub fn evaluate_stock_value_volume_and_shield(
    entry: &TickerMapEntry,
    metrics: Option<&SectorQuoteSnapshot>,
    heatmap: &Heatmap,
    membership: SectorMembership,
    is_held: bool,
    mine_verdict: &MineBlockVerdict,
    is_recommended_pick: bool,
) -> SectorStockDeskItem {
    let is_etf = entry.kind.eq_ignore_ascii_case("ETF");
    let lit_bullish_cells = collect_lit_bullish_cells(heatmap, &entry.bullish_cells);
    let bullish_heat = max_bullish_heat(heatmap, &entry.bullish_cells);
    let mut alerting_risk_cells = collect_alerting_risk_cells(heatmap, &entry.risk_cells);

    if mine_verdict.blocked {
        for mc in &mine_verdict.triggered_cells {
            if !alerting_risk_cells.contains(mc) {
                alerting_risk_cells.push(mc.clone());
            }
        }
    }

    let c10_07_lit = cell_is_active_bullish(heatmap, VOLUME_SURGE_CELL);
    let c10_10_overheat = risk_cell_alerting(heatmap, OVERHEAT_CELL);
    let c09_08_severe = cell_polarity_at_most(heatmap, OVERHANG_CELL, -0.50);

    let resolved = metrics
        .filter(|m| m.last_price.is_finite() && m.last_price > 0.0)
        .map(resolve_quote_metrics);

    let (
        last_price,
        change_pct,
        volume,
        avg_volume_20d,
        volume_ratio_20d,
        sma_20,
        sma20_gap_pct,
        fifty_two_week_high,
        fifty_two_week_low,
        swing_low_20d,
        swing_low_60d,
        fifty_two_week_discount_pct,
        range_pos_20d,
        atr_14_pct,
        volume_score,
        undervaluation_score,
        value_volume_score,
        has_valuation_history,
    ) = if let Some(ref rq) = resolved {
        let vol_score = compute_volume_score(
            rq.volume_ratio_20d,
            rq.change_pct,
            rq.volume,
            rq.avg_volume_20d,
            c10_07_lit,
        );
        let under_score = compute_undervaluation_score(rq);
        let vv_score =
            (0.55 * (vol_score * under_score).sqrt() + 0.25 * under_score + 0.20 * vol_score)
                .clamp(0.0, 1.0);
        (
            rq.last_price,
            rq.change_pct,
            rq.volume,
            rq.avg_volume_20d,
            rq.volume_ratio_20d,
            rq.sma_20,
            rq.sma20_gap_pct,
            rq.high_52w,
            rq.low_52w,
            rq.swing_low_20d,
            rq.swing_low_60d,
            rq.fifty_two_week_discount_pct,
            rq.range_pos_20d,
            rq.atr_14_pct,
            vol_score,
            under_score,
            vv_score,
            rq.has_valuation_history,
        )
    } else {
        (
            0.0,
            0.0,
            0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.50,
            DEFAULT_ATR_PCT,
            0.0,
            0.0,
            0.0,
            false,
        )
    };

    let severe_overhang_block = c09_08_severe && alerting_risk_cells.len() >= 2;
    let non_mine_risks = alerting_risk_cells
        .iter()
        .filter(|c| !MINE_CELLS.contains(&c.as_str()))
        .count();

    let highlight_tier = if mine_verdict.blocked || severe_overhang_block {
        HighlightTier::MineBlocked
    } else if c10_10_overheat
        || sma20_gap_pct > 6.0
        || !(-3.5..=8.0).contains(&change_pct)
        || (non_mine_risks >= 2 && bullish_heat < LIT_THRESHOLD)
    {
        HighlightTier::WaitPullback
    } else if has_valuation_history
        && volume_ratio_20d >= 1.20
        && volume_score >= 0.60
        && undervaluation_score >= 0.58
        && value_volume_score >= 0.64
        && (fifty_two_week_discount_pct >= 12.0 || (sma20_gap_pct <= 1.5 && range_pos_20d <= 0.45))
    {
        HighlightTier::PrimeValueVolume
    } else if bullish_heat >= LIT_THRESHOLD
        || volume_ratio_20d >= 1.15
        || is_recommended_pick
        || (is_etf && bullish_heat > 0.0)
    {
        HighlightTier::SectorLeader
    } else {
        HighlightTier::WaitPullback
    };

    let highlight_reason_ko = build_highlight_reason_ko(
        highlight_tier,
        mine_verdict,
        severe_overhang_block,
        c10_10_overheat,
        sma20_gap_pct,
        change_pct,
        volume_ratio_20d,
        fifty_two_week_discount_pct,
        bullish_heat,
        &lit_bullish_cells,
    );

    let downside_shield = metrics
        .filter(|m| m.last_price.is_finite() && m.last_price >= MIN_SHIELD_PRICE_KRW)
        .and_then(|m| build_downside_shield_plan(m, is_etf, highlight_tier));

    SectorStockDeskItem {
        ticker: normalize_ticker_code(&entry.ticker),
        name_ko: entry.name_ko.clone(),
        kind: entry.kind.clone(),
        is_etf,
        primary_sector_window: entry.sector_window.clone(),
        membership,
        is_primary_member: membership == SectorMembership::Primary,
        is_held,
        highlight_tier,
        last_price,
        change_pct,
        volume,
        avg_volume_20d,
        volume_ratio_20d,
        sma_20,
        sma20_gap_pct,
        fifty_two_week_high,
        fifty_two_week_low,
        swing_low_20d,
        swing_low_60d,
        fifty_two_week_discount_pct,
        range_pos_20d,
        atr_14_pct,
        volume_score,
        undervaluation_score,
        value_volume_score,
        bullish_heat,
        lit_bullish_cells,
        alerting_risk_cells,
        mine_block_reason_ko: mine_verdict.reason_ko.clone(),
        highlight_reason_ko,
        downside_shield,
    }
}

/// Evaluates all 9 fundamental sectors (`C01..C09`), ranks today's promising
/// sector (`#1`), classifies `PRIME_VALUE_VOLUME` picks, isolates per-ticker
/// mines, and builds read-only `DownsideShieldPlan` guides.
pub fn evaluate_promising_sector_desk(input: &SectorDeskInput<'_>) -> PromisingSectorDeskReport {
    let catalog = Catalog::default_embedded();
    let universe = resolve_sector_universe(input.tickers, &catalog);
    let mine_state = TickerMineState::from_signals(input.signals, &universe);
    let held_tickers = collect_held_tickers(input.holdings);
    let recommended_tickers: HashSet<String> = input
        .recommended_picks
        .iter()
        .filter(|p| p.mine_cells_clear && p.gate_ok)
        .map(|p| normalize_ticker_code(&p.ticker))
        .collect();

    let (entry_allowed, entry_block_reason_ko) =
        resolve_entry_gate(input.regime, input.phase, input.dart_fresh);

    let mut shift_by_sector: HashMap<&str, (f64, &str)> = HashMap::new();
    if let Some(sit) = input.situation {
        for s in &sit.sector_shifts {
            shift_by_sector.insert(s.category.as_str(), (s.delta_score, s.bias.as_str()));
        }
    }

    let mut per_sector_items: HashMap<String, Vec<SectorStockDeskItem>> = HashMap::new();
    let mut ranked_rows: Vec<(u8, SectorProspectSummary)> =
        Vec::with_capacity(SECTOR_METADATA.len());

    for &(sector_id, sector_name_ko, priority) in &SECTOR_METADATA {
        let constituents = select_sector_constituents(sector_id, &universe, input.heatmap);
        let mut items: Vec<SectorStockDeskItem> = Vec::with_capacity(constituents.len());
        let mut weighted_vv_values: Vec<f64> = Vec::new();
        let mut primary_count = 0usize;
        let mut catalyst_count = 0usize;
        let mut mine_blocked_count = 0usize;
        let mut prime_count = 0usize;

        for (entry, membership) in constituents {
            if membership == SectorMembership::Primary {
                primary_count += 1;
            } else {
                catalyst_count += 1;
            }
            let norm = normalize_ticker_code(&entry.ticker);
            let metrics = input
                .quotes
                .get(&norm)
                .or_else(|| input.quotes.get(&entry.ticker));
            let mine_verdict = mine_state.evaluate_entry(entry, input.heatmap);
            let item = evaluate_stock_value_volume_and_shield(
                entry,
                metrics,
                input.heatmap,
                membership,
                held_tickers.contains(&norm),
                &mine_verdict,
                recommended_tickers.contains(&norm),
            );

            if item.highlight_tier == HighlightTier::MineBlocked {
                mine_blocked_count += 1;
            } else {
                let w_i = match membership {
                    SectorMembership::Primary => 1.00,
                    SectorMembership::CatalystLinked if sector_id == "C09" => 1.00,
                    SectorMembership::CatalystLinked => 0.75,
                };
                weighted_vv_values.push(w_i * item.value_volume_score);
                if item.highlight_tier == HighlightTier::PrimeValueVolume {
                    prime_count += 1;
                }
            }
            items.push(item);
        }

        sort_sector_items(&mut items);

        // Compute S_heat(s) and S_U(s) over active bullish cells in this sector window.
        let mut bullish_cells: Vec<(f64, f64, u32, u32, String)> = Vec::new();
        let mut alerting_risk_cells: Vec<String> = Vec::new();
        for col in 1u8..=10 {
            let cid_str = format!("{sector_id}-{col:02}");
            let Ok(id) = cid_str.parse::<CellId>() else {
                continue;
            };
            let Some(st) = input.heatmap.cell(id) else {
                continue;
            };
            let is_mine_cell = MINE_CELLS.contains(&cid_str.as_str());
            if input.heatmap.pin_weight(id).0 > 0.0
                && !is_mine_cell
                && st.polarity >= 0.25
                && st.attention_score > 0.0
            {
                let h = st.attention_score * (0.65 + 0.35 * st.polarity.clamp(0.0, 1.0));
                bullish_cells.push((
                    h,
                    st.attention_score,
                    st.independent_sources,
                    st.categories,
                    cid_str.clone(),
                ));
            }
            if st.polarity <= -0.25 && st.attention_score >= LIT_THRESHOLD {
                alerting_risk_cells.push(cid_str);
            }
        }

        bullish_cells.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.4.cmp(&b.4))
        });

        let h1 = bullish_cells.first().map_or(0.0, |x| x.0);
        let top3_count = bullish_cells.len().min(3);
        let h_top3 = if top3_count == 0 {
            0.0
        } else {
            bullish_cells.iter().take(3).map(|x| x.0).sum::<f64>() / (top3_count as f64)
        };
        let n_lit_bull = bullish_cells
            .iter()
            .filter(|x| x.1 >= LIT_THRESHOLD)
            .count();
        let s_heat = (0.45 * h1 + 0.35 * h_top3 + 0.20 * ((n_lit_bull as f64) / 3.0).min(1.0))
            .clamp(0.0, 1.0);

        let u_bull: u32 = bullish_cells.iter().map(|x| x.2).sum();
        let k_max: u32 = bullish_cells.iter().map(|x| x.3).max().unwrap_or(0);
        let s_u = (0.75 * ((u_bull as f64) / 8.0).min(1.0)
            + 0.25 * ((k_max as f64) / 3.0).min(1.0))
        .clamp(0.0, 1.0);

        let (delta_score_1h, bias_1h) = shift_by_sector
            .get(sector_id)
            .copied()
            .unwrap_or((0.0, "MIXED"));
        let s_shift_1h = if !shift_by_sector.contains_key(sector_id) {
            0.50
        } else {
            let signed_delta = match bias_1h {
                "BULLISH" => delta_score_1h,
                "BEARISH" => -delta_score_1h.max(0.0) + delta_score_1h.min(0.0),
                _ => 0.5 * delta_score_1h,
            };
            (0.50 + signed_delta / 0.60).clamp(0.0, 1.0)
        };

        weighted_vv_values.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let vv_top3_count = weighted_vv_values.len().min(3);
        let q_bar_top3 = if vv_top3_count == 0 {
            0.0
        } else {
            weighted_vv_values.iter().take(3).sum::<f64>() / (vv_top3_count as f64)
        };
        let s_vv =
            (0.70 * q_bar_top3 + 0.30 * ((prime_count as f64) / 2.0).min(1.0)).clamp(0.0, 1.0);

        let n_total = items.len().max(1);
        let f_mine = (mine_blocked_count as f64) / (n_total as f64);
        let n_bear_non_mine = alerting_risk_cells
            .iter()
            .filter(|c| !MINE_CELLS.contains(&c.as_str()))
            .count();
        let c09_mine_factor = if sector_id == "C09"
            && (mine_cell_lit_single(input.heatmap, "C09-06")
                || mine_cell_lit_single(input.heatmap, "C09-07"))
        {
            0.60
        } else {
            1.00
        };
        let m_pen = ((1.0 - 0.65 * f_mine)
            * 0.88_f64.powi(n_bear_non_mine as i32).max(0.55)
            * c09_mine_factor)
            .clamp(0.15, 1.00);

        let raw_score = 0.38 * s_heat + 0.20 * s_u + 0.17 * s_shift_1h + 0.25 * s_vv;
        let prospect_score = ((raw_score * m_pen).clamp(0.0, 1.0) * 1000.0).round() / 10.0;

        let lit_bullish_cell_ids: Vec<String> = bullish_cells.into_iter().map(|x| x.4).collect();
        let thesis_ko = build_sector_thesis_ko(
            sector_id,
            sector_name_ko,
            prospect_score,
            prime_count,
            &lit_bullish_cell_ids,
            &alerting_risk_cells,
            bias_1h,
        );
        let evidence_mode = if input.gate_mode == GateMode::Live {
            "VERIFIED_LIVE"
        } else {
            "SHADOW"
        };
        let mut ranked_leads: Vec<&SectorStockDeskItem> = items
            .iter()
            .filter(|item| {
                item.highlight_tier == HighlightTier::PrimeValueVolume || item.is_primary_member
            })
            .filter(|item| desk_item_eligible(item))
            .collect();
        ranked_leads.sort_by(|a, b| {
            b.value_volume_score
                .partial_cmp(&a.value_volume_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.ticker.cmp(&b.ticker))
        });
        let lead_picks = ranked_leads
            .into_iter()
            .take(MAX_RECOMMENDATIONS)
            .enumerate()
            .map(|(idx, item)| BlueChipPick {
                rank_no: (idx + 1) as u8,
                ticker: item.ticker.clone(),
                name_ko: item.name_ko.clone(),
                primary_window: item.primary_sector_window.clone(),
                score: item.value_volume_score,
                trace_cells: Vec::new(),
                entry_price_guide: item
                    .downside_shield
                    .as_ref()
                    .map(|plan| plan.safe_entry_price_krw as f64)
                    .unwrap_or(item.last_price),
                take_profit_guide: item
                    .downside_shield
                    .as_ref()
                    .map(|plan| plan.target_price_krw as f64)
                    .unwrap_or(item.last_price),
                stop_loss_guide: item
                    .downside_shield
                    .as_ref()
                    .map(|plan| plan.stop_loss_price_krw as f64)
                    .unwrap_or(0.0),
                evidence_mode: evidence_mode.to_string(),
            })
            .collect();

        let summary = SectorProspectSummary {
            sector_id: sector_id.to_string(),
            sector_name_ko: sector_name_ko.to_string(),
            rank: 0,
            prospect_score,
            is_top_sector: false,
            is_active_sector: false,
            heat_component: s_heat,
            source_u_component: s_u,
            shift_1h_component: s_shift_1h,
            value_volume_component: s_vv,
            risk_penalty_multiplier: m_pen,
            independent_sources_u: u_bull,
            delta_score_1h,
            bias_1h: bias_1h.to_string(),
            lit_bullish_cells: lit_bullish_cell_ids,
            alerting_risk_cells,
            prime_value_volume_count: prime_count,
            primary_constituent_count: primary_count,
            catalyst_linked_count: catalyst_count,
            constituent_count: items.len(),
            thesis_ko,
            lead_picks,
        };

        per_sector_items.insert(sector_id.to_string(), items);
        ranked_rows.push((priority, summary));
    }

    ranked_rows.sort_by(|a, b| {
        b.1.prospect_score
            .partial_cmp(&a.1.prospect_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.1.prime_value_volume_count
                    .cmp(&a.1.prime_value_volume_count)
            })
            .then_with(|| {
                b.1.lit_bullish_cells
                    .len()
                    .cmp(&a.1.lit_bullish_cells.len())
            })
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut sectors: Vec<SectorProspectSummary> = ranked_rows
        .into_iter()
        .enumerate()
        .map(|(idx, (_, mut s))| {
            s.rank = (idx + 1) as u8;
            s.is_top_sector = s.rank == 1;
            s.is_active_sector = s.is_top_sector
                || !s.lit_bullish_cells.is_empty()
                || s.prime_value_volume_count > 0
                || s.prospect_score >= 25.0;
            s
        })
        .collect();

    if sectors.is_empty() {
        // Unreachable since SECTOR_METADATA always has 9 items, kept defensive.
        sectors = Vec::new();
    }

    let top_sector_id = sectors
        .first()
        .map(|s| s.sector_id.clone())
        .unwrap_or_else(|| "C03".to_string());

    let active_sector_id = input
        .selected_sector_override
        .map(str::trim)
        .filter(|id| SECTOR_METADATA.iter().any(|(sid, _, _)| sid == id))
        .map(str::to_string)
        .unwrap_or_else(|| top_sector_id.clone());

    let active_sector_stocks = per_sector_items
        .get(&active_sector_id)
        .cloned()
        .unwrap_or_default();

    let active_sector_set: HashSet<&str> = sectors
        .iter()
        .filter(|s| s.is_active_sector)
        .map(|s| s.sector_id.as_str())
        .collect();

    let mut prime_by_ticker: HashMap<String, SectorStockDeskItem> = HashMap::new();
    for (sid, items) in &per_sector_items {
        if !active_sector_set.contains(sid.as_str()) {
            continue;
        }
        for item in items {
            if item.highlight_tier != HighlightTier::PrimeValueVolume {
                continue;
            }
            prime_by_ticker
                .entry(item.ticker.clone())
                .and_modify(|existing| {
                    if !existing.is_primary_member && item.is_primary_member {
                        *existing = item.clone();
                    }
                })
                .or_insert_with(|| item.clone());
        }
    }

    let mut prime_value_volume_picks: Vec<SectorStockDeskItem> =
        prime_by_ticker.into_values().collect();
    prime_value_volume_picks.sort_by(|a, b| {
        b.value_volume_score
            .partial_cmp(&a.value_volume_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.bullish_heat
                    .partial_cmp(&a.bullish_heat)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.is_primary_member.cmp(&a.is_primary_member))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
    prime_value_volume_picks.retain(desk_item_eligible);
    prime_value_volume_picks.truncate(MAX_RECOMMENDATIONS);

    let sell_desk_alerts = build_sell_desk_alerts(input.playbooks);

    PromisingSectorDeskReport {
        generated_at: input.now.to_rfc3339(),
        kst_phase: kst_phase_label(input.phase).to_string(),
        regime: input.regime,
        dart_fresh: input.dart_fresh,
        entry_allowed,
        entry_block_reason_ko,
        top_sector_id,
        active_sector_id,
        sectors,
        active_sector_stocks,
        prime_value_volume_picks,
        sell_desk_alerts,
        read_only_notice_ko: SECTOR_DESK_READ_ONLY_NOTICE_KO.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Internal resolution & scoring helpers
// ---------------------------------------------------------------------------

struct ResolvedQuote {
    last_price: f64,
    prev_close: f64,
    change_pct: f64,
    volume: u64,
    avg_volume_20d: f64,
    volume_ratio_20d: f64,
    sma_20: f64,
    has_explicit_sma20: bool,
    raw_sma_20: Option<f64>,
    raw_swing_low_20d: Option<f64>,
    raw_swing_low_60d: Option<f64>,
    raw_low_52w: Option<f64>,
    sma20_gap_pct: f64,
    high_52w: f64,
    low_52w: f64,
    swing_low_20d: f64,
    swing_low_60d: f64,
    fifty_two_week_discount_pct: f64,
    range_pos_20d: f64,
    atr_14_pct: f64,
    has_valuation_history: bool,
    has_high_52w_anchor: bool,
}

fn opt_pos(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x > 0.0)
}

fn resolve_quote_metrics(m: &SectorQuoteSnapshot) -> ResolvedQuote {
    let p = m.last_price;
    let atr_14_pct = opt_pos(m.atr_14_pct)
        .or_else(|| opt_pos(m.atr_14).map(|a| a / p))
        .unwrap_or(DEFAULT_ATR_PCT)
        .clamp(MIN_ATR_PCT, MAX_ATR_PCT);

    let explicit_prev = opt_pos(m.prev_close);
    let explicit_chg = m.change_pct.filter(|c| c.is_finite());

    let (prev_close, change_pct) = match (explicit_prev, explicit_chg) {
        (Some(pc), Some(chg)) => (pc, chg),
        (Some(pc), None) => (pc, (p - pc) / pc * 100.0),
        (None, Some(chg)) => {
            let denom = 1.0 + chg / 100.0;
            let derived = if denom > 0.05 { p / denom } else { p };
            (derived, chg)
        }
        (None, None) => (p, 0.0),
    };

    let avg_volume_20d = opt_pos(m.avg_volume_20d).unwrap_or(0.0);
    let volume_ratio_20d = m
        .volume_ratio_20d
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or_else(|| {
            if avg_volume_20d > 0.0 {
                (m.volume as f64) / avg_volume_20d
            } else {
                0.0
            }
        });

    let raw_sma_20 = opt_pos(m.sma_20);
    let raw_high_20d = opt_pos(m.high_20d);
    let raw_swing_low_20d = opt_pos(m.swing_low_20d);
    let raw_swing_low_60d = opt_pos(m.swing_low_60d);
    let raw_high_52w = opt_pos(m.high_52w);
    let raw_low_52w = opt_pos(m.low_52w);

    let has_high_52w_anchor = raw_high_52w.is_some();
    let has_valuation_history = raw_high_52w.is_some()
        || raw_low_52w.is_some()
        || raw_sma_20.is_some()
        || raw_high_20d.is_some()
        || raw_swing_low_20d.is_some()
        || raw_swing_low_60d.is_some();

    let high_52w = raw_high_52w.map_or(p, |h| h.max(p));
    let low_52w = raw_low_52w
        .or(raw_swing_low_60d)
        .or(raw_swing_low_20d)
        .map_or(p, |l| l.min(p));
    let swing_low_20d = raw_swing_low_20d
        .or(raw_swing_low_60d)
        .or(raw_low_52w)
        .map_or(p, |l| l.min(p));
    let swing_low_60d = raw_swing_low_60d
        .or(raw_low_52w)
        .or(raw_swing_low_20d)
        .map_or(p, |l| l.min(p));

    let (sma_20, has_explicit_sma20) = match raw_sma_20 {
        Some(s) => (s, true),
        None => {
            let inferred = if let (Some(h20), Some(l20)) = (raw_high_20d, raw_swing_low_20d) {
                0.5 * (h20.max(p) + l20.min(p))
            } else if let Some(l20) = raw_swing_low_20d {
                let low_b = l20.min(p);
                let upper = raw_high_52w.map_or(f64::INFINITY, |h| h.max(p));
                (low_b * (1.0 + 1.5 * atr_14_pct)).min(upper)
            } else if let Some(l60) = raw_swing_low_60d {
                let low_b = l60.min(p);
                let upper = raw_high_52w.map_or(f64::INFINITY, |h| h.max(p));
                (low_b * (1.0 + 2.0 * atr_14_pct)).min(upper)
            } else {
                p
            };
            (inferred, false)
        }
    };

    let sma20_gap_pct = if sma_20 > 0.0 {
        (p - sma_20) / sma_20 * 100.0
    } else {
        0.0
    };

    let fifty_two_week_discount_pct = if high_52w > 0.0 {
        ((high_52w - p) / high_52w).clamp(0.0, 0.85) * 100.0
    } else {
        0.0
    };

    let range_pos_20d = if let (Some(h20), Some(l20)) = (raw_high_20d, raw_swing_low_20d) {
        let hi = h20.max(p);
        let lo = l20.min(p);
        if hi > lo {
            ((p - lo) / (hi - lo)).clamp(0.0, 1.0)
        } else {
            0.50
        }
    } else if let Some(h52) = raw_high_52w {
        let lo_ref = raw_swing_low_20d
            .or(raw_swing_low_60d)
            .or(raw_low_52w)
            .unwrap_or(p);
        let hi = h52.max(p);
        let lo = lo_ref.min(p);
        if hi > lo {
            ((p - lo) / (hi - lo)).clamp(0.0, 1.0)
        } else {
            0.50
        }
    } else {
        0.50
    };

    ResolvedQuote {
        last_price: p,
        prev_close,
        change_pct,
        volume: m.volume,
        avg_volume_20d,
        volume_ratio_20d,
        sma_20,
        has_explicit_sma20,
        raw_sma_20,
        raw_swing_low_20d,
        raw_swing_low_60d,
        raw_low_52w,
        sma20_gap_pct,
        high_52w,
        low_52w,
        swing_low_20d,
        swing_low_60d,
        fifty_two_week_discount_pct,
        range_pos_20d,
        atr_14_pct,
        has_valuation_history,
        has_high_52w_anchor,
    }
}

fn compute_volume_score(
    r_v: f64,
    change_pct: f64,
    volume: u64,
    avg_volume_20d: f64,
    c10_07_lit: bool,
) -> f64 {
    let base_v = if avg_volume_20d <= 0.0 && r_v <= 0.0 {
        if c10_07_lit {
            0.55
        } else if volume > 0 {
            0.35
        } else {
            0.0
        }
    } else if r_v <= 0.40 {
        0.0
    } else if r_v < 1.00 {
        0.45 * (r_v - 0.40) / 0.60
    } else if r_v < 1.20 {
        0.45 + 0.20 * (r_v - 1.00) / 0.20
    } else if r_v < 2.00 {
        0.65 + 0.35 * (r_v - 1.20) / 0.80
    } else {
        1.00
    };

    let flow_dampener = if change_pct >= -1.0 {
        1.00
    } else {
        (1.0 + (change_pct + 1.0) / 6.0).clamp(0.35, 1.00)
    };

    (base_v * flow_dampener).clamp(0.0, 1.0)
}

fn compute_undervaluation_score(rq: &ResolvedQuote) -> f64 {
    let overext_penalty = if rq.sma20_gap_pct > 8.0 || rq.change_pct > 9.0 {
        (0.20 + 0.05 * (rq.sma20_gap_pct - 8.0).max(0.0) + 0.03 * (rq.change_pct - 9.0).max(0.0))
            .clamp(0.20, 0.65)
    } else {
        0.0
    };

    if !rq.has_valuation_history {
        return (0.40 - overext_penalty).clamp(0.0, 1.0);
    }

    let u_52 = if !rq.has_high_52w_anchor {
        0.45
    } else {
        let d52 = (rq.fifty_two_week_discount_pct / 100.0).clamp(0.0, 0.85);
        if d52 <= 0.05 {
            d52
        } else if d52 < 0.15 {
            0.05 + 0.50 * (d52 - 0.05) / 0.10
        } else if d52 <= 0.40 {
            0.55 + 0.45 * (d52 - 0.15) / 0.25
        } else if d52 <= 0.55 {
            1.00
        } else {
            1.00 - 0.35 * ((d52 - 0.55) / 0.25).clamp(0.0, 1.0)
        }
    };

    let g20 = rq.sma20_gap_pct;
    let u_sma = if g20 < -6.0 {
        (1.0 + (g20 + 6.0) / 24.0).clamp(0.75, 1.00)
    } else if g20 <= 1.5 {
        1.00
    } else if g20 <= 6.0 {
        1.00 - 0.55 * (g20 - 1.5) / 4.5
    } else if g20 <= 8.0 {
        0.45 - 0.30 * (g20 - 6.0) / 2.0
    } else {
        (0.15 * (1.0 - (g20 - 8.0) / 4.0)).clamp(0.0, 0.15)
    };

    let p20 = rq.range_pos_20d;
    let u_rng = if p20 <= 0.45 {
        1.00 - 0.25 * (p20 / 0.45)
    } else {
        0.75 * (1.0 - (p20 - 0.45) / 0.55)
    };

    (0.50 * u_52 + 0.28 * u_sma + 0.22 * u_rng - overext_penalty).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn build_highlight_reason_ko(
    tier: HighlightTier,
    mine_verdict: &MineBlockVerdict,
    severe_overhang_block: bool,
    c10_10_overheat: bool,
    sma20_gap_pct: f64,
    change_pct: f64,
    volume_ratio_20d: f64,
    fifty_two_week_discount_pct: f64,
    bullish_heat: f64,
    lit_bullish_cells: &[String],
) -> String {
    match tier {
        HighlightTier::MineBlocked => {
            if let Some(ref reason) = mine_verdict.reason_ko {
                reason.clone()
            } else if severe_overhang_block {
                "대규모 오버행(C09-08) 및 복합 위험 셀 경보 — 매수 제외".to_string()
            } else {
                "지뢰 셀 차단 — 매수 제외".to_string()
            }
        }
        HighlightTier::PrimeValueVolume => format!(
            "거래량 {volume_ratio_20d:.1}x 활황 + 52주 고점 대비 -{fifty_two_week_discount_pct:.0}% 저평가 눌림 (이격 {sma20_gap_pct:+.1}%)"
        ),
        HighlightTier::SectorLeader => {
            if !lit_bullish_cells.is_empty() {
                format!(
                    "강세 셀({}) 점등 (열기 {bullish_heat:.2}) + 거래량 {volume_ratio_20d:.1}x",
                    lit_bullish_cells.join(", ")
                )
            } else {
                format!("섹터 주도 흐름 (거래량 {volume_ratio_20d:.1}x, 등락 {change_pct:+.1}%)")
            }
        }
        HighlightTier::WaitPullback => {
            if c10_10_overheat {
                "C10-10 단기과열 경보 — 눌림 확인 대기".to_string()
            } else if sma20_gap_pct > 6.0 || change_pct > 8.0 {
                format!("단기 이격 과열(SMA20 {sma20_gap_pct:+.1}%, 등락 {change_pct:+.1}%) — 추격 금지·눌림 대기")
            } else if change_pct < -3.5 {
                format!("단기 급락({change_pct:+.1}%) 투매 압력 — 바닥 확인 대기")
            } else {
                "거래량·촉매 임계치 미달 — 관망 대기".to_string()
            }
        }
    }
}

fn select_sector_constituents<'a>(
    sector_id: &str,
    universe: &'a [TickerMapEntry],
    heatmap: &Heatmap,
) -> Vec<(&'a TickerMapEntry, SectorMembership)> {
    let mut primary: Vec<&'a TickerMapEntry> = Vec::new();
    for entry in universe {
        if entry.sector_window == sector_id {
            primary.push(entry);
        }
    }

    let primary_count = primary.len();
    let needs_fallback = primary_count < 3;

    let mut out: Vec<(&'a TickerMapEntry, SectorMembership)> = primary
        .into_iter()
        .map(|e| (e, SectorMembership::Primary))
        .collect();

    for entry in universe {
        if entry.sector_window == sector_id {
            continue;
        }
        let matching_cells: Vec<&String> = entry
            .bullish_cells
            .iter()
            .filter(|c| c.starts_with(sector_id) && !MINE_CELLS.contains(&c.as_str()))
            .collect();
        if matching_cells.is_empty() {
            continue;
        }

        let has_lit_telemetry = matching_cells.iter().any(|c| {
            c.parse::<CellId>()
                .ok()
                .filter(|id| heatmap.pin_weight(*id).0 > 0.0)
                .and_then(|id| heatmap.cell(id))
                .is_some_and(|st| {
                    if needs_fallback {
                        st.attention_score > 0.0 && st.polarity >= 0.20
                    } else {
                        st.attention_score >= LIT_THRESHOLD && st.polarity >= 0.25
                    }
                })
        });

        if has_lit_telemetry {
            out.push((entry, SectorMembership::CatalystLinked));
        }
    }

    out
}

fn sort_sector_items(items: &mut [SectorStockDeskItem]) {
    items.sort_by(|a, b| {
        a.highlight_tier
            .cmp(&b.highlight_tier)
            .then_with(|| {
                b.value_volume_score
                    .partial_cmp(&a.value_volume_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                b.bullish_heat
                    .partial_cmp(&a.bullish_heat)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.is_primary_member.cmp(&a.is_primary_member))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
}

fn build_sector_thesis_ko(
    sector_id: &str,
    sector_name_ko: &str,
    prospect_score: f64,
    prime_count: usize,
    lit_bullish_cells: &[String],
    alerting_risk_cells: &[String],
    bias_1h: &str,
) -> String {
    let bull_str = if lit_bullish_cells.is_empty() {
        "강세 셀 대기".to_string()
    } else {
        format!(
            "강세 셀 {}",
            lit_bullish_cells
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let risk_str = if alerting_risk_cells.is_empty() {
        "특이 악재 없음".to_string()
    } else {
        format!(
            "경계 {}",
            alerting_risk_cells
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    format!(
        "{sector_id}({sector_name_ko}) 종합 {prospect_score:.1}점 · PRIME {prime_count}종목 · {bull_str} · 1H {bias_1h} · {risk_str}"
    )
}

fn build_sell_desk_alerts(playbooks: &[HoldingPlaybook]) -> Vec<DeskSellAlertItem> {
    let mut alerts: Vec<DeskSellAlertItem> = playbooks
        .iter()
        .filter(|pb| {
            pb.kind.eq_ignore_ascii_case("HOLDING")
                && matches!(
                    pb.action,
                    PlaybookAction::CutLossAlert
                        | PlaybookAction::RotateCandidate
                        | PlaybookAction::TrimProfit
                        | PlaybookAction::DefendWatch
                )
        })
        .map(|pb| {
            let reason_ko = pb
                .action_steps_ko
                .first()
                .cloned()
                .unwrap_or_else(|| pb.hourly_situation_impact_ko.clone());
            DeskSellAlertItem {
                ticker: normalize_ticker_code(&pb.ticker),
                name_ko: pb.name_ko.clone(),
                action: pb.action.as_str().to_string(),
                urgency: pb.urgency.as_str().to_string(),
                pnl_pct: pb.pnl_pct,
                stop_loss_ref: pb.stop_loss_ref,
                take_profit_1_ref: pb.take_profit_1_ref,
                alert_level: pb.alert_level.clone(),
                reason_ko,
            }
        })
        .collect();

    alerts.sort_by(|a, b| {
        urgency_rank(&b.urgency)
            .cmp(&urgency_rank(&a.urgency))
            .then_with(|| a.ticker.cmp(&b.ticker))
    });
    alerts
}

fn urgency_rank(u: &str) -> u8 {
    match u {
        "CRITICAL" => 4,
        "HIGH" => 3,
        "MEDIUM" => 2,
        "LOW" => 1,
        _ => 0,
    }
}

fn resolve_entry_gate(
    regime: MarketRegime,
    phase: KstMarketPhase,
    dart_fresh: bool,
) -> (bool, Option<String>) {
    if regime == MarketRegime::RiskOff {
        return (
            false,
            Some(
                "RISK_OFF(위험회피) 정세 — 신규 진입 검토 보류, 보유 리스크 축소 우선".to_string(),
            ),
        );
    }
    if !dart_fresh {
        return (
            false,
            Some(
                "Open DART 60초 미신선(Fail-Closed) — 공시 신선도 복구 전 신규 진입 보류"
                    .to_string(),
            ),
        );
    }
    if !phase.allows_pick_generation() {
        let msg = match phase {
            KstMarketPhase::PreOpen => "장 개시 전(07:45 이전 PRE_OPEN) — 장전 수급·공시 확인 대기",
            KstMarketPhase::Locked => "15:10 이후 신규 진입 잠금(LOCKED) — 당일 마감 점검 구간",
            KstMarketPhase::EodFlat => "15:20 당일 완결(EOD_FLAT) — 오버나잇 금지·현금화 우선",
            KstMarketPhase::Scored => "15:35 이후 장 마감 채점(SCORED) — 익일 장전 대기",
            KstMarketPhase::Active => "진입 게이트 통과",
        };
        return (false, Some(msg.to_string()));
    }
    (true, None)
}

fn kst_phase_label(phase: KstMarketPhase) -> &'static str {
    match phase {
        KstMarketPhase::PreOpen => "pre_open",
        KstMarketPhase::Active => "active",
        KstMarketPhase::Locked => "locked",
        KstMarketPhase::EodFlat => "eod_flat",
        KstMarketPhase::Scored => "scored",
    }
}

fn resolve_sector_universe(tickers: &[TickerMapEntry], catalog: &Catalog) -> Vec<TickerMapEntry> {
    if !tickers.is_empty() {
        return tickers.to_vec();
    }
    catalog
        .all_tickers()
        .iter()
        .map(|t| TickerMapEntry {
            ticker: t.ticker.clone(),
            name_ko: t.name_ko.clone(),
            kind: t.kind.clone(),
            sector_window: t.sector_window.clone(),
            bullish_cells: t.bullish_cells.clone(),
            risk_cells: t.risk_cells.clone(),
        })
        .collect()
}

fn merge_catalog_universe(tickers: &[TickerMapEntry], catalog: &Catalog) -> Vec<TickerMapEntry> {
    let mut out = tickers.to_vec();
    let mut seen: HashSet<String> = out
        .iter()
        .map(|t| normalize_ticker_code(&t.ticker))
        .collect();
    for t in catalog.all_tickers() {
        let norm = normalize_ticker_code(&t.ticker);
        if seen.insert(norm) {
            out.push(TickerMapEntry {
                ticker: t.ticker.clone(),
                name_ko: t.name_ko.clone(),
                kind: t.kind.clone(),
                sector_window: t.sector_window.clone(),
                bullish_cells: t.bullish_cells.clone(),
                risk_cells: t.risk_cells.clone(),
            });
        }
    }
    out
}

fn collect_held_tickers(holdings: &[WatchlistHolding]) -> HashSet<String> {
    holdings
        .iter()
        .filter(|h| h.active != 0 && h.kind.eq_ignore_ascii_case("HOLDING"))
        .map(|h| normalize_ticker_code(&h.ticker))
        .collect()
}

fn desk_item_eligible(item: &SectorStockDeskItem) -> bool {
    let security = if item.is_etf { "ETF" } else { "STOCK" };
    is_kospi_blue_chip_eligible(&StockEligibilityInput {
        ticker: &item.ticker,
        name_ko: &item.name_ko,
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

fn cell_is_active_bullish(heatmap: &Heatmap, cell: &str) -> bool {
    let Ok(id) = cell.parse::<CellId>() else {
        return false;
    };
    if heatmap.pin_weight(id).0 <= 0.0 {
        return false;
    }
    heatmap
        .cell(id)
        .is_some_and(|st| st.polarity >= 0.25 && st.attention_score > 0.0)
}

fn collect_lit_bullish_cells(heatmap: &Heatmap, cells: &[String]) -> Vec<String> {
    let mut pairs: Vec<(f64, String)> = cells
        .iter()
        .filter_map(|c| {
            let id = c.parse::<CellId>().ok()?;
            if heatmap.pin_weight(id).0 <= 0.0 {
                return None;
            }
            let st = heatmap.cell(id)?;
            (st.polarity >= 0.25 && st.attention_score > 0.0)
                .then(|| (st.attention_score, c.clone()))
        })
        .collect();
    pairs.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    pairs.into_iter().map(|(_, c)| c).collect()
}

fn max_bullish_heat(heatmap: &Heatmap, cells: &[String]) -> f64 {
    cells
        .iter()
        .filter_map(|c| {
            let id = c.parse::<CellId>().ok()?;
            if heatmap.pin_weight(id).0 <= 0.0 {
                return None;
            }
            let st = heatmap.cell(id)?;
            (st.polarity >= 0.25 && st.attention_score > 0.0).then_some(st.attention_score)
        })
        .fold(0.0_f64, f64::max)
}

fn collect_alerting_risk_cells(heatmap: &Heatmap, risk_cells: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for c in risk_cells {
        if MINE_CELLS.contains(&c.as_str()) {
            continue;
        }
        if risk_cell_alerting(heatmap, c) && !out.contains(c) {
            out.push(c.clone());
        }
    }
    out
}

fn cell_polarity_at_most(heatmap: &Heatmap, cell: &str, max_pol: f64) -> bool {
    let Ok(id) = cell.parse::<CellId>() else {
        return false;
    };
    heatmap
        .cell(id)
        .is_some_and(|st| st.polarity <= max_pol && st.attention_score >= LIT_THRESHOLD)
}

fn mine_cell_lit_single(heatmap: &Heatmap, cell: &str) -> bool {
    MINE_CELLS.contains(&cell) && mine_cells_lit(heatmap, &[cell.to_string()])
}

fn resolve_matched_cells(row: &RawItemSignalRow, catalog: &Catalog) -> Vec<String> {
    let mut parsed: Vec<String> = serde_json::from_str::<Vec<String>>(&row.cell_ids_json)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.parse::<CellId>().is_ok())
        .collect();
    if parsed.is_empty() {
        parsed = catalog.match_cells_for_text(&[], &row.title);
    }
    let mut deduped = Vec::with_capacity(parsed.len());
    for c in parsed {
        if !deduped.contains(&c) {
            deduped.push(c);
        }
    }
    deduped
}

fn resolve_direct_mentions(row: &RawItemSignalRow, universe: &[TickerMapEntry]) -> HashSet<String> {
    let mut out = HashSet::new();
    let hints: Vec<String> = serde_json::from_str(&row.ticker_hints_json).unwrap_or_default();
    for raw in hints {
        let norm = normalize_ticker_code(raw.trim());
        if !norm.is_empty() {
            out.insert(norm);
        }
    }
    if !out.is_empty() {
        return out;
    }

    // Fallback 1: longest company name match in title (e.g. "삼성전자우" before "삼성전자").
    let mut candidates: Vec<(&str, &str)> = universe
        .iter()
        .filter(|e| !e.name_ko.trim().is_empty())
        .map(|e| (e.name_ko.as_str(), e.ticker.as_str()))
        .collect();
    candidates.sort_by(|a, b| {
        b.0.chars()
            .count()
            .cmp(&a.0.chars().count())
            .then_with(|| a.1.cmp(b.1))
    });

    let mut masked = row.title.to_lowercase();
    for (name, ticker) in candidates {
        let needle = name.to_lowercase();
        let matched_span = if needle.is_ascii() {
            find_bounded_span(&masked, &needle)
        } else {
            masked
                .find(&needle)
                .map(|start| (start, start + needle.len()))
        };
        if let Some((start, end)) = matched_span {
            if !needle.is_ascii() && masked[end..].starts_with('우') {
                continue;
            }
            out.insert(normalize_ticker_code(ticker));
            let spaces = " ".repeat(end - start);
            masked.replace_range(start..end, &spaces);
        }
    }

    // Fallback 2: explicit 6-digit ticker code inside title.
    for entry in universe {
        let norm = normalize_ticker_code(&entry.ticker);
        if norm.len() == 6 && find_bounded_span(&masked, &norm).is_some() {
            out.insert(norm);
        }
    }

    out
}

fn find_bounded_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    while let Some(pos) = haystack[offset..].find(needle) {
        let start = offset + pos;
        let end = start + needle.len();
        let before_ok = haystack[..start]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        let after_ok = haystack[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return Some((start, end));
        }
        offset = start + haystack[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playbook::build_holding_playbook;
    use crate::situation::SectorShift;
    use cockpit_core::AttentionInputs;

    fn catalog_entries() -> Vec<TickerMapEntry> {
        Catalog::default_embedded()
            .all_tickers()
            .iter()
            .map(|t| TickerMapEntry {
                ticker: t.ticker.clone(),
                name_ko: t.name_ko.clone(),
                kind: t.kind.clone(),
                sector_window: t.sector_window.clone(),
                bullish_cells: t.bullish_cells.clone(),
                risk_cells: t.risk_cells.clone(),
            })
            .collect()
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

    fn make_mine_signal(
        hash: &str,
        title: &str,
        cells: &[&str],
        hints: &[&str],
        polarity: f64,
    ) -> RawItemSignalRow {
        RawItemSignalRow {
            item_hash: hash.to_string(),
            site_id: "c09_opendart_list".to_string(),
            category: "C09".to_string(),
            route_tier: "T0_OFFICIAL_REST".to_string(),
            title: title.to_string(),
            url: format!("https://dart.fss.or.kr/{hash}"),
            published_at: "2026-11-28T01:00:00Z".to_string(),
            cell_ids_json: serde_json::to_string(cells).unwrap(),
            ticker_hints_json: serde_json::to_string(hints).unwrap(),
            polarity,
            trust_weight: 1.0,
            quality_score: 95,
            quality_grade: "A".to_string(),
            cluster_u: 3,
            ingested_at: "2026-11-28T01:00:00Z".to_string(),
        }
    }

    fn now_utc() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-27T01:30:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn krx_tick_grid_matches_equity_and_etf_bands() {
        // Common equities: OpenAPI v1.2.31 7-band grid.
        assert_eq!(krx_tick_krw(1_999, false), 1);
        assert_eq!(krx_tick_krw(2_000, false), 5);
        assert_eq!(krx_tick_krw(4_995, false), 5);
        assert_eq!(krx_tick_krw(5_000, false), 10);
        assert_eq!(krx_tick_krw(19_990, false), 10);
        assert_eq!(krx_tick_krw(20_000, false), 50);
        assert_eq!(krx_tick_krw(49_950, false), 50);
        assert_eq!(krx_tick_krw(50_000, false), 100);
        assert_eq!(krx_tick_krw(199_900, false), 100);
        assert_eq!(krx_tick_krw(200_000, false), 500);
        assert_eq!(krx_tick_krw(499_500, false), 500);
        assert_eq!(krx_tick_krw(500_000, false), 1_000);
        assert_eq!(krx_tick_krw(1_250_000, false), 1_000);

        // ETFs: < 2,000 -> 1, >= 2,000 -> 5 across every higher tier.
        assert_eq!(krx_tick_krw(1_999, true), 1);
        assert_eq!(krx_tick_krw(2_000, true), 5);
        assert_eq!(krx_tick_krw(38_450, true), 5);
        assert_eq!(krx_tick_krw(450_005, true), 5);

        assert!(is_valid_krx_tick(72_100, false));
        assert!(!is_valid_krx_tick(72_050, false));
        assert!(is_valid_krx_tick(72_055, true));
        assert_eq!(round_krx_tick_down(499_999.0, false), 499_500);
        assert_eq!(round_krx_tick_up(499_501.0, false), 500_000);
        assert_eq!(round_krx_tick_up(499_501.0, true), 499_505);
    }

    #[test]
    fn downside_shield_enforces_3pct_cap_and_1_8_rr_across_all_catalog_symbols() {
        let entries = catalog_entries();
        assert_eq!(entries.len(), 69);

        let price_tiers = [
            500.0,
            1_500.0,
            2_000.0,
            4_995.0,
            5_000.0,
            19_990.0,
            20_000.0,
            49_950.0,
            50_000.0,
            100_500.0,
            199_900.0,
            200_000.0,
            445_000.0,
            499_500.0,
            500_000.0,
            900_000.0,
            1_350_000.0,
        ];
        let atrs = [0.012, 0.018, 0.025, 0.045, 0.12];
        let tiers = [
            HighlightTier::PrimeValueVolume,
            HighlightTier::SectorLeader,
            HighlightTier::WaitPullback,
            HighlightTier::MineBlocked,
        ];

        for entry in &entries {
            let is_etf = entry.kind == "ETF";
            for &price in &price_tiers {
                for &atr in &atrs {
                    for &tier in &tiers {
                        // Test normal regime and chasing-surge regime.
                        for &chasing in &[false, true] {
                            let sma20 = if chasing { price / 1.085 } else { price * 1.01 };
                            let prev = if chasing { price / 1.08 } else { price * 0.99 };
                            let snap = SectorQuoteSnapshot {
                                last_price: price,
                                prev_close: Some(prev),
                                change_pct: Some((price - prev) / prev * 100.0),
                                volume: 250_000,
                                avg_volume_20d: Some(150_000.0),
                                volume_ratio_20d: Some(1.67),
                                sma_20: Some(sma20),
                                high_20d: Some(price * 1.04),
                                swing_low_20d: Some(price * 0.985),
                                swing_low_60d: Some(price * 0.91),
                                high_52w: Some(price * 1.32),
                                low_52w: Some(price * 0.72),
                                atr_14: Some(price * atr),
                                atr_14_pct: Some(atr),
                            };
                            let plan = build_downside_shield_plan(&snap, is_etf, tier)
                                .expect("valid KRX price produces DownsideShieldPlan");

                            assert!(
                                is_valid_krx_tick(plan.safe_entry_price_krw, is_etf),
                                "{} entry {} invalid tick (etf={is_etf})",
                                entry.ticker,
                                plan.safe_entry_price_krw
                            );
                            assert!(is_valid_krx_tick(plan.support_price_krw, is_etf));
                            assert!(is_valid_krx_tick(plan.stop_loss_price_krw, is_etf));
                            assert!(is_valid_krx_tick(plan.target_price_krw, is_etf));
                            assert!(is_valid_krx_tick(plan.secondary_target_price_krw, is_etf));

                            assert!(
                                plan.stop_loss_price_krw < plan.safe_entry_price_krw,
                                "{} stop {} >= entry {}",
                                entry.ticker,
                                plan.stop_loss_price_krw,
                                plan.safe_entry_price_krw
                            );
                            assert!(
                                plan.target_price_krw > plan.safe_entry_price_krw
                                    && plan.secondary_target_price_krw > plan.target_price_krw
                            );
                            assert!(
                                plan.max_loss_pct > 0.0
                                    && plan.max_loss_pct <= DEFAULT_MAX_LOSS_CAP_PCT + 1e-12,
                                "{} price={price} atr={atr} etf={is_etf} max_loss_pct={} > 3.0!",
                                entry.ticker,
                                plan.max_loss_pct
                            );
                            assert!(
                                plan.risk_reward_ratio >= MIN_RISK_REWARD_RATIO - 1e-12,
                                "{} price={price} rr={} < 1.80!",
                                entry.ticker,
                                plan.risk_reward_ratio
                            );

                            if tier == HighlightTier::MineBlocked {
                                assert!(plan.entry_blocked);
                                assert_eq!(plan.suggested_qty_for_100k_risk, 0);
                                assert_eq!(plan.sample_1m.max_shares, 0);
                            } else {
                                assert!(!plan.entry_blocked);
                                assert!(plan.sample_1m.max_loss_krw <= 30_000);
                            }

                            if chasing {
                                assert!(plan.is_chase_capped);
                                assert!((plan.safe_entry_price_krw as f64) < price);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn coordinator_six_field_ohlcv_and_graceful_fallback_scoring() {
        let entries = catalog_entries();
        let sam = entries.iter().find(|e| e.ticker == "005930").unwrap();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-01", 5, 3, 2, 0.72);
        let clear = MineBlockVerdict {
            ticker: "005930".to_string(),
            blocked: false,
            triggered_cells: vec![],
            is_direct_company_mention: false,
            is_untagged_market_mine: false,
            reason_ko: None,
        };

        // 1. Minimal price-only snapshot degrades cleanly without panicking.
        let minimal = SectorQuoteSnapshot::price_only(72_000.0);
        let min_item = evaluate_stock_value_volume_and_shield(
            sam,
            Some(&minimal),
            &hm,
            SectorMembership::Primary,
            false,
            &clear,
            false,
        );
        assert_eq!(min_item.highlight_tier, HighlightTier::SectorLeader);
        let min_shield = min_item.downside_shield.unwrap();
        assert!(min_shield.max_loss_pct <= 3.0 && min_shield.risk_reward_ratio >= 1.80);

        // 2. Coordinator's 6-field OHLCV (avg_volume_20d, low_52w, high_52w, swing_low_20d, swing_low_60d, atr_14)
        // without sma_20/high_20d still classifies PrimeValueVolume cleanly!
        let six_field = SectorQuoteSnapshot {
            last_price: 72_000.0,
            prev_close: Some(70_500.0),
            change_pct: None,
            volume: 2_700_000,
            avg_volume_20d: Some(1_500_000.0),
            volume_ratio_20d: None,
            sma_20: None,
            high_20d: None,
            swing_low_20d: Some(70_200.0),
            swing_low_60d: Some(66_000.0),
            high_52w: Some(96_000.0),
            low_52w: Some(62_000.0),
            atr_14: Some(1_800.0),
            atr_14_pct: None,
        };
        let prime_item = evaluate_stock_value_volume_and_shield(
            sam,
            Some(&six_field),
            &hm,
            SectorMembership::Primary,
            false,
            &clear,
            false,
        );
        assert_eq!(prime_item.highlight_tier, HighlightTier::PrimeValueVolume);
        assert!(prime_item.volume_ratio_20d >= 1.79);
        assert!(prime_item.undervaluation_score >= 0.58);
        assert!(prime_item.value_volume_score >= 0.64);
        let shield = prime_item.downside_shield.as_ref().unwrap();
        assert!(shield.max_loss_pct <= 3.0 && shield.risk_reward_ratio >= 1.80);
        assert!(shield.sample_500k.max_shares > 0);
        assert!(shield.sample_500k.max_loss_krw <= 15_000);

        // 3. Overextended +8.5% above SMA20 forces WaitPullback & anti-chase entry cap.
        let chaser = SectorQuoteSnapshot {
            last_price: 108_500.0,
            prev_close: Some(100_000.0),
            change_pct: Some(8.5),
            volume: 5_000_000,
            avg_volume_20d: Some(1_900_000.0),
            volume_ratio_20d: Some(2.63),
            sma_20: Some(100_000.0),
            high_20d: Some(109_000.0),
            swing_low_20d: Some(95_000.0),
            swing_low_60d: Some(89_000.0),
            high_52w: Some(110_000.0),
            low_52w: Some(80_000.0),
            atr_14: Some(3_400.0),
            atr_14_pct: Some(0.032),
        };
        let wait_item = evaluate_stock_value_volume_and_shield(
            sam,
            Some(&chaser),
            &hm,
            SectorMembership::Primary,
            false,
            &clear,
            false,
        );
        assert_eq!(wait_item.highlight_tier, HighlightTier::WaitPullback);
        let wait_shield = wait_item.downside_shield.unwrap();
        assert!(wait_shield.is_chase_capped);
        assert!(wait_shield.safe_entry_price_krw < 108_500);
        assert!(wait_shield.max_loss_pct <= 3.0 && wait_shield.risk_reward_ratio >= 1.80);
    }

    #[test]
    fn promising_sector_ranks_c03_top_and_handles_c09_c01_catalyst_links() {
        let entries = catalog_entries();
        let mut hm = Heatmap::new();
        // Strong AI/Semiconductor (C03) heat & C09-02 earnings/contract tailwind.
        upd(&mut hm, "C03-01", 5, 3, 3, 0.80);
        upd(&mut hm, "C03-02", 5, 3, 2, 0.85);
        upd(&mut hm, "C03-07", 4, 2, 2, 0.70);
        upd(&mut hm, "C09-02", 2, 1, 1, 0.60);
        upd(&mut hm, "C01-03", 2, 1, 1, 0.45);

        let mut quotes = HashMap::new();
        quotes.insert(
            "005930".to_string(),
            SectorQuoteSnapshot {
                last_price: 72_000.0,
                prev_close: Some(70_500.0),
                change_pct: Some(2.13),
                volume: 27_000_000,
                avg_volume_20d: Some(15_000_000.0),
                volume_ratio_20d: Some(1.80),
                sma_20: Some(72_500.0),
                high_20d: Some(75_000.0),
                swing_low_20d: Some(70_200.0),
                swing_low_60d: Some(66_000.0),
                high_52w: Some(96_000.0),
                low_52w: Some(62_000.0),
                atr_14: Some(1_800.0),
                atr_14_pct: Some(0.025),
            },
        );
        quotes.insert(
            "000660".to_string(),
            SectorQuoteSnapshot {
                last_price: 186_000.0,
                prev_close: Some(182_000.0),
                change_pct: Some(2.20),
                volume: 4_800_000,
                avg_volume_20d: Some(3_000_000.0),
                volume_ratio_20d: Some(1.60),
                sma_20: Some(187_000.0),
                high_20d: Some(194_000.0),
                swing_low_20d: Some(181_000.0),
                swing_low_60d: Some(168_000.0),
                high_52w: Some(245_000.0),
                low_52w: Some(150_000.0),
                atr_14: Some(5_200.0),
                atr_14_pct: Some(0.028),
            },
        );

        let situation = HourlySituationReport {
            checked_at: now_utc().to_rfc3339(),
            kst_hour_bucket: "20261127-10".to_string(),
            regime: MarketRegime::RiskOn,
            prev_regime: Some(MarketRegime::Neutral),
            regime_changed: true,
            lit_cells_count: 4,
            avg_quality_score: 85.0,
            newly_lit: vec![],
            cooled_cells: vec![],
            polarity_flipped: vec![],
            sector_shifts: vec![
                SectorShift {
                    category: "C03".to_string(),
                    avg_score: 0.78,
                    delta_score: 0.35,
                    bias: "BULLISH".to_string(),
                },
                // Bearish surge on C01 must depress shift_1h_component < 0.50!
                SectorShift {
                    category: "C01".to_string(),
                    avg_score: 0.65,
                    delta_score: 0.50,
                    bias: "BEARISH".to_string(),
                },
            ],
            holding_alerts_ko: vec![],
            top_evidence: vec![],
            summary_ko: String::new(),
            snapshot_cells: vec![],
        };

        let holdings = vec![WatchlistHolding {
            id: 1,
            ticker: "009540".to_string(),
            name_ko: "HD한국조선해양".to_string(),
            kind: "HOLDING".to_string(),
            quantity: Some(5),
            avg_price: Some(210_000.0),
            risk_cells: "[\"C02-01\"]".to_string(),
            alert_level: "WARN".to_string(),
            last_alert_at: None,
            last_alert_cell: None,
            replace_hint_ticker: None,
            replace_hint_reason: None,
            active: 1,
            notes: None,
            registered_at: "2026-11-27T00:00:00Z".to_string(),
            updated_at: "2026-11-27T00:00:00Z".to_string(),
        }];
        let pb = build_holding_playbook(
            1,
            "009540",
            "HD한국조선해양",
            "HOLDING",
            Some(210_000.0),
            Some(201_000.0),
            Some(5),
            Some(-4.3),
            &hm,
            &["C02-01".to_string()],
            &[],
            MarketRegime::RiskOn,
            None,
            vec![],
            None,
        );

        let report_c03 = evaluate_promising_sector_desk(&SectorDeskInput {
            heatmap: &hm,
            tickers: &entries,
            quotes: &quotes,
            signals: &[],
            holdings: &holdings,
            playbooks: std::slice::from_ref(&pb),
            situation: Some(&situation),
            recommended_picks: &[],
            regime: MarketRegime::RiskOn,
            phase: KstMarketPhase::Active,
            gate_mode: GateMode::Shadow,
            dart_fresh: true,
            selected_sector_override: None,
            now: now_utc(),
        });

        assert_eq!(report_c03.sectors.len(), 9);
        assert_eq!(report_c03.top_sector_id, "C03");
        assert_eq!(report_c03.active_sector_id, "C03");
        assert!(report_c03.entry_allowed);
        assert_eq!(
            report_c03.read_only_notice_ko,
            SECTOR_DESK_READ_ONLY_NOTICE_KO
        );
        assert!(report_c03
            .prime_value_volume_picks
            .iter()
            .any(|p| p.ticker == "005930"));
        assert!(report_c03
            .prime_value_volume_picks
            .iter()
            .any(|p| p.ticker == "000660"));
        assert_eq!(report_c03.sell_desk_alerts.len(), 1);
        assert_eq!(report_c03.sell_desk_alerts[0].ticker, "009540");

        let c01 = report_c03
            .sectors
            .iter()
            .find(|s| s.sector_id == "C01")
            .unwrap();
        assert!(
            c01.shift_1h_component < 0.50,
            "bearish macro surge must not boost shift_1h: {}",
            c01.shift_1h_component
        );
        assert!(c01.catalyst_linked_count > 0);

        // Switching center desk to C09 (0 Primary tickers) must resolve CatalystLinked equities!
        let report_c09 = evaluate_promising_sector_desk(&SectorDeskInput {
            heatmap: &hm,
            tickers: &entries,
            quotes: &quotes,
            signals: &[],
            holdings: &holdings,
            playbooks: std::slice::from_ref(&pb),
            situation: Some(&situation),
            recommended_picks: &[],
            regime: MarketRegime::RiskOn,
            phase: KstMarketPhase::Active,
            gate_mode: GateMode::Shadow,
            dart_fresh: true,
            selected_sector_override: Some("C09"),
            now: now_utc(),
        });
        assert_eq!(report_c09.top_sector_id, "C03");
        assert_eq!(report_c09.active_sector_id, "C09");
        assert!(!report_c09.active_sector_stocks.is_empty());
        assert!(report_c09
            .active_sector_stocks
            .iter()
            .all(|s| s.membership == SectorMembership::CatalystLinked));

        // Switching center desk to C01 includes the KOSPI primary name and catalyst-linked names.
        let report_c01 = evaluate_promising_sector_desk(&SectorDeskInput {
            heatmap: &hm,
            tickers: &entries,
            quotes: &quotes,
            signals: &[],
            holdings: &holdings,
            playbooks: std::slice::from_ref(&pb),
            situation: Some(&situation),
            recommended_picks: &[],
            regime: MarketRegime::RiskOn,
            phase: KstMarketPhase::Active,
            gate_mode: GateMode::Shadow,
            dart_fresh: true,
            selected_sector_override: Some("C01"),
            now: now_utc(),
        });
        assert_eq!(report_c01.active_sector_id, "C01");
        assert!(report_c01
            .active_sector_stocks
            .iter()
            .any(|s| s.ticker == "015760" && s.membership == SectorMembership::Primary));
        assert!(report_c01
            .active_sector_stocks
            .iter()
            .any(|s| s.membership == SectorMembership::CatalystLinked));
    }

    #[test]
    fn per_ticker_mine_isolation_never_blocks_peer_equities() {
        let entries = catalog_entries();
        let mut hm = Heatmap::new();
        // Global heatmap shows C09-06 lit from one company's CB disclosure.
        upd(&mut hm, "C09-06", 5, 2, 2, -0.85);
        upd(&mut hm, "C06-04", 4, 2, 2, 0.70);

        // Only 003670 (포스코퓨처엠) has a company-tagged C09-06 signal!
        let signals = vec![make_mine_signal(
            "mine-003670",
            "포스코퓨처엠 대규모 전환사채 발행 결정",
            &["C09-06"],
            &["003670"],
            -0.85,
        )];

        assert!(is_ticker_mine_blocked_for_buy(
            "003670", &signals, &hm, &entries
        ));
        // Peer C06 equity (006400 삼성SDI) and C03 equity (005930 삼성전자) remain clear.
        assert!(!is_ticker_mine_blocked_for_buy(
            "006400", &signals, &hm, &entries
        ));
        assert!(!is_ticker_mine_blocked_for_buy(
            "005930", &signals, &hm, &entries
        ));

        let mut quotes = HashMap::new();
        quotes.insert(
            "003670".to_string(),
            SectorQuoteSnapshot {
                last_price: 150_000.0,
                prev_close: Some(152_000.0),
                change_pct: Some(-1.32),
                volume: 900_000,
                avg_volume_20d: Some(300_000.0),
                volume_ratio_20d: Some(3.0),
                high_52w: Some(240_000.0),
                swing_low_20d: Some(146_000.0),
                atr_14: Some(4_500.0),
                ..SectorQuoteSnapshot::default()
            },
        );
        quotes.insert(
            "006400".to_string(),
            SectorQuoteSnapshot {
                last_price: 140_000.0,
                prev_close: Some(136_000.0),
                change_pct: Some(2.94),
                volume: 800_000,
                avg_volume_20d: Some(450_000.0),
                volume_ratio_20d: Some(1.78),
                sma_20: Some(141_000.0),
                high_20d: Some(148_000.0),
                swing_low_20d: Some(135_000.0),
                high_52w: Some(200_000.0),
                atr_14: Some(3_800.0),
                ..SectorQuoteSnapshot::default()
            },
        );

        let report = evaluate_promising_sector_desk(&SectorDeskInput {
            heatmap: &hm,
            tickers: &entries,
            quotes: &quotes,
            signals: &signals,
            holdings: &[],
            playbooks: &[],
            situation: None,
            recommended_picks: &[],
            regime: MarketRegime::Caution,
            phase: KstMarketPhase::Active,
            gate_mode: GateMode::Shadow,
            dart_fresh: true,
            selected_sector_override: Some("C06"),
            now: now_utc(),
        });

        let posco = report
            .active_sector_stocks
            .iter()
            .find(|s| s.ticker == "003670")
            .unwrap();
        let ecopro = report
            .active_sector_stocks
            .iter()
            .find(|s| s.ticker == "006400")
            .unwrap();

        assert_eq!(posco.highlight_tier, HighlightTier::MineBlocked);
        assert_eq!(
            posco
                .downside_shield
                .as_ref()
                .unwrap()
                .suggested_qty_for_100k_risk,
            0
        );
        assert_eq!(ecopro.highlight_tier, HighlightTier::PrimeValueVolume);
        assert!(
            ecopro
                .downside_shield
                .as_ref()
                .unwrap()
                .suggested_qty_for_100k_risk
                > 0
        );
    }

    #[test]
    fn untagged_or_heatmap_only_mine_blocks_watching_equities_without_blocking_etfs() {
        let entries = catalog_entries();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-07", 5, 3, 2, -0.90);

        // Heatmap-only C09-07 blocks every catalog equity that watches the mine cells.
        assert!(is_ticker_mine_blocked_for_buy("005930", &[], &hm, &entries));
        assert!(Catalog::default_embedded()
            .lookup_ticker("091160")
            .is_none());

        // "삼성전자우" must not poison the common share once a tagged signal exists.
        let pref_signal = vec![make_mine_signal(
            "mine-pref",
            "삼성전자우 우선주 상장폐지·관리종목 지정 우려 공시",
            &["C09-07"],
            &[],
            -0.90,
        )];
        assert!(!is_ticker_mine_blocked_for_buy(
            "005930",
            &pref_signal,
            &hm,
            &entries
        ));
        assert!(!is_ticker_mine_blocked_for_buy(
            "005935",
            &pref_signal,
            &hm,
            &entries
        ));
    }

    #[test]
    fn non_catalog_smallcap_kind_disclosure_does_not_block_catalog_equities() {
        let entries = catalog_entries();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 2, -0.85);
        upd(&mut hm, "C09-07", 5, 2, 2, -0.85);

        let signals = vec![
            make_mine_signal(
                "kind-smallcap-cb",
                "코스닥 소형주 전환사채 발행 결정",
                &["C09-06"],
                &[],
                -1.0,
            ),
            make_mine_signal(
                "kind-smallcap-halt",
                "주권매매거래정지",
                &["C09-07"],
                &[],
                -1.0,
            ),
            make_mine_signal(
                "kind-neutral-notice",
                "기타시장안내(정리매매 보류 관련)",
                &["C09-07"],
                &[],
                0.0,
            ),
            make_mine_signal(
                "dart-tagged-003670",
                "포스코퓨처엠 대규모 전환사채 발행 결정",
                &["C09-06"],
                &["003670"],
                -0.85,
            ),
        ];

        assert!(!is_ticker_mine_blocked_for_buy(
            "005930", &signals, &hm, &entries
        ));
        assert!(!is_ticker_mine_blocked_for_buy(
            "000660", &signals, &hm, &entries
        ));
        assert!(is_ticker_mine_blocked_for_buy(
            "003670", &signals, &hm, &entries
        ));

        // Routine neutral (0.0) C09-07 notice alone with neutral heatmap polarity must not block 005930.
        let mut neutral_hm = Heatmap::new();
        upd(&mut neutral_hm, "C09-07", 4, 2, 2, 0.0);
        let neutral_signals = vec![make_mine_signal(
            "kind-neutral-only",
            "기타시장안내(정리매매 보류 관련)",
            &["C09-07"],
            &[],
            0.0,
        )];
        assert!(!is_ticker_mine_blocked_for_buy(
            "005930",
            &neutral_signals,
            &neutral_hm,
            &entries
        ));
    }
}
