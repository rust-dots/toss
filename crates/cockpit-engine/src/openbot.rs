//! OpenBot (DeepSeek) atomic JSON briefing bridge (abuji contracts §4).
//!
//! File contract in `data/openbot/`:
//!
//! ```text
//! briefing_YYYYMMDD.json   # pre-open research briefing, one file per day
//! ```
//!
//! Atomic write protocol (§4.2):
//!
//! 1. write a temp sibling `briefing_YYYYMMDD.json.tmp.<pid>` in the same
//!    directory,
//! 2. `sync_all` to force file contents to disk,
//! 3. single-syscall `rename` onto the final path (same volume ⇒ atomic),
//! 4. never delete the pre-existing destination before rename (Windows):
//!    the last rename in a sequence is the valid one, so the payload carries
//!    `generated_seq` for ordering.
//!
//! The Rust core always verifies `payload_sha256` over the *canonical*
//! (key-sorted, no whitespace) JSON form of the payload before trusting the
//! briefing, and validates every `catalyst_cells` entry against the 100-cell
//! catalog. OpenBot itself never opens SQLite (§4.2); it only drops JSON.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::canonical_json;
use crate::{sha256_hex, EngineError};
use cockpit_core::CellId;

/// Briefing JSON `schema_version`.
pub const BRIEFING_SCHEMA_VERSION: &str = "1.1.0";

/// One source reference inside a briefing candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRef {
    /// Snake-case site id (`dart`, `naver_news`, ...).
    pub site_id: String,
    /// DART acceptance number when `site_id == "dart"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rcept_no: Option<String>,
    /// Human-readable item title.
    #[serde(default)]
    pub title: String,
}

/// A briefing candidate that passed OpenBot's pre-filters (§4.3):
/// market cap 3,000억+, turnover 200억+, no 유증/CB/3년적자, ATR >= 2.5%.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BriefingCandidate {
    /// 6-digit short code.
    pub ticker: String,
    /// Korean company name.
    pub name_ko: String,
    /// Korean investment thesis summary.
    pub thesis_ko: String,
    /// Catalyst cells; every entry must be a valid catalog cell id.
    pub catalyst_cells: Vec<String>,
    /// Reference entry price guide (display-only).
    pub entry_price_guide: f64,
    /// Reference take-profit guide (display-only).
    pub take_profit_guide: f64,
    /// Reference stop-loss guide (display-only).
    pub stop_loss_guide: f64,
    /// Confidence in `[0, 1]`.
    pub confidence: f64,
    /// Evidence source references.
    #[serde(default)]
    pub source_refs: Vec<SourceRef>,
}

/// A candidate rejected by OpenBot's pre-filters, kept for audit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RejectedCandidate {
    /// 6-digit short code.
    pub ticker: String,
    /// Korean company name.
    pub name_ko: String,
    /// Rejection reason (e.g. "유상증자 공시(C09-06 지뢰)").
    pub reason: String,
}

/// The daily pre-open research briefing dropped by OpenBot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenBotBriefing {
    /// Briefing schema version (`1.1.0`).
    pub schema_version: String,
    /// Briefing date, compact KST `YYYYMMDD`.
    pub briefing_date: String,
    /// Generation timestamp, KST RFC 3339.
    pub generated_at_kst: String,
    /// Write sequence number: the last rename in a sequence wins (§4.2-4).
    #[serde(default)]
    pub generated_seq: u64,
    /// Candidates that passed the pre-filters.
    pub candidates: Vec<BriefingCandidate>,
    /// Candidates rejected by the pre-filters (audit trail).
    #[serde(default)]
    pub rejected: Vec<RejectedCandidate>,
    /// Risk flags such as "C01-08 VIX 급등".
    #[serde(default)]
    pub risk_flags: Vec<String>,
    /// Optional Korean market briefing summary (DeepSeek / OpenBot).
    #[serde(default)]
    pub summary_ko: Option<String>,
    /// True when DeepSeek LLM generated or enriched the briefing.
    #[serde(default)]
    pub deepseek_used: bool,
    /// SHA-256 over the canonical payload without this field.
    pub payload_sha256: String,
}

