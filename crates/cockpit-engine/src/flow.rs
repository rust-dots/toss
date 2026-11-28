//! Global money-flow DTO shared by `GET /api/snapshot` and `GET /api/v1/flow`.
//!
//! `top_picks` and each sector `lead_picks` stay at or under
//! [`cockpit_core::MAX_RECOMMENDATIONS`].

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use cockpit_core::{CellCollectionTruth, CollectionStatus, Heatmap, MAX_RECOMMENDATIONS};
use serde::{Deserialize, Serialize};

use crate::situation::MarketRegime;

/// One `C01`..`C09` sector already scored by the sector desk.
pub struct FlowSectorSeed<'a> {
    /// `C01`..`C09`.
    pub sector_id: &'a str,
    /// Korean sector label.
    pub sector_name_ko: &'a str,
    /// Prospect score `0..=100`.
    pub score: f64,
    /// `BULLISH`, `BEARISH`, or `MIXED`.
    pub bias_1h: &'a str,
    /// Desk risk multiplier. Below `1` is an outflow contribution.
    pub risk_penalty_multiplier: f64,
    /// Eligible names, already capped by the desk.
    pub lead_picks: &'a [BlueChipPick],
}

/// One eligible KOSPI common-stock recommendation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlueChipPick {
    /// 1 or 2.
    pub rank_no: u8,
    /// 6-digit code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// Home window `C01`..`C09`.
    pub primary_window: String,
    /// Rank score.
    pub score: f64,
    /// `VERIFIED_LIVE` cells only. Empty on a shadow bootstrap pick.
    pub trace_cells: Vec<String>,
    /// Reference entry guide.
    pub entry_price_guide: f64,
    /// Reference take-profit guide.
    pub take_profit_guide: f64,
    /// Reference stop-loss guide.
    pub stop_loss_guide: f64,
    /// `"VERIFIED_LIVE"` or `"SHADOW"`.
    pub evidence_mode: String,
}

/// One sector on the inflow or outflow side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectorFlowItem {
    /// `C01`..`C09`.
    pub sector_id: String,
    /// Korean sector label.
    pub sector_name_ko: String,
    /// `0..=100`, same scale as `prospect_score`.
    pub score: f64,
    /// `"INFLOW"` or `"OUTFLOW"`.
    pub direction: String,
    /// At most two eligible names.
    pub lead_picks: Vec<BlueChipPick>,
    /// One Korean sentence.
    pub reason_ko: String,
}

/// One verified cell that agrees with the tape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvergedSignalItem {
    /// `C01-01`..`C10-10`.
    pub cell_id: String,
    /// `C01`..`C10`.
    pub window_id: String,
    /// Cell title.
    pub title_ko: String,
    /// `-1..=1`.
    pub polarity: f64,
    /// `0..=1`.
    pub attention_score: f64,
    /// Always `"VERIFIED_LIVE"` in bull/bear lists.
    pub collection_status: String,
    /// Allowlisted `site_id`s.
    pub verified_sources: Vec<String>,
    /// One Korean sentence.
    pub summary_ko: String,
}

/// Snapshot object `global_money_flow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlobalMoneyFlow {
    /// RFC3339 UTC.
    pub generated_at: String,
    /// Exactly one Korean sentence.
    pub regime_headline: String,
    /// Tape direction.
    pub market_direction: MarketRegime,
    /// Existing phase name (`pre_open`, `active`, ...).
    pub kst_phase: String,
    /// Green sectors, score descending, max 4.
    pub inflow_sectors: Vec<SectorFlowItem>,
    /// Red sectors, penalty descending, max 4.
    pub outflow_sectors: Vec<SectorFlowItem>,
    /// Verified bullish cells, max 8.
    pub bull_signals: Vec<ConvergedSignalItem>,
    /// Verified bearish cells, max 8.
    pub bear_signals: Vec<ConvergedSignalItem>,
    /// Same vector as `GET /api/picks`, length `<= 2`.
    pub top_picks: Vec<BlueChipPick>,
    /// Cells whose `collection_status` is `VERIFIED_LIVE`.
    pub verified_cell_count: u32,
    /// `100 - verified_cell_count` over `C01-01`..`C10-10`.
    pub error_cell_count: u32,
}

