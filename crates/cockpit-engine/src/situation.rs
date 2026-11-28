//! Hourly situation-change tracker (design §6 hourly cadence, Wave 4).
//!
//! `compute_hourly_situation` diffs the current 100-cell heatmap against the
//! previous hour's snapshot and produces a deterministic [`HourlySituationReport`]:
//!
//! 1. **Regime** — [`MarketRegime`] (`RISK_ON`/`NEUTRAL`/`CAUTION`/`RISK_OFF`)
//!    classified from lit-cell polarity balance. `C01`/`C02`/`C09` bearish
//!    dominance escalates to [`MarketRegime::Caution`]/[`MarketRegime::RiskOff`];
//!    bullish dominance (incl. the C10 resonant-bullish cells) yields
//!    [`MarketRegime::RiskOn`].
//! 2. **Cell deltas** — newly lit (prev < 0.30 → curr >= 0.30), cooled
//!    (delta >= 0.15 down across lit cells), and polarity flips
//!    (`prev * curr < 0` with `|curr| >= 0.25`).
//! 3. **Sector shifts** — per-window `C01`..`C10` average score movement.
//! 4. **Holding alerts** — read-only Korean alert lines for registered
//!    holdings whose risk cells lit this hour.
//!
//! Zero order surface: every output is an informational report only.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use cockpit_core::Heatmap;
use serde::{Deserialize, Serialize};

use crate::timeline::KST_OFFSET_SEC;

/// Lit threshold: `attention_score >= 0.30` (design §3.1 amber band).
pub const LIT_THRESHOLD: f64 = 0.30;

/// Cooled-cell delta: a lit cell whose score dropped by at least this much.
pub const COOLED_DELTA: f64 = 0.15;

/// Polarity-flip magnitude: current polarity must reach at least this to
/// count as a flip.
pub const FLIP_MIN_ABS_POLARITY: f64 = 0.25;

/// The four market regimes (`"RISK_ON"|"NEUTRAL"|"CAUTION"|"RISK_OFF"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MarketRegime {
    /// Bullish dominance: risk appetite on.
    RiskOn,
    /// Balanced signals: neutral stance.
    Neutral,
    /// Bearish dominance in risk windows: caution.
    Caution,
    /// System-level bearish escalation: risk-off.
    RiskOff,
}

impl MarketRegime {
    /// DB/IPC string form.
    pub fn as_str(self) -> &'static str {
        match self {
            MarketRegime::RiskOn => "RISK_ON",
            MarketRegime::Neutral => "NEUTRAL",
            MarketRegime::Caution => "CAUTION",
            MarketRegime::RiskOff => "RISK_OFF",
        }
    }

    /// Parses a persisted/serialized regime string (`"RISK_ON"`, `"NEUTRAL"`,
    /// `"CAUTION"`, `"RISK_OFF"`).
    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s.trim() {
            "RISK_ON" => Some(MarketRegime::RiskOn),
            "NEUTRAL" => Some(MarketRegime::Neutral),
            "CAUTION" => Some(MarketRegime::Caution),
            "RISK_OFF" => Some(MarketRegime::RiskOff),
            _ => None,
        }
    }
}

/// One heatmap cell snapshot as stored for the next hourly diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellSnapshotEntry {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Korean title (catalog `title_ko`).
    pub title_ko: String,
    /// Attention score in `[0, 1]`.
    pub attention_score: f64,
    /// Polarity in `[-1, 1]`.
    pub polarity: f64,
    /// Independent sources (`U`).
    pub u: u32,
    /// Distinct categories (`K`).
    pub k: u32,
}

/// One cell-level change between the previous and current hour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellDeltaItem {
    /// Cell id.
    pub cell_id: String,
    /// Korean title.
    pub title_ko: String,
    /// Previous attention score.
    pub prev_score: f64,
    /// Current attention score.
    pub curr_score: f64,
    /// Previous polarity.
    pub prev_polarity: f64,
    /// Current polarity.
    pub curr_polarity: f64,
    /// Korean reason (why this cell is listed).
    pub reason_ko: String,
}

/// Per-window (`C01`..`C10`) average score movement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectorShift {
    /// Window id (`C01`..`C10`).
    pub category: String,
    /// Current average attention score over the window's lit cells.
    pub avg_score: f64,
    /// `avg_score - prev_avg_score` (prev 0.0 when previously unlit).
    pub delta_score: f64,
    /// `BULLISH` | `BEARISH` | `MIXED` from the lit cells' polarity balance.
    pub bias: String,
}