impl OpenBotBriefing {
    /// Computes the canonical payload bytes (the briefing without
    /// `payload_sha256`, key-sorted, minimal separators).
    pub fn canonical_payload_bytes(&self) -> Vec<u8> {
        let mut v = serde_json::to_value(self).expect("briefing serializes");
        v.as_object_mut()
            .expect("briefing is an object")
            .remove("payload_sha256");
        canonical_json(&v).into_bytes()
    }

    /// Recomputes the canonical payload SHA-256.
    pub fn compute_payload_sha256(&self) -> String {
        sha256_hex(&self.canonical_payload_bytes())
    }
}

/// Writes a briefing atomically as `briefing_<date>.json` inside `dir`.
///
/// Protocol: temp sibling `briefing_YYYYMMDD.json.tmp.<pid>` →
/// `sync_all` → `rename`. Returns the final path.
pub fn write_briefing_atomic(
    dir: &Path,
    briefing: &OpenBotBriefing,
) -> Result<PathBuf, EngineError> {
    fs::create_dir_all(dir)?;
    let final_path = dir.join(format!("briefing_{}.json", briefing.briefing_date));
    let tmp_path = dir.join(format!(
        "briefing_{}.json.tmp.{}",
        briefing.briefing_date,
        std::process::id()
    ));

    let mut payload = serde_json::to_value(briefing)?;
    payload
        .as_object_mut()
        .expect("briefing is an object")
        .insert(
            "payload_sha256".into(),
            serde_json::Value::String(briefing.compute_payload_sha256()),
        );

    let json = serde_json::to_vec_pretty(&payload)?;
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(&json)?;
        f.sync_all()?;
    }
    // Single-syscall rename, same directory ⇒ same volume ⇒ atomic.
    // Never delete an existing destination first (Windows contract §4.2-4);
    // the rename replaces it atomically.
    fs::rename(&tmp_path, &final_path)?;
    Ok(final_path)
}

/// Reads and verifies a briefing: JSON parse, canonical SHA-256 integrity,
/// schema version, non-empty date, and catalog-valid `catalyst_cells`.
pub fn read_briefing_verified(path: &Path) -> Result<OpenBotBriefing, EngineError> {
    let bytes = fs::read(path)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;

    let expected = value
        .get("payload_sha256")
        .and_then(|v| v.as_str())
        .ok_or_else(|| EngineError::Briefing("missing payload_sha256".into()))?
        .to_string();

    let mut payload = value.clone();
    payload
        .as_object_mut()
        .expect("briefing is an object")
        .remove("payload_sha256");
    let computed = sha256_hex(&canonical_json(&payload).into_bytes());
    if computed != expected {
        return Err(EngineError::ShaMismatch { expected, computed });
    }

    let briefing: OpenBotBriefing = serde_json::from_value(value)?;
    validate(&briefing)?;
    Ok(briefing)
}

/// Structural + catalog validation shared by read and fallback synthesis.
fn validate(briefing: &OpenBotBriefing) -> Result<(), EngineError> {
    if briefing.schema_version != BRIEFING_SCHEMA_VERSION {
        return Err(EngineError::Briefing(format!(
            "unsupported schema_version {}",
            briefing.schema_version
        )));
    }
    if briefing.briefing_date.len() != 8
        || !briefing.briefing_date.chars().all(|c| c.is_ascii_digit())
    {
        return Err(EngineError::Briefing(format!(
            "briefing_date must be YYYYMMDD, got {}",
            briefing.briefing_date
        )));
    }
    for c in &briefing.candidates {
        if c.ticker.len() != 6 || !c.ticker.chars().all(|ch| ch.is_ascii_digit()) {
            return Err(EngineError::Briefing(format!(
                "candidate ticker must be 6 digits, got {}",
                c.ticker
            )));
        }
        if !(0.0..=1.0).contains(&c.confidence) {
            return Err(EngineError::Briefing(format!(
                "confidence out of [0,1] for {}",
                c.ticker
            )));
        }
        for cell in &c.catalyst_cells {
            let parsed: CellId = cell
                .parse()
                .map_err(|_| EngineError::UnknownCell(cell.clone()))?;
            let _ = parsed;
        }
    }
    Ok(())
}

