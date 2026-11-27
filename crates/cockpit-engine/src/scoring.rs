//! Phase 3 forward scoring scorecard (contracts §7.1, §6 timeline).
//!
//! At 15:35 KST each of today's picks is scored against the closing price:
//!
//! - `forward_return_pct = (close - entry) / entry * 100`
//! - `hit` = action ∈ {`BUY`, `ROTATE`} **and** `return > 0`
//! - `forward_score` ∈ `[0, 1]`: sigmoid-style mapping of the return into
//!   the unit interval (0 at ≤ −3%, 0.5 at 0%, 1 at ≥ +6%)
//! - summary aggregates: `total_scored`, `hits`, `misses`, `hit_rate_pct`,
//!   `avg_return_pct`, `cumulative_return_pct`.
//!
//! Picks with no closing price (suspended, unmapped) are skipped as
//! `NO_PRICE` and excluded from the aggregates.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::jev::JevAction;

/// One pick presented for scoring.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PickScoreInput {
    /// Pick date `YYYYMMDD`.
    pub pick_date: String,
    /// Rank, 1-based.
    pub rank_no: u8,
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// Jev action at pick time.
    pub jev_action: JevAction,
    /// Lifecycle status at pick time (`ACTIVE`/`LOCKED`/...).
    pub status: String,
    /// Reference entry guide used as the return baseline.
    pub entry_price_guide: f64,
    /// Reference stop-loss guide (bounds the score floor).
    pub stop_loss_guide: f64,
    /// Reference take-profit guide (bounds the score ceiling).
    pub take_profit_guide: f64,
}

/// One scored record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredRecord {
    /// Pick date `YYYYMMDD`.
    pub pick_date: String,
    /// Rank, 1-based.
    pub rank_no: u8,
    /// 6-digit short code.
    pub ticker: String,
    /// Korean name.
    pub name_ko: String,
    /// Jev action at pick time.
    pub jev_action: JevAction,
    /// Lifecycle status at pick time.
    pub status: String,
    /// Reference entry guide.
    pub entry_price_guide: f64,
    /// Closing (reference) price used for scoring.
    pub close_price: f64,
    /// `(close - entry) / entry * 100`.
    pub forward_return_pct: f64,
    /// `true` for BUY/ROTATE with a positive return.
    pub hit: bool,
    /// Forward score in `[0, 1]`.
    pub forward_score: f64,
    /// Scoring outcome: `SCORED` or `NO_PRICE`.
    pub scored_result: String,
}

/// Aggregate summary of one scoring run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct ForwardScoreSummary {
    /// Picks actually scored (excludes `NO_PRICE`).
    pub total_scored: usize,
    /// Positive-return BUY/ROTATE picks.
    pub hits: usize,
    /// Scored BUY/ROTATE picks with a non-positive return.
    pub misses: usize,
    /// `hits / total_scored * 100`.
    pub hit_rate_pct: f64,
    /// Mean `forward_return_pct` over scored picks.
    pub avg_return_pct: f64,
    /// Sum of `forward_return_pct` over scored picks.
    pub cumulative_return_pct: f64,
}

/// Maps a return percentage into `[0, 1]` piecewise-linearly:
/// 0.0 at ≤ −3% (worst stop-loss band), 0.5 at 0%, 1.0 at ≥ +6%
/// (best take-profit band).
pub fn forward_score(return_pct: f64) -> f64 {
    const FLOOR_PCT: f64 = -3.0;
    const CEIL_PCT: f64 = 6.0;
    if return_pct <= FLOOR_PCT {
        0.0
    } else if return_pct >= CEIL_PCT {
        1.0
    } else if return_pct < 0.0 {
        0.5 * (return_pct - FLOOR_PCT) / (0.0 - FLOOR_PCT)
    } else {
        0.5 + 0.5 * (return_pct / CEIL_PCT)
    }
}

