//! Real-time breaking-news stock selector & JARVIS command briefing engine (Wave 6C).
//!
//! Translates incoming quality-gated [`RawItemSignalRow`] / [`RawItem`] news flashes,
//! the 100-cell [`Heatmap`], 41-ticker catalog mappings, live KRX prices/ATR%,
//! active [`WatchlistHolding`] rows, and KST phase/DART guards into:
//!
//! 1. [`BreakingFlashVerdict`] — per-flash urgency, one-line Korean staff verdict,
//!    up to 3 [`FlashStockSelection`] `"BUY_CANDIDATE"` entries (with reference
//!    entry / take-profit / stop-loss guides), and up to 3 `"SELL_HELD"` /
//!    `"AVOID_ENTRY"` entries (prioritizing currently held stocks and dilution/audit
//!    mines `C09-06`/`C09-07`/`C09-08`).
//! 2. [`JarvisCommandBriefing`] — top-level executive briefing summarizing world
//!    macro/sector regime, top buy directive, urgent held-stock sell/risk alerts,
//!    and the mandatory read-only notice.
//!
//! **Zero order surface**: 100% read-only advisory output — reference prices and
//! alerts only; actual execution stays strictly with the user in Toss/WTS.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use cockpit_core::catalog::{normalize_ticker_code, Catalog};
use cockpit_core::db::RawItem;
use cockpit_core::dedup::normalize_domain;
use cockpit_core::{CellId, Heatmap, RawItemSignalRow, RichRecommendedPick, WatchlistHolding};
use serde::{Deserialize, Serialize};

use crate::playbook::{HoldingPlaybook, PlaybookAction};
use crate::recommender::{
    mine_cells_lit, risk_cell_alerting, round_price, RecommendedPickDraft, TickerMapEntry,
};
use crate::situation::{MarketRegime, LIT_THRESHOLD};
use crate::timeline::KST_OFFSET_SEC;

/// Fixed read-only advisory notice on every JARVIS command briefing.
pub const JARVIS_READ_ONLY_NOTICE_KO: &str =
    "시장 브리핑 · 최종 주문은 토스 수동 주문창에서 직접 확인 후 전송됩니다.";

/// Maximum number of breaking flashes retained per evaluation.
pub const MAX_BREAKING_FLASHES: usize = 20;

/// Maximum number of breaking flashes pushed on 4Hz `cockpit:tick` payloads.
pub const TICK_BREAKING_FLASHES_LIMIT: usize = 8;

/// Default 14-day ATR fallback ratio (2.5%).
const DEFAULT_ATR_PCT: f64 = 0.025;

/// Minimum bullish/bearish polarity threshold for flash directional selection.
const FLASH_POLARITY_THRESHOLD: f64 = 0.20;

/// Macro/cost-shock cells that threaten held positions even when a flash carries
/// positive polarity elsewhere (e.g. FX spike, VIX surge, geopolitics, tariffs, oil).
const MACRO_SHOCK_CELLS: [&str; 5] = ["C01-03", "C01-08", "C02-01", "C02-04", "C04-04"];

/// Disclosure mine & block-deal cells (`C09-06` dilution/CB, `C09-07` audit, `C09-08` overhang).
const MINE_DISCLOSURE_CELLS: [&str; 3] = ["C09-06", "C09-07", "C09-08"];

/// System-risk cells that escalate urgency when strongly negative.
const SYSTEM_RISK_CELLS: [&str; 3] = ["C01-08", "C02-01", "C04-04"];

/// Per-ticker selection derived from a breaking-news flash (read-only guidance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlashStockSelection {
    /// 6-digit normalized KRX ticker code.
    pub ticker: String,
    /// Korean display name.
    pub name_ko: String,
    /// `"BUY_CANDIDATE"` | `"SELL_HELD"` | `"AVOID_ENTRY"`.
    pub action: String,
    /// `true` when the flash explicitly tagged or named this ticker.
    pub is_direct_mention: bool,
    /// `true` when the user actively holds this ticker (`kind == "HOLDING"`).
    pub is_held: bool,
    /// `true` when a mine/overhang cell (`C09-06`/`C09-07`/`C09-08`) is implicated.
    pub is_mine: bool,
    /// Current reference price when available and positive.
    pub current_price: Option<f64>,
    /// Reference entry price guide (`BUY_CANDIDATE` only).
    pub entry_guide: Option<f64>,
    /// Reference take-profit guide (`BUY_CANDIDATE` only).
    pub take_profit_guide: Option<f64>,
    /// Reference stop-loss guide (display-only).
    pub stop_loss_guide: Option<f64>,
    /// Concise Korean rationale for selecting this ticker.
    pub reason_ko: String,
    /// Heatmap cell ids connecting this flash to the ticker.
    pub matched_cells: Vec<String>,
}

/// Real-time breaking-news flash with JARVIS buy/sell stock screening.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BreakingFlashVerdict {
    /// Stable item hash id (`raw_item_signals.item_hash`).
    pub flash_id: String,
    /// Published timestamp (RFC3339 or source timestamp).
    pub published_at: String,
    /// Connector `site_id`.
    pub site_id: String,
    /// Source domain (from `RawItem.domain` or normalized URL).
    pub source_domain: String,
    /// Connector category (`C01`..`C10`).
    pub category: String,
    /// Flash headline title.
    pub title: String,
    /// Primary source URL.
    pub url: String,
    /// Estimated polarity in `[-1.0, 1.0]`.
    pub polarity: f64,
    /// Signal quality grade (`"A"` | `"B"` | `"C"`).
    pub quality_grade: String,
    /// Signal quality score in `[0.0, 100.0]`.
    pub quality_score: f64,
    /// Heatmap cells matched to this flash.
    pub matched_cells: Vec<String>,
    /// `"CRITICAL"` | `"HIGH"` | `"MEDIUM"`.
    pub urgency: String,
    /// Concise Korean one-line JARVIS staff verdict for this flash.
    pub jarvis_verdict_ko: String,
    /// Top 0..=3 bullish buy candidates (`action = "BUY_CANDIDATE"`).
    pub buy_candidates: Vec<FlashStockSelection>,
    /// Top 0..=3 sell/avoid candidates (`"SELL_HELD"` or `"AVOID_ENTRY"`).
    pub sell_avoid_candidates: Vec<FlashStockSelection>,
}

/// Top-level JARVIS executive command briefing (100% read-only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JarvisCommandBriefing {
    /// ISO-8601 UTC generation timestamp.
    pub generated_at: String,
    /// Current KST market phase (`"pre_open"` | `"active"` | `"locked"` | `"eod_flat"` | `"scored"`).
    pub kst_phase: String,
    /// Current quote source mode (`"LIVE_TOSS"` | `"PUBLIC_KRX"` | `"SHADOW"`).
    pub market_data_mode: String,
    /// Current market regime (`"RISK_ON"` | `"NEUTRAL"` | `"CAUTION"` | `"RISK_OFF"`).
    pub regime: String,
    /// Korean macro/sector headline explaining what is driving the market right now.
    pub world_headline_ko: String,
    /// Korean actionable buy guidance or explicit hold reason (`RiskOff` / DART / time lock).
    pub buy_directive_ko: String,
    /// Korean held-stock sell/risk directive (or calm observation status).
    pub sell_directive_ko: String,
    /// Top buy candidate ticker when entry is permitted; `None` when blocked/unavailable.
    pub top_buy_ticker: Option<String>,
    /// Held tickers carrying urgent sell/trim/rotate/EOD alerts.
    pub urgent_sell_tickers: Vec<String>,
    /// Number of active breaking flashes summarized.
    pub active_flash_count: usize,
    /// Mandatory read-only advisory disclaimer.
    pub read_only_notice_ko: String,
}

/// Borrowed runtime snapshot fed into the breaking-news & JARVIS engine.
#[derive(Debug, Clone)]
pub struct BreakingEngineInput<'a> {
    /// Recent quality-scored signal rows from DB.
    pub signals: &'a [RawItemSignalRow],
    /// Joined `RawItem` records keyed by `id` (`item_hash`).
    pub raw_items_by_id: &'a HashMap<String, RawItem>,
    /// Fallback domain lookup keyed by `site_id` (from connector specs).
    pub site_domains: &'a HashMap<String, String>,
    /// 41-ticker universe metadata.
    pub tickers: &'a [TickerMapEntry],
    /// Live 100-cell heatmap state.
    pub heatmap: &'a Heatmap,
    /// Reference prices per ticker.
    pub prices: &'a HashMap<String, f64>,
    /// 14-day ATR ratios per ticker.
    pub atr_pcts: &'a HashMap<String, f64>,
    /// Active watchlist & holding rows.
    pub holdings: &'a [WatchlistHolding],
    /// Current market regime.
    pub regime: MarketRegime,
    /// KST phase name (`"pre_open"`, `"active"`, `"locked"`, `"eod_flat"`, `"scored"`).
    pub kst_phase: &'a str,
    /// `true` inside the 15:15..15:20 KST EOD clearance alert window (`15:18 EOD`).
    pub eod_alert_window: bool,
    /// Current quote source mode (`"LIVE_TOSS"`, `"PUBLIC_KRX"`, `"SHADOW"`).
    pub market_data_mode: &'a str,
    /// `true` when Open DART / KIND freshness gate allows new entries.
    pub dart_fresh: bool,
    /// Persisted today's recommended picks.
    pub recommended_picks: &'a [RichRecommendedPick],
    /// Optional in-memory recommended pick drafts (useful in unit tests).
    pub pick_drafts: &'a [RecommendedPickDraft],
    /// Computed holding playbooks.
    pub playbooks: &'a [HoldingPlaybook],
    /// Evaluation UTC timestamp.
    pub now: DateTime<Utc>,
}

