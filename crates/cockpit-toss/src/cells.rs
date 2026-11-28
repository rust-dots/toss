//! `C10-01`..`C10-10` cell evaluators.
//!
//! [`C10CellEvaluator`] turns either live Toss REST/WS data or a
//! [`ShadowSnapshot`](crate::shadow::ShadowSnapshot) into
//! [`AttentionInputs`] for the 10 realtime price/flow cells of window C10:
//!
//! | Cell | Signal |
//! |---|---|
//! | `C10-01` | integrated turnover spike |
//! | `C10-02` | opening-gap pullback support holding |
//! | `C10-03` | foreign net-buy turnaround |
//! | `C10-04` | institutional consecutive net-buy streak (3d+) |
//! | `C10-05` | program (arbitrage) net buying |
//! | `C10-06` | orderbook-imbalance execution strength >= 120% |
//! | `C10-07` | turnover 3x+ surge |
//! | `C10-08` | VWAP reclaim |
//! | `C10-09` | leader -> runner-up rotation spreading |
//! | `C10-10` | overheating / VI / short-selling alert |
//!
//! Definitions follow `config/cell_catalog.json` window C10 and the master
//! design doc's realtime cells.

use cockpit_core::{AttentionInputs, CellId};

use crate::rest::TossOrderbook;
use crate::shadow::ShadowSnapshot;

/// Attention threshold over which a signal counts as active.
const ACTIVE_THRESHOLD: f64 = 0.10;
/// Execution-strength (잔량비 근사) threshold for `C10-06` (120%).
pub const EXECUTION_STRENGTH_THRESHOLD: f64 = 120.0;
/// Volume surge ratio threshold for `C10-07` (3x).
pub const VOLUME_SURGE_THRESHOLD: f64 = 3.0;
/// Short-selling volume-rate alert threshold (percent) for `C10-10`.
pub const SHORT_SELLING_ALERT_PCT: f64 = 8.0;

/// Live market inputs assembled from REST/WS pieces.
///
/// Built by the caller from [`TossOrderbook`] (WS or REST), investor-trading
/// pages, rankings and warnings; consumed by
/// [`C10CellEvaluator::evaluate_live`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LiveMarketInputs {
    /// Current orderbook (WS `orderbook:kr:*` or REST), if fetched.
    pub orderbook: Option<TossOrderbook>,
    /// Foreign net buy volume today (shares).
    pub foreigner_net_buy: i64,
    /// Consecutive institution net-buy days.
    pub institution_streak: u32,
    /// Program net buy volume today (shares).
    pub program_net_buy: i64,
    /// Session turnover vs baseline ratio.
    pub volume_ratio: f64,
    /// Last price.
    pub last_price: f64,
    /// Session VWAP.
    pub vwap: f64,
    /// Active exchange warnings (VI, investment caution).
    pub warnings: Vec<String>,
    /// Short-selling volume rate (percent), when published.
    pub short_rate_pct: Option<f64>,
}

/// One ticker's full C10 evaluation.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct C10Signals {
    /// `C10-01` integrated turnover spike active.
    pub c10_01_turnover_spike: bool,
    /// `C10-02` opening pullback support active.
    pub c10_02_opening_support: bool,
    /// `C10-03` foreign net-buy turnaround active.
    pub c10_03_foreign_turnaround: bool,
    /// `C10-04` institutional 3-day+ net-buy streak active.
    pub c10_04_institution_streak: bool,
    /// `C10-05` program net buying active.
    pub c10_05_program_buying: bool,
    /// `C10-06` execution strength >= 120% active.
    pub c10_06_execution_strength: bool,
    /// `C10-07` turnover 3x+ surge active.
    pub c10_07_volume_surge: bool,
    /// `C10-08` VWAP reclaim active.
    pub c10_08_vwap_reclaim: bool,
    /// `C10-09` leader -> runner rotation active.
    pub c10_09_rotation_spread: bool,
    /// `C10-10` overheating / VI / short-selling alert active.
    pub c10_10_overheat_alert: bool,
    /// Execution strength proxy value (percent).
    pub execution_strength: f64,
    /// Volume surge ratio.
    pub volume_ratio: f64,
}