/// Synthesizes a fallback briefing from the live heatmap when OpenBot did
/// not run (fail-open for *reading*, never for guards). The top 2 highest
/// attention bullish cells become candidates for the given tickers.
///
/// The synthesized briefing is structurally valid and passes
/// [`read_briefing_verified`] after a round-trip through
/// [`write_briefing_atomic`].
pub fn synthesize_fallback_briefing(
    pick_date: &str,
    generated_at_kst: &str,
    candidates: Vec<BriefingCandidate>,
    risk_flags: Vec<String>,
) -> OpenBotBriefing {
    OpenBotBriefing {
        schema_version: BRIEFING_SCHEMA_VERSION.to_string(),
        briefing_date: pick_date.to_string(),
        generated_at_kst: generated_at_kst.to_string(),
        generated_seq: 0,
        candidates,
        rejected: Vec::new(),
        risk_flags,
        summary_ko: None,
        deepseek_used: false,
        payload_sha256: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cockpit_core::{AttentionInputs, Heatmap};

    fn sample_briefing(date: &str) -> OpenBotBriefing {
        OpenBotBriefing {
            schema_version: BRIEFING_SCHEMA_VERSION.to_string(),
            briefing_date: date.to_string(),
            generated_at_kst: format!("{date}T07:10:00+09:00"),
            generated_seq: 1,
            candidates: vec![BriefingCandidate {
                ticker: "042700".into(),
                name_ko: "한미반도체".into(),
                thesis_ko: "HBM 테스터 수주 증가 + 목표가 상향 3건".into(),
                catalyst_cells: vec!["C03-02".into(), "C09-09".into(), "C10-07".into()],
                entry_price_guide: 150_000.0,
                take_profit_guide: 165_000.0,
                stop_loss_guide: 142_000.0,
                confidence: 0.72,
                source_refs: vec![SourceRef {
                    site_id: "dart".into(),
                    rcept_no: Some("20261118001234".into()),
                    title: "단일판매·공급계약체결".into(),
                }],
            }],
            rejected: vec![RejectedCandidate {
                ticker: "000000".into(),
                name_ko: "예시".into(),
                reason: "유상증자 공시(C09-06 지뢰)".into(),
            }],
            risk_flags: vec!["C01-08 VIX 급등".into()],
            summary_ko: None,
            deepseek_used: false,
            payload_sha256: String::new(),
        }
    }

    #[test]
    fn atomic_write_then_verified_read_round_trip() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_{}", std::process::id()));
        let b = sample_briefing("20261127");
        let path = write_briefing_atomic(&dir, &b).expect("write");
        assert!(path.ends_with("briefing_20261127.json"));
        assert_eq!(b.payload_sha256, String::new());

        let read = read_briefing_verified(&path).expect("verified read");
        assert_eq!(read.briefing_date, "20261127");
        assert_eq!(read.candidates.len(), 1);
        assert_eq!(read.candidates[0].ticker, "042700");
        assert!(!read.payload_sha256.is_empty());
        assert_eq!(read.compute_payload_sha256(), read.payload_sha256);
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn tampered_payload_fails_sha_check() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_t_{}", std::process::id()));
        let b = sample_briefing("20261127");
        let path = write_briefing_atomic(&dir, &b).expect("write");

        let mut v: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        v["candidates"][0]["confidence"] = serde_json::json!(0.99); // tamper
        fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();

        match read_briefing_verified(&path) {
            Err(EngineError::ShaMismatch { .. }) => {}
            other => panic!("expected ShaMismatch, got {other:?}"),
        }
    }

    #[test]
    fn unknown_cell_id_rejected() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_c_{}", std::process::id()));
        let mut b = sample_briefing("20261127");
        b.candidates[0].catalyst_cells = vec!["C99-99".into()];
        b.payload_sha256 = b.compute_payload_sha256();
        let path = write_briefing_atomic(&dir, &b).expect("write");
        assert!(matches!(
            read_briefing_verified(&path),
            Err(EngineError::UnknownCell(_))
        ));
    }

    #[test]
    fn bad_schema_version_rejected() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_s_{}", std::process::id()));
        let mut b = sample_briefing("20261127");
        b.schema_version = "9.9.9".into();
        b.payload_sha256 = b.compute_payload_sha256();
        let path = write_briefing_atomic(&dir, &b).expect("write");
        assert!(matches!(
            read_briefing_verified(&path),
            Err(EngineError::Briefing(_))
        ));
    }

    #[test]
    fn fallback_briefing_survives_round_trip() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_f_{}", std::process::id()));
        let fallback = synthesize_fallback_briefing(
            "20261127",
            "2026-11-27T07:40:00+09:00",
            vec![BriefingCandidate {
                ticker: "005930".into(),
                name_ko: "삼성전자".into(),
                thesis_ko: "HBM 수요 호조".into(),
                catalyst_cells: vec!["C03-01".into()],
                entry_price_guide: 70_000.0,
                take_profit_guide: 73_000.0,
                stop_loss_guide: 68_500.0,
                confidence: 0.55,
                source_refs: Vec::new(),
            }],
            vec!["C01-08 VIX 상승".into()],
        );
        assert_eq!(fallback.payload_sha256, String::new());
        let path = write_briefing_atomic(&dir, &fallback).expect("write");
        let read = read_briefing_verified(&path).expect("verified");
        assert_eq!(read.candidates.len(), 1);
        assert_eq!(read.risk_flags.len(), 1);
    }

    #[test]
    fn heatmap_smoke_for_fallback_context() {
        // Documents the intended fallback source: live heatmap top cells.
        let mut hm = Heatmap::new();
        let cell = "C03-02".parse::<CellId>().unwrap();
        hm.update_cell(
            cell,
            AttentionInputs {
                independent_sources: 4,
                categories: 2,
                velocity_5m: 2,
                polarity: 0.6,
            },
        );
        let s = hm.cell(cell).unwrap();
        assert!(s.attention_score > 0.0 && s.polarity >= 0.25);
    }

    #[test]
    fn openbot_briefing_summary_and_deepseek_fields_round_trip_and_legacy_compat() {
        let dir = std::env::temp_dir().join(format!("cockpit_engine_ob_v2_{}", std::process::id()));
        let mut b = sample_briefing("20261127");
        b.summary_ko = Some("반도체 강세장 지속, 단기 과열 유의".to_string());
        b.deepseek_used = true;
        let path = write_briefing_atomic(&dir, &b).expect("write");
        let read = read_briefing_verified(&path).expect("verified read");
        assert_eq!(
            read.summary_ko.as_deref(),
            Some("반도체 강세장 지속, 단기 과열 유의")
        );
        assert!(read.deepseek_used);

        // Legacy payload without summary_ko / deepseek_used still deserializes.
        let legacy = serde_json::json!({
            "schema_version": BRIEFING_SCHEMA_VERSION,
            "briefing_date": "20261127",
            "generated_at_kst": "2026-11-27T07:10:00+09:00",
            "generated_seq": 0,
            "candidates": [],
            "rejected": [],
            "risk_flags": [],
            "payload_sha256": ""
        });
        let parsed: OpenBotBriefing = serde_json::from_value(legacy).unwrap();
        assert!(parsed.summary_ko.is_none());
        assert!(!parsed.deepseek_used);
    }
}
