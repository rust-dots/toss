//! Cell collection truth: every cell is `VERIFIED_LIVE` or `ERROR`.
//!
//! Unofficial and synthetic feeds never grant `VERIFIED_LIVE`. The Korean
//! `collection_error` label is a compact 2–4 character tag.

use serde::{Deserialize, Serialize};

/// Whether a cell has a fresh official record or an explicit error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CollectionStatus {
    /// At least one allowlisted official source is fresh and keyed.
    VerifiedLive,
    /// No allowlisted source currently verifies the cell.
    Error,
}

/// Provenance fields attached to every cell `C01-01`..`C10-10`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellCollectionTruth {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// `VERIFIED_LIVE` or `ERROR`.
    pub collection_status: CollectionStatus,
    /// Compact Korean label. `None` only when verified.
    pub collection_error: Option<String>,
    /// Machine reason. `None` only when verified.
    pub error_reason_code: Option<String>,
    /// Allowlisted `site_id`s that passed. Empty when `ERROR`.
    pub verified_sources: Vec<String>,
    /// Newest verifying `last_success_at` (RFC3339). `None` when `ERROR`.
    pub last_verified_at: Option<String>,
}

/// Compact Korean label for one error reason code.
pub fn collection_error_label(code: &str) -> &'static str {
    match code {
        "KEY_MISSING" => "키미설정",
        "CIRCUIT_OPEN" => "회로개방",
        "FETCH_FAILED" => "수집실패",
        "SYNTHETIC_ONLY" => "모의전용",
        "UNOFFICIAL_ONLY" => "비공식만",
        "NO_VERIFIED_RECORDS" => "미수집",
        "STALE" => "지연초과",
        "TOSS_IP_NOT_ALLOWED" | "IP_NOT_ALLOWED" => "IP차단",
        "AUTH_REQUIRED" => "인증필요",
        "WAITING_KEY" => "키대기",
        _ => "미수집",
    }
}

impl CellCollectionTruth {
    /// Builds an `ERROR` row for `code`.
    pub fn error(cell_id: impl Into<String>, code: &str) -> Self {
        Self {
            cell_id: cell_id.into(),
            collection_status: CollectionStatus::Error,
            collection_error: Some(collection_error_label(code).to_string()),
            error_reason_code: Some(code.to_string()),
            verified_sources: Vec::new(),
            last_verified_at: None,
        }
    }

    /// Builds a `VERIFIED_LIVE` row.
    pub fn verified(
        cell_id: impl Into<String>,
        sources: Vec<String>,
        last_verified_at: String,
    ) -> Self {
        Self {
            cell_id: cell_id.into(),
            collection_status: CollectionStatus::VerifiedLive,
            collection_error: None,
            error_reason_code: None,
            verified_sources: sources,
            last_verified_at: Some(last_verified_at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::collection_error_label;

    #[test]
    fn wave11_labels_stay_within_four_characters() {
        assert_eq!(collection_error_label("TOSS_IP_NOT_ALLOWED"), "IP차단");
        assert_eq!(collection_error_label("IP_NOT_ALLOWED"), "IP차단");
        assert_eq!(collection_error_label("AUTH_REQUIRED"), "인증필요");
        assert_eq!(collection_error_label("WAITING_KEY"), "키대기");
        for code in [
            "KEY_MISSING",
            "CIRCUIT_OPEN",
            "FETCH_FAILED",
            "SYNTHETIC_ONLY",
            "UNOFFICIAL_ONLY",
            "NO_VERIFIED_RECORDS",
            "STALE",
            "TOSS_IP_NOT_ALLOWED",
            "IP_NOT_ALLOWED",
            "AUTH_REQUIRED",
            "WAITING_KEY",
        ] {
            assert!(collection_error_label(code).chars().count() <= 4, "{code}");
        }
    }
}