impl C10Signals {
    /// Cell id -> active flag lookup (`"C10-01"` .. `"C10-10"`).
    pub fn is_active(&self, cell: &CellId) -> bool {
        if cell.row() != 10 {
            return false;
        }
        match cell.col() {
            1 => self.c10_01_turnover_spike,
            2 => self.c10_02_opening_support,
            3 => self.c10_03_foreign_turnaround,
            4 => self.c10_04_institution_streak,
            5 => self.c10_05_program_buying,
            6 => self.c10_06_execution_strength,
            7 => self.c10_07_volume_surge,
            8 => self.c10_08_vwap_reclaim,
            9 => self.c10_09_rotation_spread,
            10 => self.c10_10_overheat_alert,
            _ => false,
        }
    }

    /// Builds the aggregated [`AttentionInputs`] for this ticker.
    ///
    /// `U` counts active independent signal cells, `K` groups them into
    /// price-action / flow / risk families, and `V5m` counts high-conviction
    /// spikes (surge + strength firing together). Polarity averages the
    /// bullish/bearish balance.
    pub fn attention_inputs(&self) -> AttentionInputs {
        let active = [
            self.c10_01_turnover_spike,
            self.c10_02_opening_support,
            self.c10_03_foreign_turnaround,
            self.c10_04_institution_streak,
            self.c10_05_program_buying,
            self.c10_06_execution_strength,
            self.c10_07_volume_surge,
            self.c10_08_vwap_reclaim,
            self.c10_09_rotation_spread,
            self.c10_10_overheat_alert,
        ];
        let u = active.iter().filter(|x| **x).count() as u32;
        // K: distinct families sharing the event.
        let price_action = self.c10_01_turnover_spike
            || self.c10_02_opening_support
            || self.c10_07_volume_surge
            || self.c10_08_vwap_reclaim;
        let flow = self.c10_03_foreign_turnaround
            || self.c10_04_institution_streak
            || self.c10_05_program_buying
            || self.c10_06_execution_strength
            || self.c10_09_rotation_spread;
        let risk = self.c10_10_overheat_alert;
        let k = [price_action, flow, risk].iter().filter(|x| **x).count() as u32;
        let v5m = u32::from(self.c10_07_volume_surge && self.c10_06_execution_strength);

        let bullish = [
            self.c10_01_turnover_spike,
            self.c10_02_opening_support,
            self.c10_03_foreign_turnaround,
            self.c10_04_institution_streak,
            self.c10_05_program_buying,
            self.c10_06_execution_strength,
            self.c10_07_volume_surge,
            self.c10_08_vwap_reclaim,
            self.c10_09_rotation_spread,
        ]
        .iter()
        .filter(|x| **x)
        .count() as f64;
        let bearish = f64::from(self.c10_10_overheat_alert);
        let polarity = if u == 0 {
            0.0
        } else {
            ((bullish - bearish) / (bullish + bearish).max(1.0)).clamp(-1.0, 1.0)
        };

        AttentionInputs {
            independent_sources: u,
            categories: k,
            velocity_5m: v5m,
            polarity,
        }
    }
}

/// Evaluates C10 cells from REST/WS snapshots or [`ShadowSnapshot`]s.
#[derive(Debug, Clone, Default)]
pub struct C10CellEvaluator {
    /// Turnover spike threshold (ratio vs average) for C10-01.
    pub turnover_spike_ratio: f64,
    /// Per-cell active threshold on the raw attention score.
    active_threshold: f64,
}

impl C10CellEvaluator {
    /// Creates an evaluator with the default thresholds.
    pub fn new() -> Self {
        Self {
            turnover_spike_ratio: 2.0,
            active_threshold: ACTIVE_THRESHOLD,
        }
    }