/// Builds the snapshot `global_money_flow` object from verified cells only.
#[allow(clippy::too_many_arguments)]
pub fn build_global_money_flow(
    now: DateTime<Utc>,
    regime: MarketRegime,
    phase_name: &str,
    summary_ko: Option<&str>,
    sectors: &[FlowSectorSeed<'_>],
    truths: &BTreeMap<String, CellCollectionTruth>,
    heatmap: &Heatmap,
    titles: &BTreeMap<String, String>,
    mut top_picks: Vec<BlueChipPick>,
) -> GlobalMoneyFlow {
    top_picks.truncate(MAX_RECOMMENDATIONS);
    for (idx, pick) in top_picks.iter_mut().enumerate() {
        pick.rank_no = (idx + 1) as u8;
        pick.trace_cells
            .retain(|cell| verified(truths, cell) || pick.evidence_mode == "SHADOW");
    }

    let mut inflow = Vec::new();
    let mut outflow = Vec::new();
    for seed in sectors {
        if seed.sector_id.len() != 3 || seed.sector_id == "C10" {
            continue;
        }
        let bull = window_heat(heatmap, truths, seed.sector_id, true);
        let bear = window_heat(heatmap, truths, seed.sector_id, false);
        let penalized = seed.risk_penalty_multiplier < 0.999;
        let want_in = bull > 0.0;
        let want_out = bear > 0.0 || penalized;
        if !want_in && !want_out {
            continue;
        }
        let as_outflow = if want_in && want_out {
            seed.bias_1h == "BEARISH" || bear >= bull
        } else {
            want_out
        };
        let mut leads = seed.lead_picks.to_vec();
        leads.truncate(MAX_RECOMMENDATIONS);
        let item = SectorFlowItem {
            sector_id: seed.sector_id.to_string(),
            sector_name_ko: seed.sector_name_ko.to_string(),
            score: seed.score,
            direction: if as_outflow { "OUTFLOW" } else { "INFLOW" }.to_string(),
            lead_picks: leads,
            reason_ko: one_sentence(&if as_outflow {
                format!("{} 수급이 빠지고 있습니다", seed.sector_name_ko)
            } else {
                format!("{} 수급이 붙었습니다", seed.sector_name_ko)
            }),
        };
        if as_outflow {
            outflow.push((bear.max(if penalized { 0.01 } else { 0.0 }), item));
        } else {
            inflow.push((bull, item));
        }
    }
    inflow.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    outflow.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let inflow_sectors: Vec<SectorFlowItem> =
        inflow.into_iter().take(4).map(|(_, item)| item).collect();
    let outflow_sectors: Vec<SectorFlowItem> =
        outflow.into_iter().take(4).map(|(_, item)| item).collect();

    let (bull_signals, bear_signals) = converged(heatmap, truths, titles);
    let verified_cell_count = truths
        .values()
        .filter(|row| row.collection_status == CollectionStatus::VerifiedLive)
        .count() as u32;
    let headline = match summary_ko.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => one_sentence(text),
        None => {
            let lead_in = inflow_sectors
                .first()
                .map(|row| row.sector_name_ko.as_str());
            let lead_out = outflow_sectors
                .first()
                .map(|row| row.sector_name_ko.as_str());
            one_sentence(&match regime {
                MarketRegime::RiskOn => {
                    format!("{} 쪽으로 자금이 모입니다", lead_in.unwrap_or("위험자산"))
                }
                MarketRegime::RiskOff => format!(
                    "{} 쪽에서 자금이 빠져나갑니다",
                    lead_out.unwrap_or("위험자산")
                ),
                MarketRegime::Caution => {
                    format!("{} 경계를 유지합니다", lead_out.unwrap_or("시장"))
                }
                MarketRegime::Neutral => "검증된 수급이 한쪽으로 기울지 않았습니다".to_string(),
            })
        }
    };

    GlobalMoneyFlow {
        generated_at: now.to_rfc3339(),
        regime_headline: headline,
        market_direction: regime,
        kst_phase: phase_name.to_string(),
        inflow_sectors,
        outflow_sectors,
        bull_signals,
        bear_signals,
        top_picks,
        verified_cell_count,
        error_cell_count: 100u32.saturating_sub(verified_cell_count),
    }
}

