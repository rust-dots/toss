//! Watchlist holding risk surveillance (contracts §3 `user_watchlist_holdings`,
//! §6.1 `watchlist_alert`).
//!
//! Alert levels escalate on lit risk cells:
//! `NONE` → `WATCH` (1 cell) → `WARN` (2 cells) → `ALERT` (≥ 3 cells or any
//! mine cell). A replace hint names a sector sibling or the passed
//! leader/ETF when risk is live.

use cockpit_core::Heatmap;
use serde::{Deserialize, Serialize};

use crate::recommender::risk_cell_alerting;

/// Watchlist alert evaluation for one holding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchlistAlertEval {
    /// 6-digit short code.
    pub ticker: String,
    /// Risk cells currently alerting.
    pub risk_cells_alerting: Vec<String>,
    /// `NONE` | `WATCH` | `WARN` | `ALERT`.
    pub alert_level: String,
    /// Highest-priority alerting cell (attention desc), if any.
    pub last_alert_cell: Option<String>,
    /// Suggested rotation target, if any.
    pub replace_hint_ticker: Option<String>,
    /// Korean reason for the replace hint.
    pub replace_hint_reason: Option<String>,
}

/// Evaluates holding risk cells against the live heatmap.
///
/// `best_etf_or_leader` names the replacement candidate (a 0%-commission
/// sector ETF or a 1조+ leader) surfaced when risk fires.
pub fn evaluate_holding_risks(
    ticker: &crate::recommender::TickerMapEntry,
    heatmap: &Heatmap,
    best_etf_or_leader: Option<&str>,
) -> WatchlistAlertEval {
    let mut alerting: Vec<(f64, String)> = ticker
        .risk_cells
        .iter()
        .filter(|c| risk_cell_alerting(heatmap, c))
        .filter_map(|c| {
            c.parse::<cockpit_core::CellId>()
                .ok()
                .and_then(|id| heatmap.cell(id))
                .map(|s| (s.attention_score, c.clone()))
        })
        .collect();
    alerting.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });

    let cells: Vec<String> = alerting.iter().map(|(_, c)| c.clone()).collect();
    let n = cells.len();

    let any_mine = cells.iter().any(|c| c == "C09-06" || c == "C09-07");
    let level = if n >= 3 || any_mine {
        "ALERT"
    } else if n == 2 {
        "WARN"
    } else if n == 1 {
        "WATCH"
    } else {
        "NONE"
    };

    let (replace_hint_ticker, replace_hint_reason) = if n == 0 {
        (None, None)
    } else {
        match best_etf_or_leader {
            Some(target) if !target.is_empty() && target != ticker.ticker => (
                Some(target.to_string()),
                Some(format!(
                    "위험 셀 점등({}): {}(으)로 갈아타기 고려",
                    cells.join(", "),
                    target
                )),
            ),
            _ => (None, None),
        }
    };

    WatchlistAlertEval {
        ticker: ticker.ticker.clone(),
        risk_cells_alerting: cells,
        alert_level: level.to_string(),
        last_alert_cell: alerting.first().map(|(_, c)| c.clone()),
        replace_hint_ticker,
        replace_hint_reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recommender::TickerMapEntry;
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

    fn holding(ticker: &str, risk: &[&str]) -> TickerMapEntry {
        TickerMapEntry {
            ticker: ticker.into(),
            name_ko: "테스트".into(),
            kind: "EQUITY".into(),
            sector_window: "C03".into(),
            bullish_cells: vec!["C03-01".into()],
            risk_cells: risk.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn no_lit_cells_is_none() {
        let hm = Heatmap::new();
        let e = holding("005930", &["C01-03", "C02-03"]);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "NONE");
        assert!(ev.risk_cells_alerting.is_empty());
        assert!(ev.replace_hint_ticker.is_none());
        assert!(ev.last_alert_cell.is_none());
    }

    #[test]
    fn one_cell_watches_two_warns_three_alerts() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        let e = holding("005930", &["C01-03", "C02-03", "C02-08"]);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "WATCH");
        assert_eq!(ev.last_alert_cell.as_deref(), Some("C01-03"));

        upd(&mut hm, "C02-03", 5, 2, 1, -0.5);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "WARN");
        assert_eq!(ev.risk_cells_alerting.len(), 2);

        upd(&mut hm, "C02-08", 5, 2, 1, -0.4);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "ALERT");
        assert_eq!(ev.replace_hint_ticker.as_deref(), Some("091160"));
        assert!(ev.replace_hint_reason.unwrap().contains("갈아타기"));
    }

    #[test]
    fn mine_cell_immediately_alerts() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 2, -0.9);
        let e = holding("035720", &["C09-06"]);
        let ev = evaluate_holding_risks(&e, &hm, None);
        assert_eq!(ev.alert_level, "ALERT");
        assert!(ev.risk_cells_alerting.contains(&"C09-06".to_string()));
        // No replacement candidate passed ⇒ no hint.
        assert!(ev.replace_hint_ticker.is_none());
    }

    #[test]
    fn positive_polarity_cells_do_not_alert() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 2, 0.6);
        let e = holding("005930", &["C01-03"]);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "NONE");
    }

    #[test]
    fn hint_self_is_suppressed() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-03", 5, 2, 1, -0.8);
        let e = holding("091160", &["C01-03"]);
        let ev = evaluate_holding_risks(&e, &hm, Some("091160"));
        assert_eq!(ev.alert_level, "WATCH");
        assert!(ev.replace_hint_ticker.is_none());
    }

    #[test]
    fn unknown_cell_strings_are_ignored() {
        let e = holding("005930", &["C99-99"]);
        let ev = evaluate_holding_risks(&e, &Heatmap::new(), Some("091160"));
        assert_eq!(ev.alert_level, "NONE");
    }
}