    /// Evaluates all 10 cells from a synthesized shadow snapshot.
    pub fn evaluate_shadow(&self, snap: &ShadowSnapshot) -> C10Signals {
        let execution_strength = snap.execution_strength_proxy();
        let volume_ratio = snap.volume_ratio();
        let above_vwap = snap.last_price >= snap.vwap;
        let pulled_back_to_open = snap.last_price <= snap.open_price * 103 / 100
            && snap.last_price >= snap.open_price * 97 / 100
            && snap.last_price >= snap.prev_close;

        let foreign_turnaround = snap.foreigner_net_buy > 0;
        let institution_streak = snap.institution_net_buy > 0
            && snap.institution_net_buy_prev1 > 0
            && snap.institution_net_buy_prev2 > 0;
        let program_buying = snap.program_net_buy > 0;

        let overheat = !snap.warnings.is_empty()
            || snap
                .short_selling_volume_rate
                .parse::<f64>()
                .map(|v| v >= SHORT_SELLING_ALERT_PCT)
                .unwrap_or(false);

        // C10-09: this name gains while the leader stalls (rotation).
        let rotation =
            snap.leader_symbol.is_some() && !snap.is_leader && above_vwap && volume_ratio >= 1.0;

        C10Signals {
            c10_01_turnover_spike: volume_ratio >= self.turnover_spike_ratio,
            c10_02_opening_support: pulled_back_to_open,
            c10_03_foreign_turnaround: foreign_turnaround,
            c10_04_institution_streak: institution_streak,
            c10_05_program_buying: program_buying,
            c10_06_execution_strength: execution_strength >= EXECUTION_STRENGTH_THRESHOLD,
            c10_07_volume_surge: volume_ratio >= VOLUME_SURGE_THRESHOLD,
            c10_08_vwap_reclaim: above_vwap,
            c10_09_rotation_spread: rotation,
            c10_10_overheat_alert: overheat,
            execution_strength,
            volume_ratio,
        }
    }

    /// Evaluates C10 cells from live REST/WS pieces.
    ///
    /// * `trades` — recent executions (WS `trade:kr:*` or REST `/trades`;
    ///   currently informational only).
    /// * `orderbook` — current book (WS `orderbook:kr:*` or REST).
    /// * `investor` — `(foreigner_net_buy, institution_streak_len)`
    ///   summary.
    /// * `volume_ratio` — session turnover vs baseline.
    /// * `vwap` / `last_price` — for C10-08.
    /// * `warnings` — active exchange warnings (VI, caution).
    /// * `short_rate_pct` — short-selling volume rate (percent).
    pub fn evaluate_live(&self, live: LiveMarketInputs) -> C10Signals {
        let LiveMarketInputs {
            orderbook,
            foreigner_net_buy,
            institution_streak,
            program_net_buy,
            volume_ratio,
            last_price,
            vwap,
            warnings,
            short_rate_pct,
        } = live;
        // Execution-strength proxy from the book: bid/ask totals.
        let (bid_total, ask_total) = orderbook
            .map(|ob| {
                let sum = |rows: &[crate::rest::TossOrderbookEntry]| -> f64 {
                    rows.iter()
                        .filter_map(|e| e.volume.parse::<f64>().ok())
                        .sum::<f64>()
                };
                (sum(&ob.bids), sum(&ob.asks))
            })
            .unwrap_or((0.0, 0.0));
        let execution_strength = if ask_total > 0.0 {
            bid_total / ask_total * 100.0
        } else if bid_total > 0.0 {
            f64::INFINITY
        } else {
            0.0
        };

        // Turnover-weighted VWAP check on trades.
        let above_vwap = last_price >= vwap;

        C10Signals {
            c10_01_turnover_spike: volume_ratio >= self.turnover_spike_ratio,
            c10_02_opening_support: above_vwap,
            c10_03_foreign_turnaround: foreigner_net_buy > 0,
            c10_04_institution_streak: institution_streak >= 3,
            c10_05_program_buying: program_net_buy > 0,
            c10_06_execution_strength: execution_strength >= EXECUTION_STRENGTH_THRESHOLD,
            c10_07_volume_surge: volume_ratio >= VOLUME_SURGE_THRESHOLD,
            c10_08_vwap_reclaim: above_vwap,
            c10_10_overheat_alert: !warnings.is_empty()
                || short_rate_pct
                    .map(|v| v >= SHORT_SELLING_ALERT_PCT)
                    .unwrap_or(false),
            execution_strength: execution_strength.min(f64::MAX / 2.0),
            volume_ratio,
            c10_09_rotation_spread: above_vwap && volume_ratio >= 1.0,
        }
    }