/// Combined helper computing breaking-news verdicts first, then the JARVIS briefing.
pub fn evaluate_breaking_and_jarvis(
    input: &BreakingEngineInput<'_>,
) -> (JarvisCommandBriefing, Vec<BreakingFlashVerdict>) {
    let flashes = evaluate_breaking_flashes(input);
    let briefing = build_jarvis_command_briefing(input, &flashes);
    (briefing, flashes)
}

/// Evaluates recent breaking-news signals into up to [`MAX_BREAKING_FLASHES`]
/// actionable [`BreakingFlashVerdict`] items.
pub fn evaluate_breaking_flashes(input: &BreakingEngineInput<'_>) -> Vec<BreakingFlashVerdict> {
    let catalog = Catalog::default_embedded();
    let universe = build_candidate_universe(input.tickers, input.holdings);
    let held_map = build_held_map(input.holdings);
    let playbook_sl_map = build_playbook_stop_loss_map(input.playbooks);
    let mine_state = MineState::from_signals(input.signals, &catalog, &universe);
    let recommended_set: HashSet<String> = input
        .recommended_picks
        .iter()
        .filter(|p| p.mine_cells_clear != 0)
        .map(|p| normalize_ticker_code(&p.ticker))
        .chain(
            input
                .pick_drafts
                .iter()
                .filter(|d| d.mine_cells_clear)
                .map(|d| normalize_ticker_code(&d.ticker)),
        )
        .collect();

    let mut filtered: Vec<(&RawItemSignalRow, i64)> = input
        .signals
        .iter()
        .filter(|row| is_flash_eligible(row))
        .map(|row| {
            let ts = parse_timestamp_ms(&row.published_at)
                .or_else(|| parse_timestamp_ms(&row.ingested_at))
                .unwrap_or(i64::MIN);
            (row, ts)
        })
        .collect();

    filtered.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.ingested_at.cmp(&a.0.ingested_at))
            .then_with(|| b.0.quality_score.cmp(&a.0.quality_score))
            .then_with(|| a.0.item_hash.cmp(&b.0.item_hash))
    });

    let mut seen_hashes: HashSet<&str> = HashSet::new();
    let mut seen_titles: HashSet<(&str, &str)> = HashSet::new();
    let mut verdicts = Vec::with_capacity(MAX_BREAKING_FLASHES);

    for (row, _) in filtered {
        if !seen_hashes.insert(row.item_hash.as_str()) {
            continue;
        }
        if !seen_titles.insert((row.site_id.as_str(), row.title.as_str())) {
            continue;
        }
        let verdict = evaluate_single_flash(
            row,
            input,
            &catalog,
            &universe,
            &held_map,
            &playbook_sl_map,
            &mine_state,
            &recommended_set,
        );
        verdicts.push(verdict);
        if verdicts.len() >= MAX_BREAKING_FLASHES {
            break;
        }
    }

    verdicts
}

/// Builds the top-level [`JarvisCommandBriefing`] from current regime, holdings,
/// recommended picks, and evaluated breaking flashes.
pub fn build_jarvis_command_briefing(
    input: &BreakingEngineInput<'_>,
    flashes: &[BreakingFlashVerdict],
) -> JarvisCommandBriefing {
    let catalog = Catalog::default_embedded();
    let universe = build_candidate_universe(input.tickers, input.holdings);
    let held_map = build_held_map(input.holdings);
    let mine_state = MineState::from_signals(input.signals, &catalog, &universe);
    let entry_by_ticker: HashMap<&str, &TickerMapEntry> =
        universe.iter().map(|e| (e.ticker.as_str(), e)).collect();

    let (urgent_sell_tickers, sell_directive_ko) =
        build_sell_directive(input, flashes, &held_map, &entry_by_ticker);
    let urgent_sell_set: HashSet<&str> = urgent_sell_tickers.iter().map(String::as_str).collect();

    let (top_buy_ticker, buy_directive_ko) = build_buy_directive(
        input,
        flashes,
        &urgent_sell_set,
        &entry_by_ticker,
        &mine_state,
    );

    let world_headline_ko = build_world_headline(input, flashes);

    JarvisCommandBriefing {
        generated_at: input.now.to_rfc3339(),
        kst_phase: input.kst_phase.to_string(),
        market_data_mode: input.market_data_mode.to_string(),
        regime: input.regime.as_str().to_string(),
        world_headline_ko,
        buy_directive_ko,
        sell_directive_ko,
        top_buy_ticker,
        urgent_sell_tickers,
        active_flash_count: flashes.len(),
        read_only_notice_ko: JARVIS_READ_ONLY_NOTICE_KO.to_string(),
    }
}

fn is_flash_eligible(row: &RawItemSignalRow) -> bool {
    if row.quality_grade == "REJECT" {
        return false;
    }
    matches!(row.quality_grade.as_str(), "A" | "B")
        || row.polarity.abs() >= FLASH_POLARITY_THRESHOLD
}

#[allow(clippy::too_many_arguments)]
fn evaluate_single_flash(
    row: &RawItemSignalRow,
    input: &BreakingEngineInput<'_>,
    catalog: &Catalog,
    universe: &[TickerMapEntry],
    held_map: &HashMap<String, &WatchlistHolding>,
    playbook_sl_map: &HashMap<String, f64>,
    mine_state: &MineState,
    recommended_set: &HashSet<String>,
) -> BreakingFlashVerdict {
    let raw = input.raw_items_by_id.get(&row.item_hash);
    let url = non_empty(&row.url)
        .or_else(|| raw.and_then(|r| non_empty(&r.url)))
        .unwrap_or_default();
    let published_at = non_empty(&row.published_at)
        .or_else(|| raw.and_then(|r| non_empty(&r.published_at)))
        .or_else(|| non_empty(&row.ingested_at))
        .unwrap_or_default();
    let category = non_empty(&row.category)
        .or_else(|| raw.and_then(|r| non_empty(&r.category)))
        .unwrap_or_default();
    let source_domain = raw
        .and_then(|r| non_empty(&r.domain))
        .or_else(|| normalize_domain(&url))
        .or_else(|| {
            input
                .site_domains
                .get(&row.site_id)
                .and_then(|s| non_empty(s))
        })
        .unwrap_or_else(|| row.site_id.clone());

    let matched_cells = resolve_matched_cells(row, catalog);
    let direct_mentions = resolve_direct_mentions(row, universe);
    let polarity = row.polarity.clamp(-1.0, 1.0);
    let quality_score = row.quality_score.clamp(0, 100) as f64;
    let has_mine_cell = matched_cells
        .iter()
        .any(|c| matches!(c.as_str(), "C09-06" | "C09-07"));
    let has_overhang_cell = matched_cells.iter().any(|c| c == "C09-08");

    let mut buy_candidates = Vec::new();
    let mut sell_avoid_candidates = Vec::new();

    if polarity <= -FLASH_POLARITY_THRESHOLD || (has_mine_cell && polarity <= 0.0) {
        sell_avoid_candidates = select_bearish_candidates(
            input,
            catalog,
            universe,
            held_map,
            playbook_sl_map,
            mine_state,
            &matched_cells,
            &direct_mentions,
            polarity,
        );
    } else if polarity >= FLASH_POLARITY_THRESHOLD && !has_mine_cell {
        buy_candidates = select_bullish_candidates(
            input,
            catalog,
            universe,
            held_map,
            mine_state,
            recommended_set,
            &matched_cells,
            &direct_mentions,
        );
        let buy_tickers: HashSet<&str> = buy_candidates.iter().map(|c| c.ticker.as_str()).collect();
        sell_avoid_candidates = select_macro_shock_holding_warnings(
            input,
            catalog,
            universe,
            held_map,
            playbook_sl_map,
            &matched_cells,
            &direct_mentions,
            &buy_tickers,
        );
    }

    let has_mine_candidate = sell_avoid_candidates.iter().any(|c| c.is_mine);
    let has_sell_held = sell_avoid_candidates
        .iter()
        .any(|c| c.action == "SELL_HELD");
    let has_system_risk = matched_cells
        .iter()
        .any(|c| SYSTEM_RISK_CELLS.contains(&c.as_str()))
        && polarity <= -0.50;

    let urgency = if has_mine_candidate
        || ((has_mine_cell || has_overhang_cell) && polarity <= -FLASH_POLARITY_THRESHOLD)
        || has_sell_held
        || has_system_risk
        || (row.quality_grade == "A" && polarity.abs() >= 0.75 && !direct_mentions.is_empty())
    {
        "CRITICAL"
    } else if row.quality_grade == "A"
        || polarity.abs() >= 0.50
        || !direct_mentions.is_empty()
        || (!buy_candidates.is_empty() && polarity >= 0.35)
        || (!sell_avoid_candidates.is_empty() && polarity <= -0.35)
    {
        "HIGH"
    } else {
        "MEDIUM"
    }
    .to_string();

    let jarvis_verdict_ko = build_flash_verdict_ko(
        row,
        input,
        catalog,
        &matched_cells,
        polarity,
        &urgency,
        &buy_candidates,
        &sell_avoid_candidates,
    );

    BreakingFlashVerdict {
        flash_id: row.item_hash.clone(),
        published_at,
        site_id: row.site_id.clone(),
        source_domain,
        category,
        title: row.title.clone(),
        url,
        polarity,
        quality_grade: row.quality_grade.clone(),
        quality_score,
        matched_cells,
        urgency,
        jarvis_verdict_ko,
        buy_candidates,
        sell_avoid_candidates,
    }
}