/// One evidence headline (source dedup/route metadata from the collector).
///
/// A pure DTO on the engine side: `cockpit-core` does not ship this type,
/// so new raw sources are ingested without touching the `main`-branch
/// `cockpit-core` public API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceHeadline {
    /// Source site id (`dart`, `naver_news`, ...).
    pub site_id: String,
    /// Headline title.
    pub title: String,
    /// Source URL.
    pub url: String,
    /// Published-at (RFC 3339 or raw source string).
    pub published_at: String,
    /// Route tier (`1`/`2`/`3`, empty when unset).
    pub route_tier: String,
    /// Quality score `0..=100` (dedup/official-source weighted).
    pub quality_score: u8,
    /// Polarity in `[-1, 1]` (negation-filtered).
    pub polarity: f64,
}

/// The hourly situation-change report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HourlySituationReport {
    /// ISO-8601 UTC instant of the evaluation.
    pub checked_at: String,
    /// KST hour bucket `YYYYMMDD-HH`.
    pub kst_hour_bucket: String,
    /// Current regime.
    pub regime: MarketRegime,
    /// Previous regime (when passed in).
    pub prev_regime: Option<MarketRegime>,
    /// `prev_regime` known and different from `regime`.
    pub regime_changed: bool,
    /// Cells with `attention_score >= 0.30`.
    pub lit_cells_count: usize,
    /// Average evidence quality score (passed through for the report).
    pub avg_quality_score: f64,
    /// Cells newly lit this hour.
    pub newly_lit: Vec<CellDeltaItem>,
    /// Lit cells that cooled by `>= 0.15`.
    pub cooled_cells: Vec<CellDeltaItem>,
    /// Cells whose polarity flipped sign (magnitude >= 0.25).
    pub polarity_flipped: Vec<CellDeltaItem>,
    /// Per-window average score movements.
    pub sector_shifts: Vec<SectorShift>,
    /// Korean alert lines for registered holdings.
    pub holding_alerts_ko: Vec<String>,
    /// Top evidence headlines (passed through, quality desc).
    pub top_evidence: Vec<EvidenceHeadline>,
    /// Korean one-paragraph situation summary.
    pub summary_ko: String,
    /// Full 100-cell snapshot for the next hourly diff.
    pub snapshot_cells: Vec<CellSnapshotEntry>,
}

/// Lit cells of the current heatmap with snapshot metadata.
fn snapshot_from_heatmap(
    heatmap: &Heatmap,
    titles: &HashMap<String, String>,
) -> Vec<CellSnapshotEntry> {
    let mut cells: Vec<CellSnapshotEntry> = Vec::new();
    for id in cockpit_core::CellId::all() {
        let Some(state) = heatmap.cell(id) else {
            continue;
        };
        let cell_id = id.to_string();
        let title_ko = titles.get(&cell_id).cloned().unwrap_or_default();
        cells.push(CellSnapshotEntry {
            cell_id,
            title_ko,
            attention_score: state.attention_score,
            polarity: state.polarity,
            u: state.independent_sources,
            k: state.categories,
        });
    }
    cells
}

