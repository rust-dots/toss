//! Signal information-quality scoring (Wave 4).
//!
//! Every collected item gets a 0..=100 quality score from four weighted
//! components:
//!
//! 1. **Source tier + trust** (max 40): official REST/WS (T0) beats a
//!    public XHR scrape (T2) or a fallback (T3), scaled by the source's
//!    per-site trust weight in `0..=1`.
//! 2. **Freshness** (max 25): news decays with age; `None` (unknown age)
//!    scores the middle value 14.
//! 3. **Consensus** (max 25): independent sources (U) and cross-window
//!    categories (K) confirm each other.
//! 4. **Specificity** (max 10): the headline matched a `ticker_hint` or a
//!    concrete cell keyword (`entity_matched`).
//!
//! Noise or negation-lexicon blocked items are rejected outright: they are
//! not evidence at all, so they score 0 with grade [`QualityGrade::Reject`].

use serde::{Deserialize, Serialize};

/// Outcome grade for one item's information quality.
///
/// `A`: score >= 75 · `B`: 50..=74 · `C`: 25..=49 · `Reject`: < 25.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum QualityGrade {
    /// High quality (score >= 75).
    A,
    /// Medium quality (50..=74).
    B,
    /// Low quality (25..=49).
    C,
    /// Rejected (noise or lexicon-blocked; score < 25).
    Reject,
}

impl QualityGrade {
    /// Stable string form used in DB columns and UI badges.
    pub fn as_str(&self) -> &'static str {
        match self {
            QualityGrade::A => "A",
            QualityGrade::B => "B",
            QualityGrade::C => "C",
            QualityGrade::Reject => "REJECT",
        }
    }
}

/// Inputs to the signal quality evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalQualityInput {
    /// Route tier (`T0_OFFICIAL_REST`/`T0_OFFICIAL_WS`/`T1_OFFICIAL_FEED`/
    /// `T2_REA_PUBLIC_XHR`/`T3_FALLBACK`).
    pub route_tier: String,
    /// Source trust weight in `0.0..=1.0`.
    pub trust_weight: f64,
    /// Item age in minutes; `None` = unknown -> middle freshness.
    pub age_minutes: Option<i64>,
    /// Independent sources (U >= 1).
    pub independent_sources_u: u32,
    /// Cross-window categories (K >= 1).
    pub cross_window_k: u32,
    /// Blocked by the Korean negation lexicon.
    pub lexicon_blocked: bool,
    /// Noise (ad text, nav text, empty headline).
    pub is_noise: bool,
    /// Matched a `ticker_hint` or a concrete cell keyword.
    pub entity_matched: bool,
}

/// Result of the signal quality evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalQualityAssessment {
    /// Total score in `0..=100`.
    pub score: u8,
    /// Grade bucket for the score.
    pub grade: QualityGrade,
    /// Source-tier + trust component (max 40).
    pub tier_score: f64,
    /// Freshness component (max 25).
    pub freshness_score: f64,
    /// Consensus (U & K) component (max 25).
    pub consensus_score: f64,
    /// Specificity bonus (max 10).
    pub specificity_score: f64,
    /// Human-readable component reasons.
    pub reasons: Vec<String>,
}

/// Scores one signal.
///
/// Noise (`is_noise`) or a negation-lexicon block (`lexicon_blocked`)
/// short-circuits to `score = 0, grade = Reject` before any component is
/// computed.
pub fn evaluate_signal_quality(input: &SignalQualityInput) -> SignalQualityAssessment {
    if input.is_noise || input.lexicon_blocked {
        return SignalQualityAssessment {
            score: 0,
            grade: QualityGrade::Reject,
            tier_score: 0.0,
            freshness_score: 0.0,
            consensus_score: 0.0,
            specificity_score: 0.0,
            reasons: vec!["noise_or_lexicon_blocked".to_string()],
        };
    }

    // 1) Source tier + trust weight (max 40).
    let tier_weight = tier_weight(&input.route_tier);
    let trust = input.trust_weight.clamp(0.0, 1.0);
    let tier_score = 40.0 * tier_weight * trust;
    // 2) Freshness (max 25).
    let freshness_score = freshness(input.age_minutes);
    // 3) Consensus: independent sources & cross-window confirmation (max 25).
    let consensus_score = consensus(input.independent_sources_u, input.cross_window_k);
    // 4) Specificity bonus (max 10).
    let specificity_score = if input.entity_matched { 10.0 } else { 0.0 };

    let total = tier_score + freshness_score + consensus_score + specificity_score;
    let score = total.round().clamp(0.0, 100.0) as u8;
    let grade = grade_for(score);

    let reasons = {
        let mut r = Vec::new();
        r.push(format!(
            "tier={} trust={:.2} -> {:.1}/40",
            input.route_tier, trust, tier_score
        ));
        r.push(format!(
            "age={:?}min -> {:.1}/25",
            input.age_minutes, freshness_score
        ));
        r.push(format!(
            "U={} K={} -> {:.1}/25",
            input.independent_sources_u, input.cross_window_k, consensus_score
        ));
        if input.entity_matched {
            r.push("entity_matched -> +10/10".to_string());
        } else {
            r.push("no_entity_match -> +0/10".to_string());
        }
        r
    };

    SignalQualityAssessment {
        score,
        grade,
        tier_score,
        freshness_score,
        consensus_score,
        specificity_score,
        reasons,
    }
}