#[allow(clippy::too_many_arguments)]
fn select_bullish_candidates(
    input: &BreakingEngineInput<'_>,
    catalog: &Catalog,
    universe: &[TickerMapEntry],
    held_map: &HashMap<String, &WatchlistHolding>,
    mine_state: &MineState,
    recommended_set: &HashSet<String>,
    matched_cells: &[String],
    direct_mentions: &HashSet<String>,
) -> Vec<FlashStockSelection> {
    struct ScoredBuy {
        score: f64,
        is_direct: bool,
        selection: FlashStockSelection,
    }

    let mut ranked: Vec<ScoredBuy> = Vec::new();
    for entry in universe {
        if mine_state.is_ticker_mine_blocked(entry, input.heatmap) {
            continue;
        }

        let is_direct = direct_mentions.contains(&entry.ticker);
        let effective_cells = effective_cells_for_ticker(matched_cells, direct_mentions, is_direct);
        let bull_overlap: Vec<String> = effective_cells
            .iter()
            .filter(|c| entry.bullish_cells.contains(c))
            .cloned()
            .collect();

        if !is_direct && bull_overlap.is_empty() {
            continue;
        }

        let risk_only_overlap = effective_cells
            .iter()
            .filter(|c| entry.risk_cells.contains(c) && !entry.bullish_cells.contains(c))
            .count();

        let heat = live_bullish_heat(input.heatmap, &entry.bullish_cells);
        let mut score = 0.0;
        if is_direct {
            score += 100.0;
        }
        score += (bull_overlap.len() as f64) * 10.0;
        score += heat * 4.0;
        if recommended_set.contains(&entry.ticker) {
            score += 3.0;
        }
        if entry.kind == "EQUITY" {
            score += 0.5;
        }
        if !is_direct && risk_only_overlap >= bull_overlap.len() {
            score -= (risk_only_overlap as f64) * 2.0;
        }

        let sel_cells = if !bull_overlap.is_empty() {
            bull_overlap
        } else {
            matched_cells.to_vec()
        };
        let is_held = held_map.contains_key(&entry.ticker);
        let current_price = valid_price(input.prices.get(&entry.ticker).copied());
        let (entry_guide, take_profit_guide, stop_loss_guide) = compute_buy_guides(
            current_price,
            valid_atr(input.atr_pcts.get(&entry.ticker).copied()),
        );

        let cell_desc = format_cell_names(catalog, &sel_cells, 2);
        let reason_ko = if is_direct {
            if bull_overlap_non_empty(&sel_cells) {
                format!("속보 직접 언급 + {cell_desc} 수혜 연동")
            } else {
                "속보 직접 언급 핵심 수혜주".to_string()
            }
        } else {
            format!("{cell_desc} 강세 파급 수혜")
        };

        ranked.push(ScoredBuy {
            score,
            is_direct,
            selection: FlashStockSelection {
                ticker: entry.ticker.clone(),
                name_ko: entry.name_ko.clone(),
                action: "BUY_CANDIDATE".to_string(),
                is_direct_mention: is_direct,
                is_held,
                is_mine: false,
                current_price,
                entry_guide,
                take_profit_guide,
                stop_loss_guide,
                reason_ko,
                matched_cells: sel_cells,
            },
        });
    }

    ranked.sort_by(|a, b| {
        b.is_direct
            .cmp(&a.is_direct)
            .then_with(|| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.selection.ticker.cmp(&b.selection.ticker))
    });

    ranked.into_iter().take(2).map(|s| s.selection).collect()
}

fn bull_overlap_non_empty(cells: &[String]) -> bool {
    !cells.is_empty()
}

#[allow(clippy::too_many_arguments)]
fn select_macro_shock_holding_warnings(
    input: &BreakingEngineInput<'_>,
    catalog: &Catalog,
    universe: &[TickerMapEntry],
    held_map: &HashMap<String, &WatchlistHolding>,
    playbook_sl_map: &HashMap<String, f64>,
    matched_cells: &[String],
    direct_mentions: &HashSet<String>,
    excluded_tickers: &HashSet<&str>,
) -> Vec<FlashStockSelection> {
    let shock_cells: Vec<String> = matched_cells
        .iter()
        .filter(|c| MACRO_SHOCK_CELLS.contains(&c.as_str()))
        .cloned()
        .collect();
    if shock_cells.is_empty() {
        return Vec::new();
    }

    let mut warnings: Vec<(usize, FlashStockSelection)> = Vec::new();
    for entry in universe {
        if excluded_tickers.contains(entry.ticker.as_str()) {
            continue;
        }
        let Some(holding) = held_map.get(&entry.ticker) else {
            continue;
        };
        let overlap: Vec<String> = shock_cells
            .iter()
            .filter(|c| entry.risk_cells.contains(c) && !entry.bullish_cells.contains(c))
            .cloned()
            .collect();
        if overlap.is_empty() {
            continue;
        }
        let is_direct = direct_mentions.contains(&entry.ticker);
        let current_price = valid_price(input.prices.get(&entry.ticker).copied());
        let stop_loss_guide = compute_defensive_stop_loss(
            &entry.ticker,
            true,
            Some(*holding),
            current_price,
            valid_atr(input.atr_pcts.get(&entry.ticker).copied()),
            playbook_sl_map,
        );
        let cell_desc = format_cell_names(catalog, &overlap, 2);
        warnings.push((
            overlap.len(),
            FlashStockSelection {
                ticker: entry.ticker.clone(),
                name_ko: entry.name_ko.clone(),
                action: "SELL_HELD".to_string(),
                is_direct_mention: is_direct,
                is_held: true,
                is_mine: false,
                current_price,
                entry_guide: None,
                take_profit_guide: None,
                stop_loss_guide,
                reason_ko: format!("보유종목 거시/비용 충격 위험 셀({cell_desc}) 연동 경보"),
                matched_cells: overlap,
            },
        ));
    }

    warnings.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.ticker.cmp(&b.1.ticker)));
    warnings.into_iter().take(3).map(|(_, s)| s).collect()
}

