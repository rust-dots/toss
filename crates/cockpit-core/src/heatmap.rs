//! 100-cell heatmap state model.
//!
//! Implements the `attention_score` formula from the master design:
//!
//! ```text
//! attention_score = clamp((0.4*min(U/5,1) + 0.3*min(K/3,1) + 0.3*min(V5m/3,1)) * w_pin, 0, 1)
//! ```
//!
//! where `U` is the deduplicated independent source count over a 30-minute
//! rolling TTL, `K` is the number of distinct categories (C01..C10) sharing
//! the same event within 15 minutes, `V5m` is the number of independent
//! sources that joined within the last 5 minutes, and `w_pin` is the user
//! pin weight (`0.0` mute, `1.0` default, `2.0` focus).

use crate::cell::CellId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// User pin weight applied multiplicatively to the attention score.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PinWeight(pub f64);

impl PinWeight {
    /// Mute: cell is blocked out of recommendations (`w_pin = 0.0`).
    pub const MUTE: PinWeight = PinWeight(0.0);
    /// Default weight (`w_pin = 1.0`).
    pub const DEFAULT: PinWeight = PinWeight(1.0);
    /// Focus: user pinned the cell (`w_pin = 2.0`).
    pub const PIN: PinWeight = PinWeight(2.0);

    fn clamp_valid(self) -> Self {
        PinWeight(self.0.clamp(0.0, 2.0))
    }
}

impl Default for PinWeight {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Cell color classification derived from polarity and attention score.
///
/// Mirrors the color rules of the design doc:
/// - `polarity >= +0.25`: emerald (strong bullish)
/// - `polarity <= -0.25`: crimson (bearish / risk-off / dilution mines)
/// - otherwise `attention_score >= 0.30`: amber (large issue, surging interest)
/// - otherwise: dark glass (idle)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellColor {
    /// Strong bullish signal (polarity >= +0.25).
    Emerald,
    /// Bearish or risk-off signal (polarity <= -0.25).
    Crimson,
    /// High attention without a strong polarity (attention >= 0.30).
    Amber,
    /// Idle cell.
    DarkGlass,
}

/// Aggregated per-cell input signals used by the attention score.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AttentionInputs {
    /// `U`: independent source count over the 30-minute rolling TTL.
    pub independent_sources: u32,
    /// `K`: distinct categories sharing the event within 15 minutes.
    pub categories: u32,
    /// `V5m`: independent sources that joined within the last 5 minutes.
    pub velocity_5m: u32,
    /// `polarity` in `[-1.0, +1.0]`.
    pub polarity: f64,
}

impl AttentionInputs {
    /// Raw, unclamped and un-pinned attention score in `[0, 1]`.
    ///
    /// `0.4*min(U/5,1) + 0.3*min(K/3,1) + 0.3*min(V5m/3,1)`
    pub fn raw_score(&self) -> f64 {
        0.4 * (self.independent_sources.min(5) as f64 / 5.0)
            + 0.3 * (self.categories.min(3) as f64 / 3.0)
            + 0.3 * (self.velocity_5m.min(3) as f64 / 3.0)
    }
}

/// State of one heatmap cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellState {
    /// Cell identifier (`C01-01` .. `C10-10`).
    pub cell_id: CellId,
    /// Latest attention score in `[0, 1]`.
    pub attention_score: f64,
    /// Polarity in `[-1.0, +1.0]`.
    pub polarity: f64,
    /// Current color classification.
    pub color: CellColor,
    /// Last `U` used for scoring (kept for diffing / IPC).
    pub independent_sources: u32,
    /// Last `K` used for scoring (kept for diffing / IPC).
    pub categories: u32,
    /// Last `V5m` used for scoring (kept for diffing / IPC).
    pub velocity_5m: u32,
}

impl CellState {
    /// Creates an idle cell state.
    pub fn idle(cell_id: CellId) -> Self {
        Self {
            cell_id,
            attention_score: 0.0,
            polarity: 0.0,
            color: CellColor::DarkGlass,
            independent_sources: 0,
            categories: 0,
            velocity_5m: 0,
        }
    }
}

/// The 10x10 = 100 cell heatmap.
#[derive(Debug, Clone)]
pub struct Heatmap {
    cells: HashMap<CellId, CellState>,
    pins: HashMap<CellId, PinWeight>,
}