    /// The configured active threshold.
    pub fn threshold(&self) -> f64 {
        self.active_threshold
    }
    /// Computes [`AttentionInputs`] for all 10 C10 cells and updates a
    /// heatmap, returning the updated cell states.
    pub fn update_heatmap(
        &self,
        heatmap: &mut cockpit_core::Heatmap,
        signals: &C10Signals,
    ) -> Vec<cockpit_core::CellState> {
        let inputs = signals.attention_inputs();
        (1..=10)
            .map(|col| {
                let cell = CellId::new(10, col).expect("col 1..=10");
                let per_cell = signals.is_active(&cell);
                let scaled = AttentionInputs {
                    independent_sources: if per_cell {
                        inputs.independent_sources
                    } else {
                        0
                    },
                    categories: if per_cell { inputs.categories } else { 0 },
                    velocity_5m: if per_cell { inputs.velocity_5m } else { 0 },
                    polarity: if per_cell { inputs.polarity } else { 0.0 },
                };
                heatmap.update_cell(cell, scaled)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::ShadowFeed;

    #[test]
    fn shadow_surge_fires_surge_cells() {
        let mut feed = ShadowFeed::with_scenario("semiconductor_surge").unwrap();
        feed.next_tick();
        let snaps = feed.next_tick();
        let samsung = snaps.iter().find(|s| s.symbol == "005930").unwrap();
        let ev = C10CellEvaluator::new();
        let sig = ev.evaluate_shadow(samsung);
        assert!(sig.c10_07_volume_surge, "3x surge must fire");
        assert!(sig.c10_06_execution_strength, "bid-heavy book >= 120%");
        assert!(sig.c10_03_foreign_turnaround);
    }

    #[test]
    fn risk_off_fires_alert_cell() {
        let mut feed = ShadowFeed::with_scenario("geopolitical_risk_off").unwrap();
        let snaps = feed.next_tick();
        let any = &snaps[0];
        let ev = C10CellEvaluator::new();
        let sig = ev.evaluate_shadow(any);
        assert!(sig.c10_10_overheat_alert || !any.warnings.is_empty());
    }

    #[test]
    fn regime_shift_and_macro_shock_drive_opposite_advisories() {
        let ev = C10CellEvaluator::new();

        // Hourly regime shift: strong names stack bullish cells (profit
        // taking becomes the natural advisory), weak names flip risk-on
        // cells off with ask-heavy books (defend/rotate framing).
        let mut feed = ShadowFeed::with_scenario("hourly_regime_shift").unwrap();
        let snaps = feed.next_tick();
        let strong = snaps.iter().find(|s| s.symbol == "005930").unwrap();
        let weak = snaps.iter().find(|s| s.symbol == "051910").unwrap();
        let strong_sig = ev.evaluate_shadow(strong);
        let weak_sig = ev.evaluate_shadow(weak);
        assert!(
            strong_sig.c10_06_execution_strength && strong_sig.c10_03_foreign_turnaround,
            "strong names fire strength + foreign inflow (TRIM_PROFIT setup)"
        );
        assert!(
            !weak_sig.c10_06_execution_strength && !weak_sig.c10_03_foreign_turnaround,
            "weak names clear strength + foreign inflow (DEFEND_WATCH setup)"
        );
        assert!(
            strong_sig.attention_inputs().polarity > weak_sig.attention_inputs().polarity,
            "strong polarity must exceed weak polarity"
        );

        // Macro shock: every large cap keeps the risk cell lit and turns
        // bullish flow cells off (CUT_LOSS_ALERT / RISK_OFF framing).
        let mut shock = ShadowFeed::with_scenario("macro_shock").unwrap();
        let shock_snaps = shock.next_tick();
        let samsung = shock_snaps.iter().find(|s| s.symbol == "005930").unwrap();
        let shock_sig = ev.evaluate_shadow(samsung);
        assert!(
            shock_sig.c10_10_overheat_alert,
            "macro shock keeps C10-10 lit (risk-off framing)"
        );
        assert!(
            !shock_sig.c10_03_foreign_turnaround && !shock_sig.c10_05_program_buying,
            "macro shock clears bullish flow cells"
        );
        assert!(
            !shock_sig.c10_06_execution_strength,
            "macro shock books stay ask-heavy (sell pressure)"
        );
    }

    #[test]
    fn attention_inputs_saturate_with_many_signals() {
        let sig = C10Signals {
            c10_01_turnover_spike: true,
            c10_02_opening_support: true,
            c10_03_foreign_turnaround: true,
            c10_04_institution_streak: true,
            c10_05_program_buying: true,
            c10_06_execution_strength: true,
            c10_07_volume_surge: true,
            c10_08_vwap_reclaim: true,
            c10_09_rotation_spread: true,
            c10_10_overheat_alert: false,
            execution_strength: 150.0,
            volume_ratio: 4.0,
        };
        let inp = sig.attention_inputs();
        assert_eq!(inp.independent_sources, 9);
        // U=9 saturates the 0.4 term; K: price-action + flow families = 2
        // (no risk alert) -> 0.4 + 0.3*(2/3) + 0.3*(1/3) = 0.7.
        assert!((inp.raw_score() - 0.7).abs() < 1e-9);
        assert!((inp.polarity - 1.0).abs() < 1e-9);
    }

    #[test]
    fn heatmap_update_colors_active_cells() {
        let mut feed = ShadowFeed::with_scenario("semiconductor_surge").unwrap();
        let snaps = feed.next_tick();
        let samsung = snaps.iter().find(|s| s.symbol == "005930").unwrap();
        let ev = C10CellEvaluator::new();
        let sig = ev.evaluate_shadow(samsung);
        let mut hm = cockpit_core::Heatmap::new();
        let states = ev.update_heatmap(&mut hm, &sig);
        assert_eq!(states.len(), 10);
        assert!(states.iter().any(|s| s.attention_score > 0.0));
    }

    #[test]
    fn live_evaluation_uses_orderbook_ratio() {
        let ob = TossOrderbook {
            timestamp: None,
            currency: "KRW".into(),
            asks: vec![crate::rest::TossOrderbookEntry {
                price: "72100".into(),
                volume: "100".into(),
            }],
            bids: vec![crate::rest::TossOrderbookEntry {
                price: "72000".into(),
                volume: "200".into(),
            }],
        };
        let ev = C10CellEvaluator::new();
        let sig = ev.evaluate_live(LiveMarketInputs {
            orderbook: Some(ob),
            foreigner_net_buy: 1000,
            institution_streak: 3,
            program_net_buy: 500,
            volume_ratio: 3.5,
            last_price: 72000.0,
            vwap: 71000.0,
            warnings: Vec::new(),
            short_rate_pct: None,
        });
        assert!((sig.execution_strength - 200.0).abs() < 1e-9);
        assert!(sig.c10_06_execution_strength);
        assert!(sig.c10_04_institution_streak);
    }
}