/// Classifies the regime from the current lit-cell balance.
///
/// Rules (Wave 4 spec):
/// - any of `C01-08`/`C02-01`/`C04-04` polarity <= -0.50 → `RISK_OFF`
///   (system-risk escalation, mirroring [`crate::jev::judge`]);
/// - `C01`/`C02`/`C09` bearish-lit dominance (>= 2 or >= 50% of their lit
///   cells) → `CAUTION`;
/// - bullish dominance (`C10` resonant-bullish lit >= 2 or overall bullish
///   lit majority with no bearish escalation) → `RISK_ON`;
/// - otherwise `NEUTRAL`.
fn classify_regime(snapshots: &[CellSnapshotEntry]) -> MarketRegime {
    let lit: Vec<&CellSnapshotEntry> = snapshots
        .iter()
        .filter(|c| c.attention_score >= LIT_THRESHOLD)
        .collect();

    // System-risk escalation (C01-08 VIX / C02-01 geopolitics / C04-04 rates).
    let system_risk = lit
        .iter()
        .any(|c| c.polarity <= -0.50 && is_system_risk_cell(&c.cell_id));

    // Bearish dominance in the macro/geopolitics/disclosure windows.
    let guard_cells: Vec<&CellSnapshotEntry> = lit
        .iter()
        .copied()
        .filter(|c| {
            c.cell_id.starts_with("C01")
                || c.cell_id.starts_with("C02")
                || c.cell_id.starts_with("C09")
        })
        .collect();
    let guard_bearish: Vec<&CellSnapshotEntry> = guard_cells
        .iter()
        .copied()
        .filter(|c| c.polarity < 0.0)
        .collect();
    let guard_bearish_dominant = guard_bearish.len() >= 2
        || (guard_cells.len() >= 2 && guard_bearish.len() * 2 >= guard_cells.len());

    // Resonant-bullish: C10 flow/resonance cells lit with positive polarity.
    let c10_bullish = lit
        .iter()
        .filter(|c| c.cell_id.starts_with("C10") && c.polarity > 0.0)
        .count();
    let bullish_lit = lit.iter().filter(|c| c.polarity > 0.0).count();
    let bearish_lit = lit.iter().filter(|c| c.polarity < 0.0).count();
    let bullish_dominant = (c10_bullish >= 2
        || (bullish_lit >= 2 && bullish_lit > bearish_lit * 2))
        && !guard_bearish_dominant;

    if system_risk {
        MarketRegime::RiskOff
    } else if guard_bearish_dominant {
        MarketRegime::Caution
    } else if bullish_dominant {
        MarketRegime::RiskOn
    } else {
        MarketRegime::Neutral
    }
}

/// True for the jev system-risk cells (`C01-08`/`C02-01`/`C04-04`).
fn is_system_risk_cell(cell_id: &str) -> bool {
    cell_id == crate::jev::CELL_VIX
        || cell_id == crate::jev::CELL_GEOPOLITICS
        || cell_id == crate::jev::CELL_RATES
}

/// Classifies the current [`MarketRegime`] directly from the live [`Heatmap`].
pub fn classify_heatmap_regime(heatmap: &Heatmap) -> MarketRegime {
    let empty_titles = HashMap::new();
    let curr = snapshot_from_heatmap(heatmap, &empty_titles);
    classify_regime(&curr)
}