impl Default for Heatmap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heatmap {
    /// Creates a heatmap with all 100 cells idle and default pins.
    pub fn new() -> Self {
        Self {
            cells: CellId::all().map(|id| (id, CellState::idle(id))).collect(),
            pins: HashMap::new(),
        }
    }

    /// Pin weight for a cell (default `1.0` when unset).
    pub fn pin_weight(&self, cell_id: CellId) -> PinWeight {
        self.pins
            .get(&cell_id)
            .copied()
            .unwrap_or(PinWeight::DEFAULT)
    }

    /// Sets the user pin weight; it is clamped to `[0.0, 2.0]` and applied on
    /// the next [`Heatmap::update_cell`] call.
    pub fn set_pin(&mut self, cell_id: CellId, weight: PinWeight) {
        self.pins.insert(cell_id, weight.clamp_valid());
    }

    /// Updates one cell from raw inputs, recomputing score and color.
    ///
    /// The stored polarity comes from `inputs.polarity`; the pin weight is
    /// applied multiplicatively to the score.
    pub fn update_cell(&mut self, cell_id: CellId, inputs: AttentionInputs) -> CellState {
        let w_pin = self.pin_weight(cell_id);
        let score = (inputs.raw_score() * w_pin.0).clamp(0.0, 1.0);
        let polarity = inputs.polarity.clamp(-1.0, 1.0);
        let color = CellColor::classify(score, polarity);
        let state = CellState {
            cell_id,
            attention_score: score,
            polarity,
            color,
            independent_sources: inputs.independent_sources,
            categories: inputs.categories,
            velocity_5m: inputs.velocity_5m,
        };
        self.cells.insert(cell_id, state.clone());
        state
    }

    /// Read-only access to a cell state.
    pub fn cell(&self, cell_id: CellId) -> Option<&CellState> {
        self.cells.get(&cell_id)
    }

    /// All cell states (100 entries).
    pub fn cells(&self) -> impl Iterator<Item = &CellState> {
        self.cells.values()
    }
}