fn verified(truths: &BTreeMap<String, CellCollectionTruth>, cell_id: &str) -> bool {
    truths
        .get(cell_id)
        .is_some_and(|row| row.collection_status == CollectionStatus::VerifiedLive)
}

fn window_heat(
    heatmap: &Heatmap,
    truths: &BTreeMap<String, CellCollectionTruth>,
    window: &str,
    bullish: bool,
) -> f64 {
    let prefix = format!("{window}-");
    heatmap
        .cells()
        .filter(|state| {
            let id = state.cell_id.to_string();
            id.starts_with(&prefix) && verified(truths, &id)
        })
        .filter(|state| {
            if bullish {
                state.polarity >= 0.25 && state.attention_score > 0.0
            } else {
                state.polarity <= -0.25 && state.attention_score > 0.0
            }
        })
        .map(|state| state.attention_score)
        .fold(0.0_f64, f64::max)
}

fn converged(
    heatmap: &Heatmap,
    truths: &BTreeMap<String, CellCollectionTruth>,
    titles: &BTreeMap<String, String>,
) -> (Vec<ConvergedSignalItem>, Vec<ConvergedSignalItem>) {
    let mut bull = Vec::new();
    let mut bear = Vec::new();
    for state in heatmap.cells() {
        let cell_id = state.cell_id.to_string();
        if !verified(truths, &cell_id) || state.attention_score < 0.30 {
            continue;
        }
        let special = cell_id == "C09-06" || cell_id == "C09-07";
        let bullish = state.polarity >= 0.25;
        let bearish = state.polarity <= -0.25 || (special && state.polarity < 0.0);
        if !bullish && !bearish {
            continue;
        }
        let title = titles
            .get(&cell_id)
            .cloned()
            .unwrap_or_else(|| cell_id.clone());
        let window_id = cell_id.chars().take(3).collect::<String>();
        let sources = truths
            .get(&cell_id)
            .map(|row| row.verified_sources.clone())
            .unwrap_or_default();
        let item = ConvergedSignalItem {
            cell_id: cell_id.clone(),
            window_id,
            title_ko: title.clone(),
            polarity: state.polarity,
            attention_score: state.attention_score,
            collection_status: "VERIFIED_LIVE".to_string(),
            verified_sources: sources,
            summary_ko: one_sentence(&format!("{title} 셀이 검증된 방향과 맞습니다")),
        };
        if bullish {
            bull.push(item);
        } else {
            bear.push(item);
        }
    }
    bull.sort_by(|a, b| {
        b.attention_score
            .partial_cmp(&a.attention_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cell_id.cmp(&b.cell_id))
    });
    bear.sort_by(|a, b| {
        b.attention_score
            .partial_cmp(&a.attention_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cell_id.cmp(&b.cell_id))
    });
    bull.truncate(8);
    bear.truncate(8);
    (bull, bear)
}

/// Keeps the first sentence and drops a second clause.
pub fn one_sentence(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "검증된 셀이 없어 수급 방향을 확정하지 못했다.".to_string();
    }
    let cut = trimmed
        .find(['.', '。', '!', '?'])
        .map(|idx| {
            idx + trimmed[idx..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1)
        })
        .unwrap_or(trimmed.len());
    let sentence = trimmed[..cut].trim();
    if sentence.ends_with('.') || sentence.ends_with('。') {
        sentence.to_string()
    } else {
        format!("{sentence}.")
    }
}