#[allow(clippy::too_many_arguments)]
fn select_bearish_candidates(
    input: &BreakingEngineInput<'_>,
    catalog: &Catalog,
    universe: &[TickerMapEntry],
    held_map: &HashMap<String, &WatchlistHolding>,
    playbook_sl_map: &HashMap<String, f64>,
    mine_state: &MineState,
    matched_cells: &[String],
    direct_mentions: &HashSet<String>,
    polarity: f64,
) -> Vec<FlashStockSelection> {
    struct ScoredBear {
        direct_and_held: bool,
        is_direct: bool,
        is_held: bool,
        is_mine: bool,
        score: f64,
        selection: FlashStockSelection,
    }

    let mut ranked: Vec<ScoredBear> = Vec::new();
    for entry in universe {
        let is_direct = direct_mentions.contains(&entry.ticker);
        let is_held = held_map.contains_key(&entry.ticker);
        let effective_cells = effective_cells_for_ticker(matched_cells, direct_mentions, is_direct);

        let risk_overlap: Vec<String> = effective_cells
            .iter()
            .filter(|c| entry.risk_cells.contains(c))
            .cloned()
            .collect();
        let bull_overlap: Vec<String> = effective_cells
            .iter()
            .filter(|c| entry.bullish_cells.contains(c) && !entry.risk_cells.contains(c))
            .cloned()
            .collect();

        if !is_direct && risk_overlap.is_empty() && bull_overlap.is_empty() {
            continue;
        }

        let mut sel_cells = risk_overlap.clone();
        for c in &bull_overlap {
            if !sel_cells.contains(c) {
                sel_cells.push(c.clone());
            }
        }
        if sel_cells.is_empty() {
            sel_cells = matched_cells.to_vec();
        }

        let is_mine = sel_cells
            .iter()
            .any(|c| MINE_DISCLOSURE_CELLS.contains(&c.as_str()))
            || mine_state.is_ticker_mine_blocked(entry, input.heatmap);

        let action = if is_held { "SELL_HELD" } else { "AVOID_ENTRY" }.to_string();

        let current_price = valid_price(input.prices.get(&entry.ticker).copied());
        let holding_ref = held_map.get(&entry.ticker).copied();
        let stop_loss_guide = compute_defensive_stop_loss(
            &entry.ticker,
            is_held,
            holding_ref,
            current_price,
            valid_atr(input.atr_pcts.get(&entry.ticker).copied()),
            playbook_sl_map,
        );

        let risk_heat = live_risk_heat(input.heatmap, &entry.risk_cells);
        let mut score = (risk_overlap.len() as f64) * 12.0
            + (bull_overlap.len() as f64) * 8.0
            + risk_heat * 5.0
            + polarity.abs() * 2.0;
        if entry.kind == "EQUITY" {
            score += 0.5;
        }

        let cell_desc = format_cell_names(catalog, &sel_cells, 2);
        let reason_ko = if is_mine && is_held {
            format!("보유종목 {cell_desc} 지뢰/오버행 경보 — 즉시 매도·비중 축소 검토")
        } else if is_mine {
            format!("{cell_desc} 지뢰/희석 경보 — 신규 진입 금지")
        } else if is_held {
            format!("보유종목 악재/위험 셀({cell_desc}) 노출 — 손절·방어 점검")
        } else {
            format!("{cell_desc} 악재 영향권 — 추격 매수 회피")
        };

        ranked.push(ScoredBear {
            direct_and_held: is_direct && is_held,
            is_direct,
            is_held,
            is_mine,
            score,
            selection: FlashStockSelection {
                ticker: entry.ticker.clone(),
                name_ko: entry.name_ko.clone(),
                action,
                is_direct_mention: is_direct,
                is_held,
                is_mine,
                current_price,
                entry_guide: None,
                take_profit_guide: None,
                stop_loss_guide,
                reason_ko,
                matched_cells: sel_cells,
            },
        });
    }

    ranked.sort_by(|a, b| {
        b.direct_and_held
            .cmp(&a.direct_and_held)
            .then_with(|| b.is_direct.cmp(&a.is_direct))
            .then_with(|| b.is_held.cmp(&a.is_held))
            .then_with(|| b.is_mine.cmp(&a.is_mine))
            .then_with(|| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.selection.ticker.cmp(&b.selection.ticker))
    });

    ranked.into_iter().take(2).map(|s| s.selection).collect()
}

fn build_sell_directive(
    input: &BreakingEngineInput<'_>,
    flashes: &[BreakingFlashVerdict],
    held_map: &HashMap<String, &WatchlistHolding>,
    entry_by_ticker: &HashMap<&str, &TickerMapEntry>,
) -> (Vec<String>, String) {
    let mut order: Vec<String> = Vec::new();
    let mut reasons: HashMap<String, Vec<String>> = HashMap::new();

    let mut push_reason = |ticker: &str, name_ko: &str, reason: String| {
        if !reasons.contains_key(ticker) {
            order.push(ticker.to_string());
        }
        let label = format!("{name_ko}({ticker})");
        let list = reasons.entry(ticker.to_string()).or_default();
        if !list.contains(&reason) {
            list.push(reason);
        }
        let _ = label;
    };

    for flash in flashes {
        for sel in &flash.sell_avoid_candidates {
            if sel.action != "SELL_HELD" {
                continue;
            }
            let detail = if sel.is_mine {
                format!("속보 지뢰 경보({})", sel.matched_cells.join(", "))
            } else {
                format!(
                    "속보 SELL_HELD({})",
                    if sel.matched_cells.is_empty() {
                        flash.category.clone()
                    } else {
                        sel.matched_cells.join(", ")
                    }
                )
            };
            push_reason(&sel.ticker, &sel.name_ko, detail);
        }
    }

    for pb in input.playbooks {
        if pb.kind != "HOLDING" {
            continue;
        }
        let norm = normalize_ticker_code(&pb.ticker);
        let tag = match pb.action {
            PlaybookAction::CutLossAlert => Some("CUT_LOSS_ALERT"),
            PlaybookAction::TrimProfit => Some("TRIM_PROFIT"),
            PlaybookAction::RotateCandidate => Some("ROTATE_CANDIDATE"),
            PlaybookAction::Hold | PlaybookAction::DefendWatch => None,
        };
        if let Some(action_tag) = tag {
            let detail = if !pb.risk_cells_alerting.is_empty() {
                format!(
                    "{action_tag}(위험 셀 {})",
                    pb.risk_cells_alerting.join(", ")
                )
            } else if let Some(pnl) = pb.pnl_pct {
                format!("{action_tag}(손익 {pnl:+.1}%)")
            } else {
                action_tag.to_string()
            };
            push_reason(&norm, &pb.name_ko, detail);
        }
    }

    if input.eod_alert_window {
        let mut held_tickers: Vec<&String> = held_map.keys().collect();
        held_tickers.sort();
        for ticker in held_tickers {
            if let Some(h) = held_map.get(ticker.as_str()) {
                let name = entry_by_ticker
                    .get(ticker.as_str())
                    .map(|e| e.name_ko.as_str())
                    .unwrap_or(h.name_ko.as_str());
                push_reason(ticker, name, "15:18 EOD 장 마감 현금화 검토".to_string());
            }
        }
    }

    if order.is_empty() {
        return (
            Vec::new(),
            "보유종목 긴급 매도 경보 없음 — 유지 관찰".to_string(),
        );
    }

    let mut snippets: Vec<String> = Vec::with_capacity(order.len());
    for ticker in &order {
        let name = held_map
            .get(ticker.as_str())
            .map(|h| h.name_ko.as_str())
            .or_else(|| {
                entry_by_ticker
                    .get(ticker.as_str())
                    .map(|e| e.name_ko.as_str())
            })
            .unwrap_or(ticker.as_str());
        let joined = reasons
            .get(ticker)
            .map(|r| r.join(" + "))
            .unwrap_or_default();
        snippets.push(format!("{name}({ticker}): {joined}"));
    }

    let directive = format!(
        "긴급 매도·방어 검토 {}종목 — {}",
        order.len(),
        snippets.join(" / ")
    );
    (order, directive)
}

fn build_buy_directive(
    input: &BreakingEngineInput<'_>,
    flashes: &[BreakingFlashVerdict],
    urgent_sell_set: &HashSet<&str>,
    entry_by_ticker: &HashMap<&str, &TickerMapEntry>,
    mine_state: &MineState,
) -> (Option<String>, String) {
    if input.regime == MarketRegime::RiskOff {
        return (
            None,
            "RISK_OFF(위험회피) 정세 — 신규 매수 전면 보류, 현금 비중 확대 및 방어 우선"
                .to_string(),
        );
    }
    if !input.dart_fresh {
        return (
            None,
            "DART 60초 미신선(Fail-Closed) — 신규 매수 보류, 공시 신선도 복구 대기".to_string(),
        );
    }
    if input.kst_phase != "active" {
        let msg = match input.kst_phase {
            "locked" => "15:10 이후 신규 추천 잠금(LOCKED) — 신규 매수 보류, 보유 포지션 마감 점검",
            "eod_flat" => "15:10 이후·15:20 당일 완결(EOD_FLAT) — 신규 매수 보류, 당일 현금화 우선",
            "scored" => "15:35 이후 장 마감 채점(SCORED) — 당일 신규 매수 종료, 전진 채점 확인",
            "pre_open" => "07:45 장 개시 전(PRE_OPEN) — 신규 매수 대기, 장전 수급·공시 확인 우선",
            _ => "비활성 장 시간대 — 신규 매수 보류",
        };
        return (None, msg.to_string());
    }

    // 1. Prefer persisted today's top BUY/ROTATE pick (not mine-lit or urgent-sell).
    let mut sorted_picks: Vec<&RichRecommendedPick> = input
        .recommended_picks
        .iter()
        .filter(|p| {
            p.mine_cells_clear != 0
                && matches!(p.verdict.as_str(), "BUY" | "ROTATE")
                && !urgent_sell_set.contains(normalize_ticker_code(&p.ticker).as_str())
        })
        .collect();
    sorted_picks.sort_by_key(|p| p.rank);
    if let Some(pick) = sorted_picks.first() {
        let ticker = normalize_ticker_code(&pick.ticker);
        let price = valid_price(input.prices.get(&ticker).copied()).or(pick.reference_price_low);
        let entry = pick.reference_price_low.or(price.map(round_price));
        let line = format_buy_line(
            &ticker,
            &pick.company_name,
            price,
            entry,
            pick.take_profit_guide,
            pick.stop_loss_guide,
            &pick.evidence_cells,
        );
        return (Some(ticker), line);
    }

    // 2. Fallback to in-memory RecommendedPickDrafts.
    let mut sorted_drafts: Vec<&RecommendedPickDraft> = input
        .pick_drafts
        .iter()
        .filter(|d| {
            d.mine_cells_clear
                && d.gate_ok
                && !urgent_sell_set.contains(normalize_ticker_code(&d.ticker).as_str())
        })
        .collect();
    sorted_drafts.sort_by_key(|d| d.rank_no);
    if let Some(draft) = sorted_drafts.first() {
        let ticker = normalize_ticker_code(&draft.ticker);
        let price =
            valid_price(input.prices.get(&ticker).copied()).unwrap_or(draft.entry_price_guide);
        let line = format_buy_line(
            &ticker,
            &draft.name_ko,
            Some(price),
            Some(draft.entry_price_guide),
            Some(draft.take_profit_guide),
            Some(draft.stop_loss_guide),
            &draft.trace_cells.join(","),
        );
        return (Some(ticker), line);
    }

    // 3. Fallback to highest-priority breaking flash BUY_CANDIDATE.
    for flash in flashes {
        for cand in &flash.buy_candidates {
            if urgent_sell_set.contains(cand.ticker.as_str()) {
                continue;
            }
            if let Some(entry) = entry_by_ticker.get(cand.ticker.as_str()) {
                if mine_state.is_ticker_mine_blocked(entry, input.heatmap) {
                    continue;
                }
            }
            let line = format_buy_line(
                &cand.ticker,
                &cand.name_ko,
                cand.current_price,
                cand.entry_guide,
                cand.take_profit_guide,
                cand.stop_loss_guide,
                &cand.matched_cells.join(","),
            );
            return (Some(cand.ticker.clone()), line);
        }
    }

    (
        None,
        "게이트·품질 조건을 통과한 신규 매수 후보 없음 — 관망 유지".to_string(),
    )
}