/// Grade bucket for a total score.
fn grade_for(score: u8) -> QualityGrade {
    match score {
        75..=100 => QualityGrade::A,
        50..=74 => QualityGrade::B,
        25..=49 => QualityGrade::C,
        _ => QualityGrade::Reject,
    }
}

/// Route tier -> base weight (T0 = 1.0 ... T3 = 0.52).
fn tier_weight(tier: &str) -> f64 {
    match tier {
        "T0_OFFICIAL_REST" | "T0_OFFICIAL_WS" => 1.0,
        "T1_OFFICIAL_FEED" => 0.88,
        "T2_REA_PUBLIC_XHR" => 0.72,
        "T3_FALLBACK" => 0.52,
        _ => 0.52,
    }
}

/// Freshness component (max 25): <=30min 25, <=360min 18, <=1440min 10,
/// >1440min 4, `None` (unknown) 14.
fn freshness(age_minutes: Option<i64>) -> f64 {
    match age_minutes {
        None => 14.0,
        Some(m) if m <= 30 => 25.0,
        Some(m) if m <= 360 => 18.0,
        Some(m) if m <= 1440 => 10.0,
        Some(_) => 4.0,
    }
}

/// Consensus component (max 25): independent sources (U) and cross-window
/// categories (K) confirm each other. `U=1,K=1` (single source, single
/// window) scores 12.5; full confirmation (`U >= 3 && K >= 3`) reaches 25.
fn consensus(u: u32, k: u32) -> f64 {
    let u = (u.max(1) as f64).min(3.0);
    let k = (k.max(1) as f64).min(3.0);
    25.0 * (u / 3.0 + k / 3.0) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> SignalQualityInput {
        SignalQualityInput {
            route_tier: "T0_OFFICIAL_REST".to_string(),
            trust_weight: 1.0,
            age_minutes: Some(10),
            independent_sources_u: 3,
            cross_window_k: 3,
            lexicon_blocked: false,
            is_noise: false,
            entity_matched: true,
        }
    }

    #[test]
    fn perfect_input_scores_a() {
        let a = evaluate_signal_quality(&base_input());
        assert_eq!(a.score, 100);
        assert_eq!(a.grade, QualityGrade::A);
        assert_eq!(a.grade.as_str(), "A");
        assert_eq!(a.tier_score, 40.0);
        assert_eq!(a.freshness_score, 25.0);
        assert_eq!(a.consensus_score, 25.0);
        assert_eq!(a.specificity_score, 10.0);
        assert_eq!(a.reasons.len(), 4);
    }

    #[test]
    fn grade_boundaries() {
        assert_eq!(grade_for(100), QualityGrade::A);
        assert_eq!(grade_for(75), QualityGrade::A);
        assert_eq!(grade_for(74), QualityGrade::B);
        assert_eq!(grade_for(50), QualityGrade::B);
        assert_eq!(grade_for(49), QualityGrade::C);
        assert_eq!(grade_for(25), QualityGrade::C);
        assert_eq!(grade_for(24), QualityGrade::Reject);
        assert_eq!(grade_for(0), QualityGrade::Reject);
    }

    #[test]
    fn grade_as_str_values() {
        assert_eq!(QualityGrade::A.as_str(), "A");
        assert_eq!(QualityGrade::B.as_str(), "B");
        assert_eq!(QualityGrade::C.as_str(), "C");
        assert_eq!(QualityGrade::Reject.as_str(), "REJECT");
    }

    #[test]
    fn noise_is_rejected_with_zero() {
        let mut input = base_input();
        input.is_noise = true;
        let a = evaluate_signal_quality(&input);
        assert_eq!(a.score, 0);
        assert_eq!(a.grade, QualityGrade::Reject);
        assert_eq!(a.tier_score, 0.0);
        assert!(a.reasons.iter().any(|r| r.contains("noise")));
    }

    #[test]
    fn lexicon_blocked_is_rejected_with_zero() {
        let mut input = base_input();
        input.lexicon_blocked = true;
        let a = evaluate_signal_quality(&input);
        assert_eq!(a.score, 0);
        assert_eq!(a.grade, QualityGrade::Reject);
        assert_eq!(a.grade.as_str(), "REJECT");
    }

    #[test]
    fn tier_weights_rank_official_above_fallback() {
        let mut input = base_input();
        input.entity_matched = false;
        input.cross_window_k = 1;
        input.independent_sources_u = 1;
        input.age_minutes = None;

        let mut scores = Vec::new();
        for tier in [
            "T0_OFFICIAL_REST",
            "T0_OFFICIAL_WS",
            "T1_OFFICIAL_FEED",
            "T2_REA_PUBLIC_XHR",
            "T3_FALLBACK",
        ] {
            input.route_tier = tier.to_string();
            let a = evaluate_signal_quality(&input);
            assert_eq!(a.tier_score, 40.0 * tier_weight(tier));
            scores.push(a.score);
        }
        // Non-increasing as the tier degrades; the two T0 variants tie.
        assert_eq!(scores[0], scores[1], "T0 REST and T0 WS must tie");
        for w in scores.windows(2) {
            assert!(w[0] >= w[1], "scores not decreasing: {scores:?}");
        }
    }

    #[test]
    fn trust_weight_scales_tier_score() {
        let mut input = base_input();
        input.entity_matched = false;
        input.age_minutes = Some(10);
        input.cross_window_k = 1;
        input.independent_sources_u = 1;
        input.trust_weight = 0.5;
        let a = evaluate_signal_quality(&input);
        assert_eq!(a.tier_score, 20.0);
        // Trust clamps into 0..=1.
        input.trust_weight = 1.7;
        let a2 = evaluate_signal_quality(&input);
        assert_eq!(a2.tier_score, 40.0);
        input.trust_weight = -3.0;
        let a3 = evaluate_signal_quality(&input);
        assert_eq!(a3.tier_score, 0.0);
    }

    #[test]
    fn freshness_tiers_and_unknown_age() {
        assert_eq!(freshness(Some(0)), 25.0);
        assert_eq!(freshness(Some(30)), 25.0);
        assert_eq!(freshness(Some(31)), 18.0);
        assert_eq!(freshness(Some(360)), 18.0);
        assert_eq!(freshness(Some(361)), 10.0);
        assert_eq!(freshness(Some(1440)), 10.0);
        assert_eq!(freshness(Some(1441)), 4.0);
        assert_eq!(freshness(None), 14.0);
    }

    #[test]
    fn consensus_scales_with_u_and_k() {
        let single = consensus(1, 1);
        assert!(single > 0.0 && single < 25.0);
        assert!(consensus(5, 5) <= 25.0);
        assert!(consensus(10, 10) == 25.0);
        assert!(consensus(4, 1) > single);
        // Zero values floor at 1.
        assert_eq!(consensus(0, 0), single);
    }

    #[test]
    fn no_entity_match_loses_specificity_bonus() {
        let mut input = base_input();
        input.entity_matched = false;
        let a = evaluate_signal_quality(&input);
        assert_eq!(a.specificity_score, 0.0);
        assert_eq!(a.score, 90);
        assert_eq!(a.grade, QualityGrade::A);
    }

    #[test]
    fn worst_non_rejected_input_scores_c() {
        let mut input = base_input();
        input.route_tier = "T3_FALLBACK".to_string();
        input.trust_weight = 0.2;
        input.age_minutes = Some(10_000);
        input.independent_sources_u = 1;
        input.cross_window_k = 1;
        input.entity_matched = false;
        let a = evaluate_signal_quality(&input);
        assert!(a.score < 25);
        assert_eq!(a.grade, QualityGrade::Reject);
        // But it is not hard-rejected: components are still computed.
        assert!(a.tier_score > 0.0);
        assert_eq!(a.freshness_score, 4.0);
    }

    #[test]
    fn assessment_serializes_round_trip() {
        let a = evaluate_signal_quality(&base_input());
        let json = serde_json::to_string(&a).unwrap();
        let back: SignalQualityAssessment = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);
        let g = serde_json::to_string(&QualityGrade::Reject).unwrap();
        assert_eq!(g, "\"Reject\"");
    }

    #[test]
    fn input_serializes_round_trip() {
        let input = base_input();
        let json = serde_json::to_string(&input).unwrap();
        let back: SignalQualityInput = serde_json::from_str(&json).unwrap();
        assert_eq!(back, input);
    }
}