/// Builds a Korean reason line for a cell delta.
fn delta_reason_ko(kind: DeltaKind, e: &CellSnapshotEntry, prev: &CellSnapshotEntry) -> String {
    match kind {
        DeltaKind::NewlyLit => format!(
            "신규 점등: 점수 {:.2} → {:.2} ({})",
            prev.attention_score, e.attention_score, e.title_ko
        ),
        DeltaKind::Cooled => format!(
            "소등 진행: 점수 {:.2} → {:.2} ({})",
            prev.attention_score, e.attention_score, e.title_ko
        ),
        DeltaKind::Flip => format!(
            "극성 반전: {:+.2} → {:+.2} ({})",
            prev.polarity, e.polarity, e.title_ko
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeltaKind {
    NewlyLit,
    Cooled,
    Flip,
}

/// Diffs the previous snapshot against the current one.
fn diff_cells(
    prev: &[CellSnapshotEntry],
    curr: &[CellSnapshotEntry],
) -> (Vec<CellDeltaItem>, Vec<CellDeltaItem>, Vec<CellDeltaItem>) {
    let prev_map: HashMap<&str, &CellSnapshotEntry> =
        prev.iter().map(|c| (c.cell_id.as_str(), c)).collect();

    let mut newly_lit = Vec::new();
    let mut cooled = Vec::new();
    let mut flipped = Vec::new();

    for e in curr {
        let Some(p) = prev_map.get(e.cell_id.as_str()) else {
            // First observation: lit cells count as newly lit.
            if e.attention_score >= LIT_THRESHOLD {
                newly_lit.push(CellDeltaItem {
                    cell_id: e.cell_id.clone(),
                    title_ko: e.title_ko.clone(),
                    prev_score: 0.0,
                    curr_score: e.attention_score,
                    prev_polarity: 0.0,
                    curr_polarity: e.polarity,
                    reason_ko: format!(
                        "첫 관측 점등: 점수 {:.2} ({})",
                        e.attention_score, e.title_ko
                    ),
                });
            }
            continue;
        };

        let was_lit = p.attention_score >= LIT_THRESHOLD;
        let is_lit = e.attention_score >= LIT_THRESHOLD;

        if !was_lit && is_lit {
            newly_lit.push(CellDeltaItem {
                cell_id: e.cell_id.clone(),
                title_ko: e.title_ko.clone(),
                prev_score: p.attention_score,
                curr_score: e.attention_score,
                prev_polarity: p.polarity,
                curr_polarity: e.polarity,
                reason_ko: delta_reason_ko(DeltaKind::NewlyLit, e, p),
            });
        }

        // Cooled: was lit, stays lit-ish (or just dropped), and fell >= 0.15.
        if was_lit && p.attention_score - e.attention_score >= COOLED_DELTA {
            cooled.push(CellDeltaItem {
                cell_id: e.cell_id.clone(),
                title_ko: e.title_ko.clone(),
                prev_score: p.attention_score,
                curr_score: e.attention_score,
                prev_polarity: p.polarity,
                curr_polarity: e.polarity,
                reason_ko: delta_reason_ko(DeltaKind::Cooled, e, p),
            });
        }

        // Polarity flip: sign changed with meaningful magnitude.
        if p.polarity * e.polarity < 0.0 && e.polarity.abs() >= FLIP_MIN_ABS_POLARITY {
            flipped.push(CellDeltaItem {
                cell_id: e.cell_id.clone(),
                title_ko: e.title_ko.clone(),
                prev_score: p.attention_score,
                curr_score: e.attention_score,
                prev_polarity: p.polarity,
                curr_polarity: e.polarity,
                reason_ko: delta_reason_ko(DeltaKind::Flip, e, p),
            });
        }
    }

    // Deterministic order: cell id ascending.
    newly_lit.sort_by(|a, b| a.cell_id.cmp(&b.cell_id));
    cooled.sort_by(|a, b| a.cell_id.cmp(&b.cell_id));
    flipped.sort_by(|a, b| a.cell_id.cmp(&b.cell_id));
    (newly_lit, cooled, flipped)
}

/// Computes per-window (`C01`..`C10`) sector shifts between snapshots.
fn compute_sector_shifts(
    prev: &[CellSnapshotEntry],
    curr: &[CellSnapshotEntry],
) -> Vec<SectorShift> {
    let prev_map: HashMap<&str, &CellSnapshotEntry> =
        prev.iter().map(|c| (c.cell_id.as_str(), c)).collect();
    let mut shifts = Vec::new();

    for window in [
        "C01", "C02", "C03", "C04", "C05", "C06", "C07", "C08", "C09", "C10",
    ] {
        let lit: Vec<&CellSnapshotEntry> = curr
            .iter()
            .filter(|c| c.cell_id.starts_with(window) && c.attention_score >= LIT_THRESHOLD)
            .collect();
        if lit.is_empty() {
            let prev_lit: Vec<&CellSnapshotEntry> = prev
                .iter()
                .filter(|c| c.cell_id.starts_with(window) && c.attention_score >= LIT_THRESHOLD)
                .collect();
            if !prev_lit.is_empty() {
                let prev_avg =
                    prev_lit.iter().map(|c| c.attention_score).sum::<f64>() / prev_lit.len() as f64;
                if prev_avg >= LIT_THRESHOLD {
                    shifts.push(SectorShift {
                        category: window.to_string(),
                        avg_score: 0.0,
                        delta_score: -prev_avg,
                        bias: "BEARISH".to_string(),
                    });
                }
            }
            continue;
        }
        let avg_score = lit.iter().map(|c| c.attention_score).sum::<f64>() / lit.len() as f64;
        let prev_avg = {
            let scores: Vec<f64> = lit
                .iter()
                .filter_map(|c| prev_map.get(c.cell_id.as_str()))
                .map(|p| p.attention_score)
                .collect();
            if scores.is_empty() {
                0.0
            } else {
                scores.iter().sum::<f64>() / scores.len() as f64
            }
        };
        let bullish = lit.iter().filter(|c| c.polarity > 0.0).count();
        let bearish = lit.iter().filter(|c| c.polarity < 0.0).count();
        let bias = if bullish > bearish {
            "BULLISH"
        } else if bearish > bullish {
            "BEARISH"
        } else {
            "MIXED"
        };
        shifts.push(SectorShift {
            category: window.to_string(),
            avg_score,
            delta_score: avg_score - prev_avg,
            bias: bias.to_string(),
        });
    }
    shifts
}

/// Builds Korean alert lines for holdings whose risk cells are lit.
fn holding_alerts(heatmap: &Heatmap, holdings: &[(String, String, Vec<String>)]) -> Vec<String> {
    let mut alerts = Vec::new();
    for (ticker, name_ko, risk_cells) in holdings {
        let lit: Vec<&String> = risk_cells
            .iter()
            .filter(|c| crate::recommender::risk_cell_alerting(heatmap, c))
            .collect();
        if lit.is_empty() {
            continue;
        }
        let cells: Vec<&str> = lit.iter().map(|c| c.as_str()).collect();
        let any_mine = cells.iter().any(|c| *c == "C09-06" || *c == "C09-07");
        let line = if any_mine {
            format!(
                "[긴급] {name_ko}({ticker}): 지뢰 셀 점등({}) — 신규 매수 금지, 청산 검토 경보",
                cells.join(", ")
            )
        } else {
            format!(
                "[주의] {name_ko}({ticker}): 위험 셀 점등({}) — 경계 유지, 비중 점검",
                cells.join(", ")
            )
        };
        alerts.push(line);
    }
    alerts.sort();
    alerts
}

/// KST hour bucket `YYYYMMDD-HH` for the report timestamp.
fn kst_hour_bucket(now: DateTime<Utc>) -> String {
    let offset = FixedOffset::east_opt(KST_OFFSET_SEC).expect("fixed offset +9h");
    let kst = now.with_timezone(&offset);
    format!(
        "{:04}{:02}{:02}-{:02}",
        kst.year(),
        kst.month(),
        kst.day(),
        kst.hour()
    )
}

/// Builds the Korean one-paragraph situation summary.
#[allow(clippy::too_many_arguments)] // flat summary builder combining sections already validated in compute_hourly_situation
fn build_summary_ko(
    regime: MarketRegime,
    regime_changed: bool,
    prev_regime: Option<MarketRegime>,
    lit_cells_count: usize,
    newly_lit: &[CellDeltaItem],
    cooled: &[CellDeltaItem],
    flipped: &[CellDeltaItem],
    shifts: &[SectorShift],
) -> String {
    let regime_ko = match regime {
        MarketRegime::RiskOn => "RISK_ON(위험선호)",
        MarketRegime::Neutral => "NEUTRAL(중립)",
        MarketRegime::Caution => "CAUTION(주의)",
        MarketRegime::RiskOff => "RISK_OFF(위험회피)",
    };
    let change_ko = if regime_changed {
        let prev_ko = prev_regime
            .map(|r| match r {
                MarketRegime::RiskOn => "RISK_ON",
                MarketRegime::Neutral => "NEUTRAL",
                MarketRegime::Caution => "CAUTION",
                MarketRegime::RiskOff => "RISK_OFF",
            })
            .unwrap_or("-");
        format!(" 정세가 {prev_ko} → {regime_ko}(으)로 전환되었습니다.")
    } else {
        format!(" 정세는 {regime_ko}를 유지합니다.")
    };

    let new_ko = if newly_lit.is_empty() {
        "신규 점등 없음".to_string()
    } else {
        let names: Vec<&str> = newly_lit
            .iter()
            .map(|d| d.cell_id.as_str())
            .take(3)
            .collect();
        format!("신규 점등 {}개({})", newly_lit.len(), names.join(", "))
    };
    let cool_ko = if cooled.is_empty() {
        String::new()
    } else {
        format!(" 소등 진행 {}개", cooled.len())
    };
    let flip_ko = if flipped.is_empty() {
        String::new()
    } else {
        format!(" 극성 반전 {}개", flipped.len())
    };
    let sector_ko = if shifts.is_empty() {
        String::new()
    } else {
        let mut notable: Vec<String> = Vec::new();
        for s in shifts.iter().take(3) {
            notable.push(format!("{} {}", s.category, s.bias));
        }
        format!(" 섹터 이동: {}", notable.join(", "))
    };

    format!(
        "[1시간 정세] 점등 셀 {lit_cells_count}개.{change_ko} {new_ko}{cool_ko}{flip_ko}.{sector_ko}"
    )
}

/// Computes the hourly situation report deterministically.
///
/// `prev_cells`/`prev_regime` come from the previous hour's report
/// (`snapshot_cells`/`regime`); passing `None` treats every currently lit
/// cell as newly lit (first observation of the day).
#[allow(clippy::too_many_arguments)]
pub fn compute_hourly_situation(
    prev_cells: Option<&[CellSnapshotEntry]>,
    prev_regime: Option<MarketRegime>,
    heatmap: &Heatmap,
    cell_titles: &HashMap<String, String>,
    top_evidence: Vec<EvidenceHeadline>,
    holding_tickers: &[(String, String, Vec<String>)],
    avg_quality_score: f64,
    now: chrono::DateTime<chrono::Utc>,
) -> HourlySituationReport {
    let curr = snapshot_from_heatmap(heatmap, cell_titles);
    let regime = classify_regime(&curr);
    let regime_changed = prev_regime.is_some_and(|p| p != regime);
    let (newly_lit, cooled_cells, polarity_flipped) = match prev_cells {
        Some(prev) => diff_cells(prev, &curr),
        None => diff_cells(&[], &curr),
    };
    let sector_shifts = compute_sector_shifts(prev_cells.unwrap_or(&[]), &curr);
    let holding_alerts_ko = holding_alerts(heatmap, holding_tickers);
    let lit_cells_count = curr
        .iter()
        .filter(|c| c.attention_score >= LIT_THRESHOLD)
        .count();
    let summary_ko = build_summary_ko(
        regime,
        regime_changed,
        prev_regime,
        lit_cells_count,
        &newly_lit,
        &cooled_cells,
        &polarity_flipped,
        &sector_shifts,
    );

    HourlySituationReport {
        checked_at: now.to_rfc3339(),
        kst_hour_bucket: kst_hour_bucket(now),
        regime,
        prev_regime,
        regime_changed,
        lit_cells_count,
        avg_quality_score,
        newly_lit,
        cooled_cells,
        polarity_flipped,
        sector_shifts,
        holding_alerts_ko,
        top_evidence,
        summary_ko,
        snapshot_cells: curr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn titles() -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("C03-02".to_string(), "HBM·DRAM 가격".to_string());
        m.insert("C01-08".to_string(), "VIX·신용스프레드".to_string());
        m.insert("C02-01".to_string(), "중동·호르무즈".to_string());
        m.insert("C09-06".to_string(), "유증·CB·BW (지뢰)".to_string());
        m.insert("C10-06".to_string(), "체결강도 120%+".to_string());
        m.insert("C10-07".to_string(), "거래대금 3x+ 폭증".to_string());
        m
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-27T03:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn empty_report(heatmap: &Heatmap) -> HourlySituationReport {
        compute_hourly_situation(None, None, heatmap, &titles(), Vec::new(), &[], 80.0, now())
    }

    #[test]
    fn regime_string_round_trip() {
        assert_eq!(MarketRegime::RiskOn.as_str(), "RISK_ON");
        assert_eq!(MarketRegime::Neutral.as_str(), "NEUTRAL");
        assert_eq!(MarketRegime::Caution.as_str(), "CAUTION");
        assert_eq!(MarketRegime::RiskOff.as_str(), "RISK_OFF");
        let json = serde_json::to_string(&MarketRegime::RiskOff).unwrap();
        assert_eq!(json, r#""RISK_OFF""#);
        let back: MarketRegime = serde_json::from_str(&json).unwrap();
        assert_eq!(back, MarketRegime::RiskOff);
    }

    #[test]
    fn empty_heatmap_is_neutral_with_no_lit_cells() {
        let hm = Heatmap::new();
        let r = empty_report(&hm);
        assert_eq!(r.regime, MarketRegime::Neutral);
        assert_eq!(r.lit_cells_count, 0);
        assert!(
            r.newly_lit.is_empty() && r.cooled_cells.is_empty() && r.polarity_flipped.is_empty()
        );
        assert!(r.sector_shifts.is_empty());
        assert!(r.holding_alerts_ko.is_empty());
        assert_eq!(r.snapshot_cells.len(), 100);
        assert!(!r.regime_changed);
        assert!(r.prev_regime.is_none());
    }

    #[test]
    fn hour_bucket_uses_kst() {
        // 03:00 UTC = 12:00 KST.
        let r = empty_report(&Heatmap::new());
        assert_eq!(r.kst_hour_bucket, "20261127-12");
        assert!(r.checked_at.contains("2026-11-27T03:00:00"));
    }

    #[test]
    fn first_observation_counts_lit_cells_as_newly_lit() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.6);
        upd(&mut hm, "C10-06", 3, 2, 1, 0.4);
        let r = empty_report(&hm);
        assert_eq!(r.newly_lit.len(), 2, "{:?}", r.newly_lit);
        assert!(r.newly_lit.iter().all(|d| d.title_ko != String::new()));
        assert_eq!(r.lit_cells_count, 2);
    }

    #[test]
    fn detects_newly_lit_cooled_and_flip() {
        let mut hm = Heatmap::new();
        // C03-02: was 0.36 lit, now 0.72 → cooled? No: rising. Newly? No (was lit).
        // Build prev snapshot: C03-02 lit 0.36, C10-06 lit 0.44, C10-07 dark.
        let mut prev_hm = Heatmap::new();
        upd(&mut prev_hm, "C03-02", 2, 1, 1, 0.5); // 0.4*0.4+0.3/3+0.3/3 = 0.36
        upd(&mut prev_hm, "C10-06", 5, 0, 0, 0.3); // 0.40
        let prev = compute_hourly_situation(
            None,
            None,
            &prev_hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        )
        .snapshot_cells;

        // Now: C03-02 cools to 0.20, C10-07 newly lights, C10-06 flips negative.
        upd(&mut hm, "C03-02", 1, 1, 0, 0.5); // 0.4*0.2+0.1+0 = 0.18... use exact inputs
                                              // Recompute: U=1 → 0.4*0.2=0.08; K=1 → 0.1; V=0 → 0.0 → 0.18 (< 0.36-0.15)
        upd(&mut hm, "C10-07", 5, 3, 3, 0.6); // 1.0 lit
        upd(&mut hm, "C10-06", 5, 0, 0, -0.8); // flip 0.3 → -0.8

        let r = compute_hourly_situation(
            Some(&prev),
            Some(MarketRegime::Neutral),
            &hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        );
        assert!(
            r.newly_lit.iter().any(|d| d.cell_id == "C10-07"),
            "{:?}",
            r.newly_lit
        );
        assert!(
            r.cooled_cells.iter().any(|d| d.cell_id == "C03-02"),
            "cooled: {:?}",
            r.cooled_cells
        );
        assert!(
            r.polarity_flipped.iter().any(|d| d.cell_id == "C10-06"),
            "flipped: {:?}",
            r.polarity_flipped
        );
    }

    #[test]
    fn c01_c02_c09_bearish_dominance_yields_caution() {
        let mut hm = Heatmap::new();
        // C01-08 VIX bearish lit, C02-01 geopolitics bearish lit → dominance.
        // (polarity > -0.50: 시스템 리스크 강등이 아니라 주의 수준)
        upd(&mut hm, "C01-08", 5, 2, 1, -0.4);
        upd(&mut hm, "C02-01", 5, 2, 1, -0.45);
        let r = empty_report(&hm);
        assert_eq!(r.regime, MarketRegime::Caution, "{}", r.summary_ko);
    }

    #[test]
    fn system_risk_cell_strong_negative_yields_risk_off() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C01-08", 5, 3, 3, -0.8); // VIX polarity <= -0.50
        let r = empty_report(&hm);
        assert_eq!(r.regime, MarketRegime::RiskOff);
    }

    #[test]
    fn c09_bearish_pair_also_cautions() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 1, -0.6);
        upd(&mut hm, "C09-08", 5, 2, 1, -0.4);
        let r = empty_report(&hm);
        assert_eq!(r.regime, MarketRegime::Caution);
    }

    #[test]
    fn resonant_bullish_c10_yields_risk_on() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C10-06", 5, 3, 2, 0.7);
        upd(&mut hm, "C10-07", 5, 3, 2, 0.8);
        let r = empty_report(&hm);
        assert_eq!(r.regime, MarketRegime::RiskOn, "{}", r.summary_ko);
    }

    #[test]
    fn regime_change_is_flagged() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C10-06", 5, 3, 2, 0.7);
        upd(&mut hm, "C10-07", 5, 3, 2, 0.8);
        let r = compute_hourly_situation(
            None,
            Some(MarketRegime::Neutral),
            &hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        );
        assert!(r.regime_changed);
        assert_eq!(r.prev_regime, Some(MarketRegime::Neutral));
    }

    #[test]
    fn holding_alert_lines_include_mine_urgency() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C09-06", 5, 2, 2, -0.9);
        upd(&mut hm, "C01-03", 5, 2, 1, -0.7);
        let holdings = vec![
            (
                "035720".to_string(),
                "카카오".to_string(),
                vec!["C09-06".to_string()],
            ),
            (
                "005930".to_string(),
                "삼성전자".to_string(),
                vec!["C01-03".to_string()],
            ),
            (
                "999999".to_string(),
                "무신호".to_string(),
                vec!["C05-01".to_string()],
            ),
        ];
        let hm_snapshot = hm;
        let r = compute_hourly_situation(
            None,
            None,
            &hm_snapshot,
            &titles(),
            Vec::new(),
            &holdings,
            80.0,
            now(),
        );
        assert_eq!(r.holding_alerts_ko.len(), 2, "{:?}", r.holding_alerts_ko);
        assert!(r.holding_alerts_ko[0].starts_with("[긴급]"));
        assert!(r.holding_alerts_ko[0].contains("카카오"));
        assert!(r.holding_alerts_ko[1].starts_with("[주의]"));
    }

    #[test]
    fn sector_shifts_report_bias_and_delta() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.6);
        let r = empty_report(&hm);
        let s = r.sector_shifts.iter().find(|s| s.category == "C03");
        assert!(s.is_some(), "{:?}", r.sector_shifts);
        let s = s.unwrap();
        assert_eq!(s.bias, "BULLISH");
        assert!(s.avg_score > 0.0);
    }

    #[test]
    fn summary_ko_mentions_regime_and_lit_count() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C10-06", 5, 3, 2, 0.7);
        upd(&mut hm, "C10-07", 5, 3, 2, 0.8);
        let r = compute_hourly_situation(
            None,
            Some(MarketRegime::Neutral),
            &hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        );
        assert!(r.summary_ko.contains("RISK_ON"));
        assert!(r.summary_ko.contains("점등 셀 2개"));
        assert!(r.summary_ko.contains("전환"));
    }

    #[test]
    fn evidence_passes_through() {
        let hm = Heatmap::new();
        let evidence = vec![EvidenceHeadline {
            site_id: "dart".to_string(),
            title: "단일판매·공급계약체결".to_string(),
            url: "https://dart.fss.or.kr/...".to_string(),
            published_at: "2026-11-27T09:00:00+09:00".to_string(),
            route_tier: "1".to_string(),
            quality_score: 90,
            polarity: 0.6,
        }];
        let r = compute_hourly_situation(
            None,
            None,
            &hm,
            &titles(),
            evidence.clone(),
            &[],
            90.0,
            now(),
        );
        assert_eq!(r.top_evidence.len(), 1);
        assert_eq!(r.top_evidence[0], evidence[0]);
        assert!((r.avg_quality_score - 90.0).abs() < 1e-9);
    }

    #[test]
    fn snapshot_round_trips_into_next_diff() {
        let mut hm = Heatmap::new();
        upd(&mut hm, "C03-02", 5, 3, 2, 0.6);
        let first = empty_report(&hm);
        assert_eq!(first.snapshot_cells.len(), 100);

        // Next hour: the cell cools below the lit threshold by >= 0.15.
        upd(&mut hm, "C03-02", 1, 0, 0, 0.6); // 0.08
        let second = compute_hourly_situation(
            Some(&first.snapshot_cells),
            Some(first.regime),
            &hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        );
        // Dropped 0.72 → 0.08 (>= 0.15): reported as cooled.
        assert!(
            second.cooled_cells.iter().any(|d| d.cell_id == "C03-02"),
            "{:?}",
            second.cooled_cells
        );
    }

    #[test]
    fn extinguished_sector_reports_negative_prev_avg_delta() {
        let mut prev_hm = Heatmap::new();
        upd(&mut prev_hm, "C03-02", 5, 3, 2, 0.6); // 0.4 + 0.3 + 0.2 = 0.90 >= 0.30
        let prev = empty_report(&prev_hm);
        let prev_c03 = prev
            .sector_shifts
            .iter()
            .find(|s| s.category == "C03")
            .unwrap();
        let prev_avg = prev_c03.avg_score;
        assert!(prev_avg >= 0.30);

        // Next hour: all C03 cells extinguished (score 0.0).
        let curr_hm = Heatmap::new();
        let curr = compute_hourly_situation(
            Some(&prev.snapshot_cells),
            Some(prev.regime),
            &curr_hm,
            &titles(),
            Vec::new(),
            &[],
            80.0,
            now(),
        );
        let shift = curr
            .sector_shifts
            .iter()
            .find(|s| s.category == "C03")
            .expect("extinguished C03 sector must still be reported in sector_shifts");
        assert!((shift.avg_score - 0.0).abs() < 1e-9);
        assert!((shift.delta_score + prev_avg).abs() < 1e-9);
    }
}