impl CellColor {
    /// Classifies a cell color from score and polarity.
    pub fn classify(attention_score: f64, polarity: f64) -> CellColor {
        if polarity >= 0.25 {
            CellColor::Emerald
        } else if polarity <= -0.25 {
            CellColor::Crimson
        } else if attention_score >= 0.30 {
            CellColor::Amber
        } else {
            CellColor::DarkGlass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(row: u8, col: u8) -> CellId {
        CellId::new(row, col).unwrap()
    }

    fn inputs(u: u32, k: u32, v5m: u32, polarity: f64) -> AttentionInputs {
        AttentionInputs {
            independent_sources: u,
            categories: k,
            velocity_5m: v5m,
            polarity,
        }
    }

    #[test]
    fn score_saturates_at_single_source_per_term() {
        // Each term saturates: 0.4 + 0.3 + 0.3 = 1.0.
        let inp = inputs(9, 7, 5, 0.0);
        assert!((inp.raw_score() - 1.0).abs() < 1e-9);
        // Just at the thresholds.
        let inp = inputs(5, 3, 3, 0.0);
        assert!((inp.raw_score() - 1.0).abs() < 1e-9);
        // U=2, K=1, V5m=1 -> 0.4*0.4 + 0.3*(1/3) + 0.3*(1/3) = 0.36.
        let inp = inputs(2, 1, 1, 0.0);
        assert!((inp.raw_score() - 0.36).abs() < 1e-9);
        // Empty inputs.
        let inp = inputs(0, 0, 0, 0.0);
        assert!(inp.raw_score().abs() < 1e-9);
    }

    #[test]
    fn score_formula_matches_reference_points() {
        // U=5 (saturated), K=0, V5m=0 -> 0.4.
        assert!((inputs(5, 0, 0, 0.0).raw_score() - 0.4).abs() < 1e-9);
        // U=0, K=3 (saturated), V5m=0 -> 0.3.
        assert!((inputs(0, 3, 0, 0.0).raw_score() - 0.3).abs() < 1e-9);
        // U=0, K=0, V5m=1 -> 0.1.
        assert!((inputs(0, 0, 1, 0.0).raw_score() - 0.1).abs() < 1e-9);
    }

    #[test]
    fn pin_weights_scale_and_clamp() {
        let mut hm = Heatmap::new();
        let cell = id(1, 1);

        // Default pin 1.0: U/5 term only -> 0.4.
        hm.set_pin(cell, PinWeight::DEFAULT);
        let s = hm.update_cell(cell, inputs(5, 0, 0, 0.0));
        assert!((s.attention_score - 0.4).abs() < 1e-9);

        // Pin 2.0 doubles but clamps at 1.0.
        hm.set_pin(cell, PinWeight::PIN);
        let s = hm.update_cell(cell, inputs(5, 3, 3, 0.0));
        assert!((s.attention_score - 1.0).abs() < 1e-9);
        // Pin 2.0 on a half score (raw 0.5 = 0.4 + 0.1) doubles to 1.0.
        let s = hm.update_cell(cell, inputs(5, 1, 0, 0.0));
        assert!((s.attention_score - 1.0).abs() < 1e-9);

        // Mute 0.0 zeroes the score but keeps polarity.
        hm.set_pin(cell, PinWeight::MUTE);
        let s = hm.update_cell(cell, inputs(5, 3, 3, 0.5));
        assert_eq!(s.attention_score, 0.0);
        assert!((s.polarity - 0.5).abs() < 1e-9);

        // Out-of-range pins clamp into [0, 2].
        hm.set_pin(cell, PinWeight(5.0));
        assert_eq!(hm.pin_weight(cell), PinWeight::PIN);
        hm.set_pin(cell, PinWeight(-1.0));
        assert_eq!(hm.pin_weight(cell), PinWeight::MUTE);
        hm.set_pin(cell, PinWeight(0.7));
        let s = hm.update_cell(cell, inputs(5, 0, 0, 0.0));
        assert!((s.attention_score - 0.4 * 0.7).abs() < 1e-9);
    }

    #[test]
    fn color_rules_follow_design() {
        assert_eq!(CellColor::classify(0.9, 0.25), CellColor::Emerald);
        assert_eq!(CellColor::classify(0.9, 1.0), CellColor::Emerald);
        assert_eq!(CellColor::classify(0.9, -0.25), CellColor::Crimson);
        assert_eq!(CellColor::classify(0.9, -1.0), CellColor::Crimson);
        // Between the polarity bands, amber requires score >= 0.30.
        assert_eq!(CellColor::classify(0.30, 0.0), CellColor::Amber);
        assert_eq!(CellColor::classify(0.9, 0.0), CellColor::Amber);
        assert_eq!(CellColor::classify(0.29, 0.0), CellColor::DarkGlass);
        assert_eq!(CellColor::classify(0.0, 0.0), CellColor::DarkGlass);
    }

    #[test]
    fn update_cell_round_trips_inputs() {
        let mut hm = Heatmap::new();
        let cell = id(7, 3);
        let s = hm.update_cell(cell, inputs(4, 2, 1, -0.6));
        assert_eq!(s.cell_id, cell);
        assert_eq!(s.independent_sources, 4);
        assert_eq!(s.categories, 2);
        assert_eq!(s.velocity_5m, 1);
        assert_eq!(s.color, CellColor::Crimson);
        assert!(hm.cell(cell).is_some());
        // Every other cell stays idle.
        assert_eq!(hm.cell(id(7, 4)), Some(&CellState::idle(id(7, 4))));
        assert_eq!(hm.cells().count(), 100);
    }

    #[test]
    fn heatmap_starts_with_100_idle_cells() {
        let hm = Heatmap::new();
        assert_eq!(hm.cells().count(), 100);
        for c in hm.cells() {
            assert_eq!(c.color, CellColor::DarkGlass);
            assert_eq!(c.attention_score, 0.0);
        }
    }

    #[test]
    fn polarity_is_clamped() {
        let mut hm = Heatmap::new();
        let s = hm.update_cell(id(2, 2), inputs(0, 0, 0, 2.5));
        assert!((s.polarity - 1.0).abs() < 1e-9);
        let s = hm.update_cell(id(2, 2), inputs(0, 0, 0, -5.0));
        assert!((s.polarity + 1.0).abs() < 1e-9);
    }
}