fn format_buy_line(
    ticker: &str,
    name_ko: &str,
    current_price: Option<f64>,
    entry_guide: Option<f64>,
    tp_guide: Option<f64>,
    sl_guide: Option<f64>,
    cells: &str,
) -> String {
    let price_ko = match (current_price, entry_guide) {
        (Some(cur), Some(ent)) => format!("현재가 {:.0}원 / 참고 진입가 {:.0}원", cur, ent),
        (Some(cur), None) => format!("현재가 {:.0}원", cur),
        (None, Some(ent)) => format!("참고 진입가 {:.0}원", ent),
        (None, None) => "KRX 시세 수신 대기".to_string(),
    };
    let targets_ko = match (tp_guide, sl_guide) {
        (Some(tp), Some(sl)) => format!(" (목표 {:.0}원 / 손절 {:.0}원)", tp, sl),
        _ => String::new(),
    };
    let cell_suffix = if cells.trim().is_empty() {
        String::new()
    } else {
        format!(" [근거: {cells}]")
    };
    format!("최우선 매수 후보 {name_ko}({ticker}) — {price_ko}{targets_ko}{cell_suffix}")
}

fn build_world_headline(
    input: &BreakingEngineInput<'_>,
    flashes: &[BreakingFlashVerdict],
) -> String {
    let regime_ko = match input.regime {
        MarketRegime::RiskOn => "RISK_ON(위험선호)",
        MarketRegime::Neutral => "NEUTRAL(중립)",
        MarketRegime::Caution => "CAUTION(경계)",
        MarketRegime::RiskOff => "RISK_OFF(위험회피)",
    };

    #[derive(Default)]
    struct WindowSummary {
        lit_count: usize,
        max_att: f64,
        pol_sum: f64,
    }

    let mut by_window: HashMap<u8, WindowSummary> = HashMap::new();
    for id in CellId::all() {
        if id.row() == 10 {
            continue;
        }
        if input.heatmap.pin_weight(id).0 <= 0.0 {
            continue;
        }
        let Some(state) = input.heatmap.cell(id) else {
            continue;
        };
        if state.attention_score < LIT_THRESHOLD {
            continue;
        }
        let entry = by_window.entry(id.row()).or_default();
        entry.lit_count += 1;
        entry.max_att = entry.max_att.max(state.attention_score);
        entry.pol_sum += state.polarity;
    }

    let mut windows: Vec<(u8, f64, f64)> = by_window
        .into_iter()
        .map(|(row, ws)| (row, ws.max_att, ws.pol_sum / ws.lit_count as f64))
        .collect();
    windows.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });

    let sector_text = if windows.is_empty() {
        if let Some(top) = flashes.first() {
            format!(
                "주요 속보 {}건 — '{}'",
                flashes.len(),
                truncate_chars(&top.title, 28)
            )
        } else {
            "외곽 거시·섹터 특이 점등 없음".to_string()
        }
    } else {
        let parts: Vec<String> = windows
            .iter()
            .take(3)
            .map(|(row, _, avg_pol)| {
                let bias = if *avg_pol >= 0.20 {
                    "강세"
                } else if *avg_pol <= -0.20 {
                    "약세·경계"
                } else {
                    "중립"
                };
                format!("C{row:02}({}) {bias}", window_label_ko(*row))
            })
            .collect();
        format!("점등 축: {}", parts.join(", "))
    };

    format!(
        "정세 {regime_ko} | {sector_text} | 활성 속보 {}건",
        flashes.len()
    )
}

#[allow(clippy::too_many_arguments)]
fn build_flash_verdict_ko(
    row: &RawItemSignalRow,
    input: &BreakingEngineInput<'_>,
    catalog: &Catalog,
    matched_cells: &[String],
    polarity: f64,
    urgency: &str,
    buy_candidates: &[FlashStockSelection],
    sell_avoid_candidates: &[FlashStockSelection],
) -> String {
    let cell_desc = format_cell_names(catalog, matched_cells, 2);
    let title_short = truncate_chars(&row.title, 24);
    let buy_names: Vec<String> = buy_candidates
        .iter()
        .map(|c| format!("{}({})", c.name_ko, c.ticker))
        .collect();
    let sell_names: Vec<String> = sell_avoid_candidates
        .iter()
        .map(|c| {
            let tag = if c.action == "SELL_HELD" {
                "매도검토"
            } else {
                "진입회피"
            };
            format!("{}[{}]", c.name_ko, tag)
        })
        .collect();

    if !sell_names.is_empty() && buy_names.is_empty() {
        format!(
            "[{urgency}] {cell_desc} 악재({polarity:+.2}) — {} ('{title_short}')",
            sell_names.join(", ")
        )
    } else if !buy_names.is_empty() && !sell_names.is_empty() {
        let hold_tag = if input.regime == MarketRegime::RiskOff
            || !input.dart_fresh
            || input.kst_phase != "active"
        {
            " (정세/게이트 보류)"
        } else {
            ""
        };
        format!(
            "[{urgency}] {cell_desc} 명암 교차 — 수혜: {}{hold_tag} / 경계: {}",
            buy_names.join(", "),
            sell_names.join(", ")
        )
    } else if !buy_names.is_empty() {
        let hold_tag = if input.regime == MarketRegime::RiskOff
            || !input.dart_fresh
            || input.kst_phase != "active"
        {
            " (신규 매수 보류 구간)"
        } else {
            ""
        };
        format!(
            "[{urgency}] {cell_desc} 호재({polarity:+.2}) — BUY_CANDIDATE {}{hold_tag} ('{title_short}')",
            buy_names.join(", ")
        )
    } else {
        format!("[{urgency}] {cell_desc} 모니터링({polarity:+.2}) — '{title_short}'")
    }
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

    // Fallback: match exact catalog/holding company names in title, longest names first
    // so e.g. "삼성전자우" claims its span before "삼성전자" and "LS ELECTRIC" before "LS".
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
            find_ascii_word_span(&masked, &needle)
        } else {
            masked
                .find(&needle)
                .map(|start| (start, start + needle.len()))
        };
        if let Some((start, end)) = matched_span {
            if !needle.is_ascii() && masked[end..].starts_with('우') {
                continue;
            }
            out.insert(ticker.to_string());
            let spaces = " ".repeat(end - start);
            masked.replace_range(start..end, &spaces);
        }
    }
    out
}

fn find_ascii_word_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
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

fn build_candidate_universe(
    tickers: &[TickerMapEntry],
    holdings: &[WatchlistHolding],
) -> Vec<TickerMapEntry> {
    let mut out = tickers.to_vec();
    let mut known: HashSet<String> = out.iter().map(|t| t.ticker.clone()).collect();
    for h in holdings {
        if h.active == 0 {
            continue;
        }
        let code = normalize_ticker_code(&h.ticker);
        if code.is_empty() || !known.insert(code.clone()) {
            continue;
        }
        let risk_cells: Vec<String> = serde_json::from_str(&h.risk_cells).unwrap_or_default();
        out.push(TickerMapEntry {
            ticker: code,
            name_ko: h.name_ko.clone(),
            kind: h.kind.clone(),
            sector_window: String::new(),
            bullish_cells: Vec::new(),
            risk_cells,
        });
    }
    out
}

