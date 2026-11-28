//! Radial intelligence trading cockpit core.
//!
//! This crate provides the core engine pieces of the 10x10 radial trading
//! cockpit: the 100-cell heatmap state model, news syndication deduplication
//! with Korean wire-service rewrite handling, the Open DART fail-closed
//! freshness gate with a Korean negation lexicon, and the single-writer
//! SQLite WAL persistence layer.
//!
//! Design references: `docs/radial_intelligence_trading_design.md` (master
//! design v2.0) and `connectors/route_schema.json`.

pub mod catalog;
pub mod cell;
pub mod collection;
pub mod db;
pub mod dedup;
pub mod gate;
pub mod heatmap;
pub mod quality;

pub use catalog::{
    is_kospi_blue_chip_eligible, BlueChipReject, Catalog, CatalogError, CellMeta, PolarityRule,
    StockEligibilityInput, TickerMeta, MAX_RECOMMENDATIONS,
};
pub use cell::{CellId, CellIdError};
pub use collection::{collection_error_label, CellCollectionTruth, CollectionStatus};
pub use db::{
    CellPinRow, CellStateRow, ConnectorHealthRow, Db, DbError, DirtyCellRow, FullCellStateRow,
    HourlySituationSnapshotRow, RawItem, RawItemSignalRow, RecommendedPick, RichRecommendedPick,
    WatchlistHolding,
};
pub use dedup::{SyndicationDedup, Witness};
pub use gate::{FreshnessGate, GateDecision, LexiconFilter};
pub use heatmap::{AttentionInputs, CellColor, CellState, Heatmap, PinWeight};
pub use quality::{
    evaluate_signal_quality, QualityGrade, SignalQualityAssessment, SignalQualityInput,
};