/// Scores today's picks against closing prices (15:35 KST job).
///
/// Returns `(scored records in input order, aggregate summary)`. Picks
/// without a closing price or with a non-positive entry guide are recorded
/// as `NO_PRICE` with `forward_score = 0.0` and excluded from the summary.
pub fn score_picks(
    picks: &[PickScoreInput],
    close_prices: &HashMap<String, f64>,
) -> (Vec<ScoredRecord>, ForwardScoreSummary) {
    let mut records = Vec::with_capacity(picks.len());
    let mut total_scored = 0usize;
    let mut hits = 0usize;
    let mut misses = 0usize;
    let mut sum_return = 0.0f64;

    for p in picks {
        let close = close_prices.get(&p.ticker).copied();
        let valid_entry = p.entry_price_guide > 0.0;
        let (close_price, forward_return_pct, hit, forward_score, scored_result) =
            match (close, valid_entry) {
                (Some(c), true) if c > 0.0 => {
                    let ret = (c - p.entry_price_guide) / p.entry_price_guide * 100.0;
                    let hit =
                        matches!(p.jev_action, JevAction::Buy | JevAction::Rotate) && ret > 0.0;
                    let score = forward_score(ret);
                    (c, ret, hit, score, "SCORED")
                }
                _ => (close.unwrap_or(0.0), 0.0, false, 0.0, "NO_PRICE"),
            };

        let scored = scored_result == "SCORED";
        if scored {
            total_scored += 1;
            sum_return += forward_return_pct;
            if hit {
                hits += 1;
            } else if matches!(p.jev_action, JevAction::Buy | JevAction::Rotate) {
                misses += 1;
            }
        }

        records.push(ScoredRecord {
            pick_date: p.pick_date.clone(),
            rank_no: p.rank_no,
            ticker: p.ticker.clone(),
            name_ko: p.name_ko.clone(),
            jev_action: p.jev_action,
            status: p.status.clone(),
            entry_price_guide: p.entry_price_guide,
            close_price,
            forward_return_pct,
            hit,
            forward_score,
            scored_result: scored_result.to_string(),
        });
    }

    let cumulative_return_pct = sum_return;
    let avg_return_pct = if total_scored > 0 {
        sum_return / total_scored as f64
    } else {
        0.0
    };
    let hit_rate_pct = if total_scored > 0 {
        hits as f64 / total_scored as f64 * 100.0
    } else {
        0.0
    };

    (
        records,
        ForwardScoreSummary {
            total_scored,
            hits,
            misses,
            hit_rate_pct,
            avg_return_pct,
            cumulative_return_pct,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn pick(ticker: &str, rank: u8, action: JevAction, entry: f64) -> PickScoreInput {
        PickScoreInput {
            pick_date: "20261127".into(),
            rank_no: rank,
            ticker: ticker.into(),
            name_ko: "종목".into(),
            jev_action: action,
            status: "ACTIVE".into(),
            entry_price_guide: entry,
            stop_loss_guide: entry * 0.975,
            take_profit_guide: entry * 1.05,
        }
    }

    fn closes(list: &[(&str, f64)]) -> HashMap<String, f64> {
        list.iter().map(|(t, p)| (t.to_string(), *p)).collect()
    }

    #[test]
    fn forward_score_maps_band() {
        assert!((forward_score(-3.0) - 0.0).abs() < 1e-9);
        assert!((forward_score(0.0) - 0.5).abs() < 1e-9);
        assert!((forward_score(6.0) - 1.0).abs() < 1e-9);
        // +1.5% → 0.5 + 0.5*(1.5/6) = 0.625; −1.5% → 0.5*(1.5/3) = 0.25.
        assert!((forward_score(1.5) - 0.625).abs() < 1e-9);
        assert!((forward_score(-1.5) - 0.25).abs() < 1e-9);
        assert_eq!(forward_score(-10.0), 0.0);
        assert_eq!(forward_score(12.0), 1.0);
        assert!((0.0..=1.0).contains(&forward_score(-2.9)));
    }

    #[test]
    fn scores_hits_misses_and_summary() {
        let picks = vec![
            pick("005930", 1, JevAction::Buy, 100_000.0), // +4% → hit
            pick("042700", 2, JevAction::Buy, 200_000.0), // −1% → miss
            pick("091160", 3, JevAction::Rotate, 50_000.0), // +2% → hit
            pick("035720", 4, JevAction::Sell, 30_000.0), // SELL: neither hit nor miss
        ];
        let cl = closes(&[
            ("005930", 104_000.0),
            ("042700", 198_000.0),
            ("091160", 51_000.0),
            ("035720", 27_000.0),
        ]);
        let (recs, sum) = score_picks(&picks, &cl);
        assert_eq!(recs.len(), 4);
        assert!(recs[0].hit);
        assert!((recs[0].forward_return_pct - 4.0).abs() < 1e-9);
        assert!(!recs[1].hit);
        assert!(recs[2].hit);
        // SELL with negative return is not a "miss" (it is a successful alert)
        assert!(!recs[3].hit && !matches!(recs[3].jev_action, JevAction::Buy | JevAction::Rotate));
        assert_eq!(sum.total_scored, 4);
        assert_eq!(sum.hits, 2);
        assert_eq!(sum.misses, 1);
        assert!((sum.hit_rate_pct - 50.0).abs() < 1e-9);
        let expected_cum = 4.0 - 1.0 + 2.0 - 10.0;
        assert!((sum.cumulative_return_pct - expected_cum).abs() < 1e-9);
        assert!((sum.avg_return_pct - expected_cum / 4.0).abs() < 1e-9);
        assert_eq!(recs[0].scored_result, "SCORED");
    }

    #[test]
    fn missing_close_price_is_no_price() {
        let picks = vec![pick("999999", 1, JevAction::Buy, 10_000.0)];
        let (recs, sum) = score_picks(&picks, &HashMap::new());
        assert_eq!(recs[0].scored_result, "NO_PRICE");
        assert_eq!(recs[0].forward_score, 0.0);
        assert_eq!(sum.total_scored, 0);
        assert_eq!(sum.hits, 0);
        assert!((sum.hit_rate_pct - 0.0).abs() < 1e-9);
    }

    #[test]
    fn zero_entry_guide_is_no_price() {
        let picks = vec![pick("005930", 1, JevAction::Buy, 0.0)];
        let cl = closes(&[("005930", 100_000.0)]);
        let (recs, sum) = score_picks(&picks, &cl);
        assert_eq!(recs[0].scored_result, "NO_PRICE");
        assert_eq!(sum.total_scored, 0);
    }

    #[test]
    fn empty_input_gives_empty_summary() {
        let (recs, sum) = score_picks(&[], &HashMap::new());
        assert!(recs.is_empty());
        assert_eq!(sum, ForwardScoreSummary::default());
    }

    #[test]
    fn hold_and_neutral_never_count_as_miss() {
        let picks = vec![
            pick("005930", 1, JevAction::Hold, 100_000.0),
            pick("042700", 2, JevAction::Neutral, 200_000.0),
        ];
        let cl = closes(&[("005930", 90_000.0), ("042700", 100_000.0)]);
        let (recs, sum) = score_picks(&picks, &cl);
        assert_eq!(sum.total_scored, 2);
        assert_eq!(sum.misses, 0, "HOLD/NEUTRAL drops are not misses");
        assert!(!recs[0].hit && !recs[1].hit);
    }
}