fn build_held_map(holdings: &[WatchlistHolding]) -> HashMap<String, &WatchlistHolding> {
    let mut map = HashMap::new();
    for h in holdings {
        if h.active != 0 && h.kind.eq_ignore_ascii_case("HOLDING") {
            let norm = normalize_ticker_code(&h.ticker);
            map.entry(norm).or_insert(h);
        }
    }
    map
}

fn build_playbook_stop_loss_map(playbooks: &[HoldingPlaybook]) -> HashMap<String, f64> {
    let mut map = HashMap::new();
    for pb in playbooks {
        if pb.kind == "HOLDING" {
            if let Some(sl) = pb.stop_loss_ref.filter(|v| v.is_finite() && *v > 0.0) {
                map.insert(normalize_ticker_code(&pb.ticker), sl);
            }
        }
    }
    map
}

/// Per-ticker & synthetic-heatmap mine-cell (`C09-06` / `C09-07`) tracker so one company's
/// dilution disclosure or non-catalog small-cap notice does not blindly block unrelated equities,
/// while synthetic heatmap-only mine alerts still protect equities watching those cells.
struct MineState {
    specific_mine_tickers: HashSet<String>,
    any_c09_06_signals: bool,
    any_c09_07_signals: bool,
}

impl MineState {
    fn from_signals(
        signals: &[RawItemSignalRow],
        catalog: &Catalog,
        universe: &[TickerMapEntry],
    ) -> Self {
        let mut state = Self {
            specific_mine_tickers: HashSet::new(),
            any_c09_06_signals: false,
            any_c09_07_signals: false,
        };
        for row in signals {
            if row.quality_grade == "REJECT" || row.polarity > -0.30 {
                continue;
            }
            let cells = resolve_matched_cells(row, catalog);
            let has_06 = cells.iter().any(|c| c == "C09-06");
            let has_07 = cells.iter().any(|c| c == "C09-07");
            if !has_06 && !has_07 {
                continue;
            }
            state.any_c09_06_signals |= has_06;
            state.any_c09_07_signals |= has_07;
            let mentions = resolve_direct_mentions(row, universe);
            if !mentions.is_empty() {
                state
                    .specific_mine_tickers
                    .extend(mentions.into_iter().map(|t| normalize_ticker_code(&t)));
            }
        }
        state
    }

    fn is_ticker_mine_blocked(&self, entry: &TickerMapEntry, heatmap: &Heatmap) -> bool {
        let norm_ticker = normalize_ticker_code(&entry.ticker);
        if self.specific_mine_tickers.contains(&norm_ticker) {
            return true;
        }
        if !self.any_c09_06_signals
            && entry.risk_cells.iter().any(|c| c == "C09-06")
            && mine_cells_lit(heatmap, &["C09-06".to_string()])
        {
            return true;
        }
        if !self.any_c09_07_signals
            && entry.risk_cells.iter().any(|c| c == "C09-07")
            && mine_cells_lit(heatmap, &["C09-07".to_string()])
        {
            return true;
        }
        false
    }
}

fn effective_cells_for_ticker(
    matched_cells: &[String],
    direct_mentions: &HashSet<String>,
    is_direct: bool,
) -> Vec<String> {
    if direct_mentions.is_empty() || is_direct {
        matched_cells.to_vec()
    } else {
        matched_cells
            .iter()
            .filter(|c| !is_company_specific_c09(c))
            .cloned()
            .collect()
    }
}

/// Company-specific `C09` disclosure cells (`C09-01`..`C09-09`); `C09-10` is macro customs export.
fn is_company_specific_c09(cell_id: &str) -> bool {
    matches!(
        cell_id,
        "C09-01"
            | "C09-02"
            | "C09-03"
            | "C09-04"
            | "C09-05"
            | "C09-06"
            | "C09-07"
            | "C09-08"
            | "C09-09"
    )
}

fn live_bullish_heat(heatmap: &Heatmap, cells: &[String]) -> f64 {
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

fn live_risk_heat(heatmap: &Heatmap, cells: &[String]) -> f64 {
    cells
        .iter()
        .filter(|c| risk_cell_alerting(heatmap, c))
        .filter_map(|c| c.parse::<CellId>().ok().and_then(|id| heatmap.cell(id)))
        .map(|st| st.attention_score)
        .fold(0.0_f64, f64::max)
}

fn valid_price(p: Option<f64>) -> Option<f64> {
    p.filter(|v| v.is_finite() && *v > 0.0)
}

fn valid_atr(a: Option<f64>) -> f64 {
    a.filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_ATR_PCT)
}

fn compute_buy_guides(
    current_price: Option<f64>,
    atr_pct: f64,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let Some(price) = current_price else {
        return (None, None, None);
    };
    let entry = round_price(price);
    let tp_ratio = (1.5 * atr_pct).max(0.035);
    let sl_ratio = (1.0 * atr_pct).clamp(0.02, 0.035);
    let tp = round_price(entry * (1.0 + tp_ratio));
    let sl = round_price(entry * (1.0 - sl_ratio));
    (Some(entry), Some(tp), Some(sl))
}

fn compute_defensive_stop_loss(
    ticker: &str,
    is_held: bool,
    holding: Option<&WatchlistHolding>,
    current_price: Option<f64>,
    atr_pct: f64,
    playbook_sl_map: &HashMap<String, f64>,
) -> Option<f64> {
    if is_held {
        if let Some(&pb_sl) = playbook_sl_map.get(ticker) {
            return Some(pb_sl);
        }
    }
    let avg = if is_held {
        holding.and_then(|h| valid_price(h.avg_price))
    } else {
        None
    };
    let base = avg.or(current_price)?;
    let sl_ratio = (1.0 * atr_pct).clamp(0.02, 0.035);
    Some(round_price(base * (1.0 - sl_ratio)))
}

fn format_cell_names(catalog: &Catalog, cells: &[String], max_items: usize) -> String {
    if cells.is_empty() {
        return "일반 이슈".to_string();
    }
    let labels: Vec<String> = cells
        .iter()
        .take(max_items)
        .map(|cid| match catalog.cell_meta(cid) {
            Some(meta) => format!("{}({})", meta.title_ko, cid),
            None => cid.clone(),
        })
        .collect();
    labels.join(", ")
}

fn window_label_ko(row: u8) -> &'static str {
    match row {
        1 => "거시·금리·환율",
        2 => "지정학·방산·관세",
        3 => "AI·반도체",
        4 => "전력·원전·에너지",
        5 => "조선·자동차·우주",
        6 => "2차전지·소재",
        7 => "바이오·소비재",
        8 => "금융·밸류업·정책",
        9 => "공시·수급지뢰",
        _ => "실시간 체결",
    }
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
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

fn parse_timestamp_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc).timestamp_millis());
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Some(dt.with_timezone(&Utc).timestamp_millis());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
        "%Y.%m.%d %H:%M:%S",
        "%Y.%m.%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            let kst = FixedOffset::east_opt(KST_OFFSET_SEC)?;
            let dt = kst
                .from_local_datetime(&naive)
                .single()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| naive.and_utc());
            return Some(dt.timestamp_millis());
        }
    }
    for fmt in ["%Y-%m-%d", "%Y.%m.%d", "%Y%m%d"] {
        if let Ok(date) = NaiveDate::parse_from_str(s, fmt) {
            if let Some(naive) = date.and_hms_opt(0, 0, 0) {
                let kst = FixedOffset::east_opt(KST_OFFSET_SEC)?;
                let dt = kst
                    .from_local_datetime(&naive)
                    .single()
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|| naive.and_utc());
                return Some(dt.timestamp_millis());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playbook::build_holding_playbook;
    use cockpit_core::AttentionInputs;

    fn now_utc() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-28T01:30:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn catalog_tickers() -> Vec<TickerMapEntry> {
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

    #[allow(clippy::too_many_arguments)]
    fn make_signal(
        hash: &str,
        site_id: &str,
        category: &str,
        title: &str,
        cells: &[&str],
        hints: &[&str],
        polarity: f64,
        grade: &str,
        score: i64,
        published_at: &str,
    ) -> RawItemSignalRow {
        RawItemSignalRow {
            item_hash: hash.to_string(),
            site_id: site_id.to_string(),
            category: category.to_string(),
            route_tier: "T1_OFFICIAL_FEED".to_string(),
            title: title.to_string(),
            url: format!("https://news.example.com/{hash}"),
            published_at: published_at.to_string(),
            cell_ids_json: serde_json::to_string(cells).unwrap(),
            ticker_hints_json: serde_json::to_string(hints).unwrap(),
            polarity,
            trust_weight: 0.9,
            quality_score: score,
            quality_grade: grade.to_string(),
            cluster_u: 3,
            ingested_at: published_at.to_string(),
        }
    }

    fn make_holding(
        ticker: &str,
        name_ko: &str,
        avg_price: f64,
        risk: &[&str],
    ) -> WatchlistHolding {
        WatchlistHolding {
            id: 1,
            ticker: ticker.to_string(),
            name_ko: name_ko.to_string(),
            kind: "HOLDING".to_string(),
            quantity: Some(10),
            avg_price: Some(avg_price),
            risk_cells: serde_json::to_string(risk).unwrap(),
            alert_level: "NONE".to_string(),
            last_alert_at: None,
            last_alert_cell: None,
            replace_hint_ticker: None,
            replace_hint_reason: None,
            active: 1,
            notes: None,
            registered_at: "2026-11-28T00:00:00Z".to_string(),
            updated_at: "2026-11-28T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn supply_contract_flash_selects_direct_buy_candidate_and_atr_guides() {
        let tickers = catalog_tickers();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-07", 5, 3, 3, 0.72);
        upd(&mut hm, "C09-02", 4, 2, 2, 0.80);
        // SK하이닉스는 지뢰 셀이 점등되었을 때 매수 후보에서 차단되어야 한다.
        upd(&mut hm, "C09-06", 4, 2, 2, -0.60);

        let mut prices = HashMap::new();
        prices.insert("042700".to_string(), 112_300.0);
        prices.insert("005930".to_string(), 75_000.0);
        prices.insert("000660".to_string(), 188_000.0);
        let mut atrs = HashMap::new();
        atrs.insert("042700".to_string(), 0.03);

        let sig = make_signal(
            "flash-contract-1",
            "c09_opendart_list",
            "C09",
            "한미반도체 HBM TC본더 대규모 단일판매 공급계약 체결",
            &["C09-02", "C03-07"],
            &["KRX-042700"],
            0.85,
            "A",
            92,
            "2026-11-28T01:25:00Z",
        );
        let sk_mine_sig = make_signal(
            "flash-mine-000660",
            "c09_opendart_list",
            "C09",
            "SK하이닉스 대규모 전환사채 발행 결정",
            &["C09-06"],
            &["000660"],
            -0.80,
            "A",
            90,
            "2026-11-28T01:20:00Z",
        );
        let mut raw_map = HashMap::new();
        raw_map.insert(
            "flash-contract-1".to_string(),
            RawItem {
                id: "flash-contract-1".to_string(),
                site_id: "c09_opendart_list".to_string(),
                domain: "dart.fss.or.kr".to_string(),
                title: sig.title.clone(),
                url: "https://dart.fss.or.kr/dsaf001/main.do?rcpNo=1".to_string(),
                published_at: sig.published_at.clone(),
                category: "C09".to_string(),
                payload_json: "{}".to_string(),
            },
        );

        let holdings = vec![];
        let site_domains = HashMap::new();
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![];
        let signals = [sig, sk_mine_sig];

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::RiskOn,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "PUBLIC_KRX",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let (briefing, flashes) = evaluate_breaking_and_jarvis(&input);
        assert_eq!(flashes.len(), 2);
        let f = flashes
            .iter()
            .find(|x| x.flash_id == "flash-contract-1")
            .unwrap();
        assert_eq!(f.source_domain, "dart.fss.or.kr");
        assert_eq!(f.urgency, "CRITICAL");
        assert!(f.sell_avoid_candidates.is_empty());
        assert!(!f.buy_candidates.is_empty());
        assert_eq!(f.buy_candidates[0].ticker, "042700");
        assert_eq!(f.buy_candidates[0].action, "BUY_CANDIDATE");
        assert!(f.buy_candidates[0].is_direct_mention);
        assert_eq!(f.buy_candidates[0].current_price, Some(112_300.0));
        assert!(f.buy_candidates[0].entry_guide.is_some());
        assert!(
            f.buy_candidates[0].take_profit_guide.unwrap()
                > f.buy_candidates[0].entry_guide.unwrap()
        );
        assert!(
            f.buy_candidates[0].stop_loss_guide.unwrap() < f.buy_candidates[0].entry_guide.unwrap()
        );
        // SK하이닉스(000660)는 C09-06 지뢰 시그널로 차단되고, 무관한 C09-02 종목(034020)도 오염되지 않는다.
        assert!(f.buy_candidates.iter().all(|c| c.ticker != "000660"));
        assert!(f.buy_candidates.iter().all(|c| c.ticker != "034020"));
        assert_eq!(briefing.top_buy_ticker.as_deref(), Some("042700"));
        assert_eq!(
            briefing.sell_directive_ko,
            "보유종목 긴급 매도 경보 없음 — 유지 관찰"
        );
        assert_eq!(briefing.read_only_notice_ko, JARVIS_READ_ONLY_NOTICE_KO);

        // 또한 지뢰 셀이 종목 미특정(전역)으로 점등되면 모든 주식의 신규 매수 후보가 차단된다.
        let global_signals = [signals[0].clone()];
        let global_input = BreakingEngineInput {
            signals: &global_signals,
            ..input
        };
        let global_flashes = evaluate_breaking_flashes(&global_input);
        assert!(global_flashes[0]
            .buy_candidates
            .iter()
            .all(|c| c.ticker != "042700"));
    }

    #[test]
    fn held_stock_dilution_cb_flash_yields_critical_sell_held() {
        let tickers = catalog_tickers();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 3, -0.90);

        let mut prices = HashMap::new();
        prices.insert("035720".to_string(), 39_500.0);
        prices.insert("005930".to_string(), 75_000.0);
        let atrs = HashMap::new();

        let holdings = vec![
            make_holding("035720", "카카오", 41_000.0, &["C09-06", "C09-07"]),
            make_holding("005930", "삼성전자", 74_000.0, &["C09-06", "C09-07"]),
        ];
        let sig = make_signal(
            "flash-cb-035720",
            "c09_opendart_list",
            "C09",
            "카카오 대규모 전환사채(CB) 및 유상증자 발행 결정",
            &["C09-06"],
            &["035720"],
            -0.90,
            "A",
            96,
            "2026-11-28T01:28:00Z",
        );

        let raw_map = HashMap::new();
        let site_domains = HashMap::new();
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![];
        let signals = [sig];

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::Caution,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "PUBLIC_KRX",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let (briefing, flashes) = evaluate_breaking_and_jarvis(&input);
        assert_eq!(flashes.len(), 1);
        let f = &flashes[0];
        assert_eq!(f.urgency, "CRITICAL");
        assert!(f.buy_candidates.is_empty());
        assert_eq!(f.sell_avoid_candidates.len(), 1);
        let sel = &f.sell_avoid_candidates[0];
        assert_eq!(sel.ticker, "035720");
        assert_eq!(sel.action, "SELL_HELD");
        assert!(sel.is_direct_mention);
        assert!(sel.is_held);
        assert!(sel.is_mine);
        assert!(sel.stop_loss_guide.is_some());
        assert!(briefing.urgent_sell_tickers.contains(&"035720".to_string()));
        assert!(!briefing.urgent_sell_tickers.contains(&"005930".to_string()));
        assert!(briefing.sell_directive_ko.contains("카카오"));
    }

    #[test]
    fn global_semiconductor_and_geopolitical_flashes_select_beneficiaries_and_exposed_holdings() {
        let tickers = catalog_tickers();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-01", 4, 2, 2, 0.70);
        upd(&mut hm, "C03-02", 4, 3, 2, 0.78);
        upd(&mut hm, "C02-01", 4, 2, 2, -0.45);

        let mut prices = HashMap::new();
        prices.insert("005930".to_string(), 75_000.0);
        prices.insert("000660".to_string(), 190_000.0);
        prices.insert("009540".to_string(), 205_000.0);
        let atrs = HashMap::new();

        // Held HD한국조선해양 has C02-01 risk cell.
        let holdings = vec![make_holding(
            "009540",
            "HD한국조선해양",
            210_000.0,
            &["C01-03", "C02-01", "C02-04"],
        )];

        let semi_flash = make_signal(
            "flash-semi",
            "c03_trendforce",
            "C03",
            "글로벌 HBM3E·DRAM 계약가 급등 및 엔비디아 AI 서버 증산",
            &["C03-01", "C03-02"],
            &[],
            0.78,
            "A",
            88,
            "2026-11-28T01:20:00Z",
        );
        let geo_flash = make_signal(
            "flash-geo",
            "c02_reuters_rss",
            "C02",
            "중동 호르무즈 해협 봉쇄 위협 및 미국 상호관세 압박 확대",
            &["C02-01", "C02-04"],
            &[],
            -0.75,
            "A",
            90,
            "2026-11-28T01:25:00Z",
        );
        let defense_mixed_flash = make_signal(
            "flash-def",
            "c02_gdelt",
            "C02",
            "중동 긴장 속 K-방산 대규모 수출 계약 수주 가속",
            &["C02-06", "C02-01"],
            &[],
            0.65,
            "B",
            72,
            "2026-11-28T01:27:00Z",
        );

        let signals = [semi_flash, geo_flash, defense_mixed_flash];
        let raw_map = HashMap::new();
        let site_domains = HashMap::new();
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![];

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::Caution,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "PUBLIC_KRX",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let flashes = evaluate_breaking_flashes(&input);
        assert_eq!(flashes.len(), 3);

        // Newest first: defense_mixed_flash (01:27) -> geo_flash (01:25) -> semi_flash (01:20)
        let def = &flashes[0];
        assert_eq!(def.flash_id, "flash-def");
        assert!(def
            .buy_candidates
            .iter()
            .any(|c| matches!(c.ticker.as_str(), "012450" | "064350" | "047810")));
        assert!(def
            .sell_avoid_candidates
            .iter()
            .any(|c| c.ticker == "009540" && c.action == "SELL_HELD"));

        let geo = &flashes[1];
        assert_eq!(geo.flash_id, "flash-geo");
        assert!(geo.buy_candidates.is_empty());
        assert_eq!(geo.sell_avoid_candidates[0].ticker, "009540");
        assert_eq!(geo.sell_avoid_candidates[0].action, "SELL_HELD");
        assert!(geo
            .sell_avoid_candidates
            .iter()
            .skip(1)
            .all(|c| c.action == "AVOID_ENTRY"));

        let semi = &flashes[2];
        assert_eq!(semi.flash_id, "flash-semi");
        assert!(!semi.buy_candidates.is_empty());
        assert!(semi
            .buy_candidates
            .iter()
            .any(|c| matches!(c.ticker.as_str(), "005930" | "000660" | "011070")));
    }

    #[test]
    fn jarvis_briefing_respects_risk_off_dart_stale_locked_phase_and_eod_alerts() {
        let tickers = catalog_tickers();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-08", 5, 3, 3, -0.80);

        let mut prices = HashMap::new();
        prices.insert("005930".to_string(), 75_000.0);
        let atrs = HashMap::new();
        let holdings = vec![make_holding("005930", "삼성전자", 78_000.0, &["C01-08"])];
        let pb = build_holding_playbook(
            1,
            "005930",
            "삼성전자",
            "HOLDING",
            Some(78_000.0),
            Some(75_000.0),
            Some(10),
            Some(-3.8),
            &hm,
            &["C01-08".to_string()],
            &["C03-01".to_string()],
            MarketRegime::RiskOff,
            None,
            vec![],
            None,
        );

        let raw_map = HashMap::new();
        let site_domains = HashMap::new();
        let signals = vec![];
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![pb];

        let base_input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::RiskOff,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "SHADOW",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let risk_off_brief = build_jarvis_command_briefing(&base_input, &[]);
        assert_eq!(risk_off_brief.regime, "RISK_OFF");
        assert!(risk_off_brief.top_buy_ticker.is_none());
        assert!(risk_off_brief.buy_directive_ko.contains("RISK_OFF"));
        assert!(risk_off_brief.buy_directive_ko.contains("보류"));
        assert_eq!(risk_off_brief.urgent_sell_tickers, vec!["005930"]);
        assert!(risk_off_brief.sell_directive_ko.contains("CUT_LOSS_ALERT"));
        assert_eq!(
            risk_off_brief.read_only_notice_ko,
            JARVIS_READ_ONLY_NOTICE_KO
        );

        let mut locked_input = base_input.clone();
        locked_input.regime = MarketRegime::Neutral;
        locked_input.kst_phase = "locked";
        locked_input.eod_alert_window = true;
        let locked_brief = build_jarvis_command_briefing(&locked_input, &[]);
        assert!(locked_brief.top_buy_ticker.is_none());
        assert!(locked_brief.buy_directive_ko.contains("15:10"));
        assert!(locked_brief.sell_directive_ko.contains("15:18 EOD"));

        let mut stale_input = base_input;
        stale_input.regime = MarketRegime::Neutral;
        stale_input.dart_fresh = false;
        let stale_brief = build_jarvis_command_briefing(&stale_input, &[]);
        assert!(stale_brief.top_buy_ticker.is_none());
        assert!(stale_brief.buy_directive_ko.contains("DART"));
    }

    #[test]
    fn non_ascii_korean_truncation_never_panics_and_caps_at_20() {
        let tickers = catalog_tickers();
        let hm = Heatmap::new();
        let prices = HashMap::new();
        let atrs = HashMap::new();
        let holdings = vec![];
        let raw_map = HashMap::new();
        let site_domains = HashMap::new();
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![];

        let mut signals = Vec::new();
        for i in 0..25 {
            signals.push(make_signal(
                &format!("h-{i:02}"),
                "c09_naver_news",
                "C09",
                &format!("삼성전자우 배당 확대 및 초장문 한국어 속보 테스트 헤드라인 번호 {i:02}"),
                &["C09-01"],
                &[],
                0.35,
                "B",
                65,
                &format!("2026-11-28T01:{:02}:00Z", i % 60),
            ));
        }

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::Neutral,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "SHADOW",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let (briefing, flashes) = evaluate_breaking_and_jarvis(&input);
        assert_eq!(flashes.len(), MAX_BREAKING_FLASHES);
        assert_eq!(briefing.active_flash_count, MAX_BREAKING_FLASHES);
        // A preferred-share suffix must not mark the common share as a direct mention.
        assert!(flashes[0]
            .buy_candidates
            .iter()
            .all(|c| !(c.ticker == "005930" && c.is_direct_mention)));
        assert!(flashes[0]
            .buy_candidates
            .iter()
            .all(|c| c.ticker != "005935"));
    }

    #[test]
    fn non_catalog_smallcap_kind_mine_does_not_suppress_catalog_buy_candidates() {
        let tickers = catalog_tickers();
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.80);
        upd(&mut hm, "C06-04", 4, 2, 2, 0.75);
        upd(&mut hm, "C09-06", 5, 2, 2, -0.85);
        upd(&mut hm, "C09-07", 5, 2, 2, -0.85);

        let mut prices = HashMap::new();
        prices.insert("005930".to_string(), 75_000.0);
        prices.insert("000660".to_string(), 190_000.0);
        prices.insert("003670".to_string(), 150_000.0);
        prices.insert("006400".to_string(), 140_000.0);
        let atrs = HashMap::new();
        let holdings = vec![];
        let raw_map = HashMap::new();
        let site_domains = HashMap::new();
        let picks = vec![];
        let drafts = vec![];
        let playbooks = vec![];

        let signals = vec![
            make_signal(
                "kind-smallcap-cb",
                "c09_krx_kind_today",
                "C09",
                "코스닥 소형주 전환사채 발행 결정",
                &["C09-06"],
                &[],
                -1.0,
                "A",
                90,
                "2026-11-28T01:25:00Z",
            ),
            make_signal(
                "kind-smallcap-halt",
                "c09_krx_kind_today",
                "C09",
                "주권매매거래정지",
                &["C09-07"],
                &[],
                -1.0,
                "A",
                90,
                "2026-11-28T01:24:00Z",
            ),
            make_signal(
                "dart-tagged-003670",
                "c09_opendart_list",
                "C09",
                "포스코퓨처엠 대규모 전환사채 발행 결정",
                &["C09-06"],
                &["003670"],
                -0.85,
                "A",
                92,
                "2026-11-28T01:23:00Z",
            ),
            make_signal(
                "bull-semi-c03-02",
                "c03_trendforce",
                "C03",
                "글로벌 HBM3E 계약가 급등 및 AI 반도체 수요 급증",
                &["C03-02"],
                &[],
                0.80,
                "A",
                91,
                "2026-11-28T01:27:00Z",
            ),
            make_signal(
                "bull-battery-c06-04",
                "c06_sneresearch",
                "C06",
                "차세대 양극재 및 2차전지 수주 확대",
                &["C06-04"],
                &[],
                0.80,
                "A",
                91,
                "2026-11-28T01:26:00Z",
            ),
        ];

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_map,
            site_domains: &site_domains,
            tickers: &tickers,
            heatmap: &hm,
            prices: &prices,
            atr_pcts: &atrs,
            holdings: &holdings,
            regime: MarketRegime::RiskOn,
            kst_phase: "active",
            eod_alert_window: false,
            market_data_mode: "PUBLIC_KRX",
            dart_fresh: true,
            recommended_picks: &picks,
            pick_drafts: &drafts,
            playbooks: &playbooks,
            now: now_utc(),
        };

        let flashes = evaluate_breaking_flashes(&input);
        let semi = flashes
            .iter()
            .find(|f| f.flash_id == "bull-semi-c03-02")
            .expect("semi flash present");
        assert!(semi
            .buy_candidates
            .iter()
            .any(|c| matches!(c.ticker.as_str(), "005930" | "000660")));

        let battery = flashes
            .iter()
            .find(|f| f.flash_id == "bull-battery-c06-04")
            .expect("battery flash present");
        assert!(battery.buy_candidates.iter().all(|c| c.ticker != "003670"));
        assert!(battery.buy_candidates.iter().any(|c| matches!(
            c.ticker.as_str(),
            "006400" | "373220" | "051910" | "096770" | "009830"
        )));
    }
}
