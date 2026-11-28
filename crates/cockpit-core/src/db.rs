//! SQLite persistence: single-writer WAL database with the 6 cockpit tables.
//!
//! Per design doc §5.2/§5.6 the Rust core is the **only** writer. The
//! connection is opened with `journal_mode=WAL` and `busy_timeout=5000` so a
//! reader (e.g. the Tauri UI) never blocks the writer, and external actors
//! (OpenBot) drop atomic JSON files instead of touching SQLite.
//!
//! Tables (v1.1, 8-table layout): `raw_items`, `cell_state`,
//! `openbot_briefings`, `jev_decisions`, `recommended_picks`, `cell_pins`,
//! `user_watchlist_holdings`, `connector_health`, plus the
//! `trg_cell_pins_sync`/`trg_cell_pins_insert_sync` triggers that keep
//! `cell_state.w_pin` in sync with user pin weights.
//!
//! **Read-only trading boundary (owner directive 2026-11-27)**: this crate
//! never places, routes or executes orders. It collects, dedups, gates and
//! scores signals, and records *recommendations* only (`recommended_picks`).
//! The user trades manually outside the app; `jev_decisions` likewise stores
//! advisory verdicts, not orders.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Default busy timeout for the writer connection.
pub const BUSY_TIMEOUT_MS: u64 = 5000;

/// Errors from the database layer.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// SQLite operation failed.
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// A path could not be converted for SQLite.
    #[error("invalid database path: {0}")]
    InvalidPath(PathBuf),
    /// A JSON (de)serialization step failed.
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Cockpit tables, for tests and tooling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// Raw collected items.
    RawItems,
    /// 100-cell heatmap state.
    CellState,
    /// OpenBot daily briefings (atomic JSON bridge).
    OpenbotBriefings,
    /// Jev advisory decisions (BUY/SELL/HOLD/NEUTRAL/ROTATE/RISK_OFF) —
    /// verdicts only, never orders.
    JevDecisions,
    /// Recommended picks: recommended stocks with evidence cells, reference
    /// price guides and forward-scoring history. Informational only; the
    /// user trades manually.
    RecommendedPicks,
    /// User pin/mute weights per cell.
    CellPins,
    /// User holdings & watchlist (advisory watch targets, never orders).
    UserWatchlistHoldings,
    /// Source health: circuit state, token bucket, DART fail-closed switch.
    ConnectorHealth,
}

impl Table {
    /// Table name.
    pub fn as_str(self) -> &'static str {
        match self {
            Table::RawItems => "raw_items",
            Table::CellState => "cell_state",
            Table::OpenbotBriefings => "openbot_briefings",
            Table::JevDecisions => "jev_decisions",
            Table::RecommendedPicks => "recommended_picks",
            Table::CellPins => "cell_pins",
            Table::UserWatchlistHoldings => "user_watchlist_holdings",
            Table::ConnectorHealth => "connector_health",
        }
    }
}

/// The single-writer cockpit database.
#[derive(Debug)]
pub struct Db {
    conn: Connection,
    path: Option<PathBuf>,
}

/// A raw collected item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawItem {
    /// Stable hash id (hex) computed by the collector.
    pub id: String,
    /// Connector `site_id`.
    pub site_id: String,
    /// Source domain (eTLD+1).
    pub domain: String,
    /// Item title/headline.
    pub title: String,
    /// Item URL.
    pub url: String,
    /// ISO-8601 UTC timestamp.
    pub published_at: String,
    /// Connector category, `C01`..`C10`.
    pub category: String,
    /// Raw payload as JSON text.
    pub payload_json: String,
}

/// One row of `cell_state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellStateRow {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Attention score in [0,1].
    pub attention_score: f64,
    /// Polarity in [-1,1].
    pub polarity: f64,
    /// Color class (`emerald`/`crimson`/`amber`/`dark_glass`).
    pub color: String,
    /// Independent sources (U).
    pub independent_sources: i64,
    /// Categories (K).
    pub categories: i64,
    /// Velocity (V5m).
    pub velocity_5m: i64,
    /// ISO-8601 UTC update time.
    pub updated_at: String,
}

/// One row of `cell_pins`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellPinRow {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Pin weight (0.0 mute .. 2.0 focus).
    pub weight: f64,
}

/// One row of `user_watchlist_holdings`.
///
/// Advisory watch targets the user registers (held stocks or watchlist
/// entries). Purely informational: nothing here places, routes or executes an
/// order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchlistHolding {
    /// Auto-increment id.
    pub id: i64,
    /// 6-digit KRX ticker code.
    pub ticker: String,
    /// Korean display name.
    pub name_ko: String,
    /// `"HOLDING"` (owned) or `"WATCH"` (watchlist only).
    pub kind: String,
    /// Owned quantity (shares), `None` for WATCH rows.
    pub quantity: Option<i64>,
    /// Average buy price, `None` for WATCH rows.
    pub avg_price: Option<f64>,
    /// Risk cells to monitor, as JSON array text (e.g. `["C09-08"]`).
    pub risk_cells: String,
    /// Latest alert level (`NONE`/`WATCH`/`WARN`/`ALERT`).
    pub alert_level: String,
    /// ISO-8601 UTC time of the last alert.
    pub last_alert_at: Option<String>,
    /// Cell that triggered the last alert.
    pub last_alert_cell: Option<String>,
    /// Suggested replacement ticker (rotation hint).
    pub replace_hint_ticker: Option<String>,
    /// Why the replacement was suggested.
    pub replace_hint_reason: Option<String>,
    /// `1` while the row is active, `0` after soft removal.
    pub active: i64,
    /// Free-form user notes.
    pub notes: Option<String>,
    /// ISO-8601 UTC registration time.
    pub registered_at: String,
    /// ISO-8601 UTC last update time.
    pub updated_at: String,
}

/// One row of `connector_health`: per-source circuit/bucket/DART status.
///
/// The manual [`Default`] mirrors the SQL column defaults (`CLOSED`, zeroed
/// counters, no keys), so `..Default::default()` builds a valid sparse row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectorHealthRow {
    /// Connector `site_id`.
    pub site_id: String,
    /// Category `C01`..`C10` (empty when not category-scoped).
    pub category: String,
    /// Route tier from the spec (e.g. `1`/`2`), empty when unset.
    pub route_tier: String,
    /// Feasibility note from the spec (e.g. `OPEN`/`KEY_REQUIRED`).
    pub feasibility: String,
    /// Circuit state (`CLOSED`/`OPEN`/`HALF_OPEN`).
    pub circuit_state: String,
    /// Consecutive failure count.
    pub consecutive_failures: i64,
    /// ISO-8601 UTC last success time.
    pub last_success_at: Option<String>,
    /// ISO-8601 UTC last failure time.
    pub last_failure_at: Option<String>,
    /// Last observed latency in ms.
    pub last_latency_ms: Option<i64>,
    /// Token bucket level (0..=capacity).
    pub tokens_available: f64,
    /// Bucket refill rate (tokens per minute).
    pub bucket_per_min: f64,
    /// `1` when the API key is configured for this source.
    pub key_configured: i64,
    /// Fallback `site_id` when this source fail-closes.
    pub fallback_site_id: Option<String>,
    /// ISO-8601 UTC of the last successful DART check.
    pub dart_last_ok_at: Option<String>,
    /// `1` while the DART 60s fail-closed switch is tripped.
    pub dart_fail_closed: i64,
    /// ISO-8601 UTC last update time.
    pub updated_at: String,
}

impl Default for ConnectorHealthRow {
    fn default() -> Self {
        Self {
            site_id: String::new(),
            category: String::new(),
            route_tier: String::new(),
            feasibility: String::new(),
            circuit_state: "CLOSED".to_string(),
            consecutive_failures: 0,
            last_success_at: None,
            last_failure_at: None,
            last_latency_ms: None,
            tokens_available: 0.0,
            bucket_per_min: 0.0,
            key_configured: 0,
            fallback_site_id: None,
            dart_last_ok_at: None,
            dart_fail_closed: 0,
            updated_at: String::new(),
        }
    }
}

/// A recommended pick with the v1.1 advisory/scoring columns.
///
/// Like [`RecommendedPick`], this is **advisory data only** — evidence,
/// Korean catalyst summary, reference price guides, gate status and
/// forward-scoring history. Nothing here places or routes an order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichRecommendedPick {
    /// Client-supplied idempotency key (e.g. `pick-YYYYMMDD-<ticker>`).
    pub id: String,
    /// Recommendation date (`YYYY-MM-DD`, KST trading day).
    pub pick_date: String,
    /// Ticker code (e.g. `005930`).
    pub ticker: String,
    /// Company name (display).
    pub company_name: String,
    /// Advisory verdict (`BUY`/`WATCH`/`HOLD`/`AVOID`).
    pub verdict: String,
    /// Rank within the day's designated picks (1 = top).
    pub rank: i64,
    /// Evidence heatmap cells backing the recommendation (e.g. `C03-01`).
    pub evidence_cells: String,
    /// Reference price guide (zone low).
    pub reference_price_low: Option<f64>,
    /// Reference price guide (zone high).
    pub reference_price_high: Option<f64>,
    /// Forward-scoring history / rationale payload as JSON text.
    pub score_history_json: String,
    /// Korean one-line catalyst summary.
    pub catalyst_summary_ko: String,
    /// Reference take-profit guide.
    pub take_profit_guide: Option<f64>,
    /// Reference stop-loss guide.
    pub stop_loss_guide: Option<f64>,
    /// Model confidence in [0,1].
    pub confidence: Option<f64>,
    /// `1` while the DART freshness gate has not expired for this pick.
    pub dart_fresh: i64,
    /// `1` when all gate checks passed.
    pub gate_ok: i64,
    /// `1` while no MINE-shield cell (C09-06/C09-07) is hot.
    pub mine_cells_clear: i64,
    /// Lifecycle status (`PROPOSED`/`SCORED`/`SHOWN`...).
    pub status: String,
    /// Latest forward score.
    pub forward_score: Option<f64>,
    /// ISO-8601 UTC time of the latest scoring run.
    pub scored_at: Option<String>,
    /// Latest scoring result payload as JSON text.
    pub scored_result: Option<String>,
}

/// A `cell_state` row flagged `dirty` (pin/focus change pending re-embed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirtyCellRow {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Pin weight synced from `cell_pins`.
    pub w_pin: f64,
    /// Focus tickers JSON text (`[]` when unset).
    pub focus_tickers: String,
    /// `1` for the two MINE-shield cells (C09-06/C09-07).
    pub is_mine: i64,
    /// ISO-8601 UTC update time.
    pub updated_at: String,
}

/// Full v1.1 `cell_state` row: the base columns plus window/grid position,
/// pin weight, dirty flag, MINE flag and focus tickers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FullCellStateRow {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Attention score in [0,1].
    pub attention_score: f64,
    /// Polarity in [-1,1].
    pub polarity: f64,
    /// Color class (`emerald`/`crimson`/`amber`/`dark_glass`).
    pub color: String,
    /// Independent sources (U).
    pub independent_sources: i64,
    /// Categories (K).
    pub categories: i64,
    /// Velocity (V5m).
    pub velocity_5m: i64,
    /// ISO-8601 UTC update time.
    pub updated_at: String,
    /// Parent window `C01`..`C10`.
    pub window_id: String,
    /// Grid row inside the window (0/1).
    pub row_idx: i64,
    /// Grid column inside the window (0..=4).
    pub col_idx: i64,
    /// Pin weight synced from `cell_pins` (default 1.0).
    pub w_pin: f64,
    /// `1` when the cell needs a heatmap re-embed.
    pub dirty: i64,
    /// `1` for the two MINE-shield cells (C09-06/C09-07).
    pub is_mine: i64,
    /// Focus tickers JSON text (`[]` when unset).
    pub focus_tickers: String,
}

/// A recommended pick row for `recommended_picks`.
///
/// This is **advisory data only** — a recommendation with its evidence, a
/// reference price guide and forward-scoring history. Nothing here places or
/// routes an order; the user trades manually outside the app.
#[derive(Debug, Clone, PartialEq)]
pub struct RecommendedPick {
    /// Client-supplied idempotency key (e.g. `pick-YYYYMMDD-<ticker>`).
    pub id: String,
    /// Recommendation date (`YYYY-MM-DD`, KST trading day).
    pub pick_date: String,
    /// Ticker code (e.g. `005930`).
    pub ticker: String,
    /// Company name (display).
    pub company_name: String,
    /// Advisory verdict (`BUY`/`WATCH`/`HOLD`/`AVOID`) from Jev scoring.
    pub verdict: String,
    /// Rank within the day's designated picks (1 = top).
    pub rank: i64,
    /// Evidence heatmap cells backing the recommendation (e.g. `C03-01`).
    pub evidence_cells: String,
    /// Reference price guide (e.g. suggested limit price zone low).
    pub reference_price_low: Option<f64>,
    /// Reference price guide (e.g. suggested limit price zone high).
    pub reference_price_high: Option<f64>,
    /// Forward-scoring history / rationale payload as JSON text.
    pub score_history_json: String,
}

/// One row of `raw_item_signals`: the quality-scored evidence registry.
///
/// Every gated (non-noise) item lands here with its route tier, trust
/// weight, 0..=100 quality score and A/B/C/REJECT grade, so any cell can be
/// traced back to the primary sources that lit it up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawItemSignalRow {
    /// Stable hash id shared with `raw_items.id`.
    pub item_hash: String,
    /// Connector `site_id`.
    pub site_id: String,
    /// Connector category, `C01`..`C10`.
    pub category: String,
    /// Route tier (`T0_OFFICIAL_REST`/`T0_OFFICIAL_WS`/`T1_OFFICIAL_FEED`/
    /// `T2_REA_PUBLIC_XHR`/`T3_FALLBACK`).
    pub route_tier: String,
    /// Item title/headline.
    pub title: String,
    /// Item URL (primary source link).
    pub url: String,
    /// ISO-8601 UTC publish time.
    pub published_at: String,
    /// JSON array of cell ids this signal lights up (e.g. `["C03-02"]`).
    pub cell_ids_json: String,
    /// JSON array of ticker hints matched by the headline.
    pub ticker_hints_json: String,
    /// Polarity in [-1,1].
    pub polarity: f64,
    /// Source trust weight in `0..=1`.
    pub trust_weight: f64,
    /// Total quality score in `0..=100`.
    pub quality_score: i64,
    /// Grade bucket (`A`/`B`/`C`/`REJECT`).
    pub quality_grade: String,
    /// Independent source count (U) at ingest time.
    pub cluster_u: i64,
    /// ISO-8601 UTC ingest time.
    pub ingested_at: String,
}

/// One row of `hourly_situation_snapshots`: the frozen hourly situation
/// board, so the user can replay what the cockpit knew at hour `H`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HourlySituationSnapshotRow {
    /// Auto-increment id.
    pub id: i64,
    /// ISO-8601 UTC time the snapshot was taken.
    pub checked_at: String,
    /// KST hour bucket (`YYYY-MM-DDTHH`, e.g. `2026-11-28T09`).
    pub kst_hour_bucket: String,
    /// Regime label at snapshot time (e.g. `RISK_ON`/`NEUTRAL`/`RISK_OFF`).
    pub regime: String,
    /// Previous snapshot's regime, `None` on the first snapshot.
    pub prev_regime: Option<String>,
    /// Number of lit cells at snapshot time.
    pub lit_cells_count: i64,
    /// Mean quality score over the lit evidence.
    pub avg_quality_score: f64,
    /// JSON array of cell ids that newly lit up this hour.
    pub newly_lit_json: String,
    /// JSON array of cell ids that cooled down this hour.
    pub cooled_json: String,
    /// JSON array of `{cell_id, from, to}` polarity flips this hour.
    pub flipped_json: String,
    /// Korean one-line situation summary.
    pub summary_ko: String,
    /// JSON array of top evidence digests backing the summary.
    pub evidence_digest_json: String,
    /// Full frozen snapshot payload (cell states, picks, gates) as JSON text.
    pub snapshot_json: String,
}

impl Db {
    /// Opens (creating if needed) the database at `path` and initializes the
    /// schema.
    ///
    /// `:memory:` opens an in-memory database (used by tests).
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if path.as_os_str() != ":memory:" {
            if let Some(dir) = path.parent() {
                if !dir.as_os_str().is_empty() {
                    std::fs::create_dir_all(dir)
                        .map_err(|_| DbError::InvalidPath(path.to_path_buf()))?;
                }
            }
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn,
            path: Some(path.to_path_buf()),
        };
        db.init_schema()?;
        Ok(db)
    }

    /// Opens an in-memory database with the full schema.
    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn, path: None };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), DbError> {
        self.pragma_setup()?;
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS raw_items (
                id            TEXT PRIMARY KEY,
                site_id       TEXT NOT NULL,
                domain        TEXT NOT NULL,
                title         TEXT NOT NULL,
                url           TEXT NOT NULL,
                published_at  TEXT NOT NULL,
                category      TEXT NOT NULL,
                payload_json  TEXT NOT NULL DEFAULT '{}',
                created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );
            CREATE INDEX IF NOT EXISTS idx_raw_items_published ON raw_items(published_at);
            CREATE INDEX IF NOT EXISTS idx_raw_items_category ON raw_items(category);

            CREATE TABLE IF NOT EXISTS cell_state (
                cell_id            TEXT PRIMARY KEY,
                attention_score    REAL NOT NULL DEFAULT 0,
                polarity           REAL NOT NULL DEFAULT 0,
                color              TEXT NOT NULL DEFAULT 'dark_glass',
                independent_sources INTEGER NOT NULL DEFAULT 0,
                categories         INTEGER NOT NULL DEFAULT 0,
                velocity_5m        INTEGER NOT NULL DEFAULT 0,
                window_id          TEXT NOT NULL DEFAULT '',
                row_idx            INTEGER NOT NULL DEFAULT 0,
                col_idx            INTEGER NOT NULL DEFAULT 0,
                w_pin              REAL NOT NULL DEFAULT 1.0,
                dirty              INTEGER NOT NULL DEFAULT 0,
                is_mine            INTEGER NOT NULL DEFAULT 0,
                focus_tickers      TEXT NOT NULL DEFAULT '[]',
                updated_at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );

            CREATE TABLE IF NOT EXISTS openbot_briefings (
                id           TEXT PRIMARY KEY,
                briefing_date TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );

            CREATE TABLE IF NOT EXISTS jev_decisions (
                id           TEXT PRIMARY KEY,
                decided_at   TEXT NOT NULL,
                ticker       TEXT,
                action       TEXT NOT NULL,
                rationale    TEXT,
                payload_json TEXT NOT NULL DEFAULT '{}'
            );

            CREATE TABLE IF NOT EXISTS recommended_picks (
                id                  TEXT PRIMARY KEY,
                pick_date           TEXT NOT NULL,
                ticker              TEXT NOT NULL,
                company_name        TEXT NOT NULL DEFAULT '',
                verdict             TEXT NOT NULL DEFAULT 'WATCH',
                rank                INTEGER NOT NULL DEFAULT 0,
                evidence_cells      TEXT NOT NULL DEFAULT '',
                reference_price_low  REAL,
                reference_price_high REAL,
                score_history_json  TEXT NOT NULL DEFAULT '[]',
                catalyst_summary_ko TEXT NOT NULL DEFAULT '',
                take_profit_guide   REAL,
                stop_loss_guide     REAL,
                confidence          REAL,
                dart_fresh          INTEGER NOT NULL DEFAULT 1,
                gate_ok             INTEGER NOT NULL DEFAULT 0,
                mine_cells_clear    INTEGER NOT NULL DEFAULT 1,
                status              TEXT NOT NULL DEFAULT 'PROPOSED',
                forward_score       REAL,
                scored_at           TEXT,
                scored_result       TEXT,
                created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );
            CREATE INDEX IF NOT EXISTS idx_recommended_picks_date ON recommended_picks(pick_date);

            CREATE TABLE IF NOT EXISTS cell_pins (
                cell_id      TEXT PRIMARY KEY,
                weight       REAL NOT NULL DEFAULT 1.0,
                updated_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );

            CREATE TABLE IF NOT EXISTS user_watchlist_holdings (
                id                   INTEGER PRIMARY KEY AUTOINCREMENT,
                ticker               TEXT NOT NULL,
                name_ko              TEXT NOT NULL,
                kind                 TEXT NOT NULL CHECK(kind IN ('HOLDING','WATCH')),
                quantity             INTEGER,
                avg_price            REAL,
                risk_cells           TEXT NOT NULL DEFAULT '[]',
                alert_level          TEXT NOT NULL DEFAULT 'NONE',
                last_alert_at        TEXT,
                last_alert_cell      TEXT,
                replace_hint_ticker  TEXT,
                replace_hint_reason  TEXT,
                active               INTEGER NOT NULL DEFAULT 1,
                notes                TEXT,
                is_focus             INTEGER NOT NULL DEFAULT 0,
                registered_at        TEXT NOT NULL,
                updated_at           TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS uq_watchlist_ticker_kind
                ON user_watchlist_holdings (ticker, kind);
            CREATE INDEX IF NOT EXISTS idx_watchlist_active_alert
                ON user_watchlist_holdings (active, alert_level, updated_at DESC);

            CREATE TABLE IF NOT EXISTS connector_health (
                site_id              TEXT PRIMARY KEY,
                category             TEXT NOT NULL DEFAULT '',
                route_tier           TEXT NOT NULL DEFAULT '',
                feasibility          TEXT NOT NULL DEFAULT '',
                circuit_state        TEXT NOT NULL DEFAULT 'CLOSED',
                consecutive_failures INTEGER NOT NULL DEFAULT 0,
                last_success_at      TEXT,
                last_failure_at      TEXT,
                last_latency_ms      INTEGER,
                tokens_available     REAL NOT NULL DEFAULT 0.0,
                bucket_per_min       REAL NOT NULL DEFAULT 0.0,
                key_configured       INTEGER NOT NULL DEFAULT 0,
                fallback_site_id     TEXT,
                dart_last_ok_at      TEXT,
                dart_fail_closed     INTEGER NOT NULL DEFAULT 0,
                updated_at           TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_connector_health_circuit
                ON connector_health (circuit_state, updated_at);

            CREATE TABLE IF NOT EXISTS raw_item_signals (
                item_hash      TEXT PRIMARY KEY,
                site_id        TEXT NOT NULL,
                category       TEXT NOT NULL,
                route_tier     TEXT NOT NULL,
                title          TEXT NOT NULL,
                url            TEXT NOT NULL,
                published_at   TEXT NOT NULL,
                cell_ids_json  TEXT NOT NULL DEFAULT '[]',
                ticker_hints_json TEXT NOT NULL DEFAULT '[]',
                polarity       REAL NOT NULL DEFAULT 0,
                trust_weight   REAL NOT NULL DEFAULT 1.0,
                quality_score  INTEGER NOT NULL DEFAULT 0,
                quality_grade  TEXT NOT NULL DEFAULT 'REJECT',
                cluster_u      INTEGER NOT NULL DEFAULT 1,
                ingested_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );
            CREATE INDEX IF NOT EXISTS idx_raw_item_signals_ingested
                ON raw_item_signals (ingested_at DESC);
            CREATE INDEX IF NOT EXISTS idx_raw_item_signals_category_score
                ON raw_item_signals (category, quality_score DESC);

            CREATE TABLE IF NOT EXISTS hourly_situation_snapshots (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                checked_at          TEXT NOT NULL,
                kst_hour_bucket     TEXT NOT NULL,
                regime              TEXT NOT NULL DEFAULT 'NEUTRAL',
                prev_regime         TEXT,
                lit_cells_count     INTEGER NOT NULL DEFAULT 0,
                avg_quality_score   REAL NOT NULL DEFAULT 0,
                newly_lit_json      TEXT NOT NULL DEFAULT '[]',
                cooled_json         TEXT NOT NULL DEFAULT '[]',
                flipped_json        TEXT NOT NULL DEFAULT '[]',
                summary_ko          TEXT NOT NULL DEFAULT '',
                evidence_digest_json TEXT NOT NULL DEFAULT '[]',
                snapshot_json       TEXT NOT NULL DEFAULT '{}'
            );
            CREATE INDEX IF NOT EXISTS idx_hourly_snapshots_checked_at
                ON hourly_situation_snapshots (checked_at DESC);

            CREATE TRIGGER IF NOT EXISTS trg_cell_pins_sync
            AFTER UPDATE ON cell_pins
            BEGIN
                UPDATE cell_state
                   SET w_pin = NEW.weight,
                       dirty = 1,
                       updated_at = NEW.updated_at
                 WHERE cell_id = NEW.cell_id;
            END;

            CREATE TRIGGER IF NOT EXISTS trg_cell_pins_insert_sync
            AFTER INSERT ON cell_pins
            BEGIN
                UPDATE cell_state
                   SET w_pin = NEW.weight,
                       dirty = 1,
                       updated_at = NEW.updated_at
                 WHERE cell_id = NEW.cell_id;
            END;
            "#,
        )?;
        self.ensure_watchlist_is_focus()?;
        // Seed all 100 cells so the UI can read a full grid from day one.
        let mut stmt = self.conn.prepare(
            "INSERT OR IGNORE INTO cell_state
                 (cell_id, window_id, row_idx, col_idx, is_mine)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for row in 1..=10u8 {
            for col in 1..=10u8 {
                let cell_id = format!("C{row:02}-{col:02}");
                let window_id = format!("C{row:02}");
                let row_idx = if col <= 5 { 0 } else { 1 };
                let col_idx = (col - 1) % 5;
                let is_mine = matches!(&cell_id[..], "C09-06" | "C09-07") as i64;
                stmt.execute(params![cell_id, window_id, row_idx, col_idx, is_mine])?;
            }
        }
        Ok(())
    }

    /// Adds `is_focus` on databases created before the column existed.
    fn ensure_watchlist_is_focus(&self) -> Result<(), DbError> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(user_watchlist_holdings)")?;
        let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
        let mut has_focus = false;
        for name in names {
            if name? == "is_focus" {
                has_focus = true;
                break;
            }
        }
        if !has_focus {
            self.conn.execute(
                "ALTER TABLE user_watchlist_holdings
                    ADD COLUMN is_focus INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        Ok(())
    }

    fn pragma_setup(&self) -> Result<(), DbError> {
        self.conn
            .busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))?;
        self.conn.pragma_update(None, "journal_mode", "WAL")?;
        self.conn.pragma_update(None, "synchronous", "NORMAL")?;
        self.conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(())
    }

    /// Database file path (`None` for in-memory).
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Verifies WAL mode is active.
    pub fn journal_mode(&self) -> Result<String, DbError> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    /// The busy timeout in effect.
    pub fn busy_timeout_ms(&self) -> Result<i64, DbError> {
        Ok(self
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))?)
    }

    /// Lists the tables present in the database.
    pub fn table_names(&self) -> Result<Vec<String>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Inserts or replaces a raw item.
    pub fn upsert_raw_item(&self, item: &RawItem) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO raw_items (id, site_id, domain, title, url, published_at, category, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                title=excluded.title,
                payload_json=excluded.payload_json",
            params![
                item.id,
                item.site_id,
                item.domain,
                item.title,
                item.url,
                item.published_at,
                item.category,
                item.payload_json
            ],
        )?;
        Ok(())
    }

    /// Counts raw items.
    pub fn count_raw_items(&self) -> Result<i64, DbError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM raw_items", [], |r| r.get(0))?)
    }

    /// Fetches a raw item by id.
    pub fn get_raw_item(&self, id: &str) -> Result<Option<RawItem>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, site_id, domain, title, url, published_at, category, payload_json
             FROM raw_items WHERE id = ?1",
        )?;
        Ok(stmt.query_row(params![id], map_raw_item).optional()?)
    }

    /// Upserts one cell state row.
    pub fn upsert_cell_state(&self, row: &CellStateRow) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO cell_state (cell_id, attention_score, polarity, color,
                                     independent_sources, categories, velocity_5m, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(cell_id) DO UPDATE SET
                attention_score=excluded.attention_score,
                polarity=excluded.polarity,
                color=excluded.color,
                independent_sources=excluded.independent_sources,
                categories=excluded.categories,
                velocity_5m=excluded.velocity_5m,
                updated_at=excluded.updated_at",
            params![
                row.cell_id,
                row.attention_score,
                row.polarity,
                row.color,
                row.independent_sources,
                row.categories,
                row.velocity_5m,
                row.updated_at
            ],
        )?;
        Ok(())
    }

    /// Fetches one cell state row.
    pub fn get_cell_state(&self, cell_id: &str) -> Result<Option<CellStateRow>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT cell_id, attention_score, polarity, color,
                    independent_sources, categories, velocity_5m, updated_at
             FROM cell_state WHERE cell_id = ?1",
        )?;
        Ok(stmt
            .query_row(params![cell_id], |r| {
                Ok(CellStateRow {
                    cell_id: r.get(0)?,
                    attention_score: r.get(1)?,
                    polarity: r.get(2)?,
                    color: r.get(3)?,
                    independent_sources: r.get(4)?,
                    categories: r.get(5)?,
                    velocity_5m: r.get(6)?,
                    updated_at: r.get(7)?,
                })
            })
            .optional()?)
    }

    /// Sets the user pin weight for a cell.
    pub fn set_cell_pin(
        &self,
        cell_id: &str,
        weight: f64,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO cell_pins (cell_id, weight, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(cell_id) DO UPDATE SET weight=excluded.weight, updated_at=excluded.updated_at",
            params![cell_id, weight, now.to_rfc3339()],
        )?;
        Ok(())
    }

    /// Gets the user pin weight for a cell (default 1.0 when unset).
    pub fn get_cell_pin(&self, cell_id: &str) -> Result<f64, DbError> {
        let w = self
            .conn
            .query_row(
                "SELECT weight FROM cell_pins WHERE cell_id = ?1",
                params![cell_id],
                |r| r.get::<_, f64>(0),
            )
            .optional()?
            .unwrap_or(1.0);
        Ok(w)
    }

    /// Lists all 100 cell state rows including the v1.1 columns
    /// (`window_id`, `row_idx`, `col_idx`, `w_pin`, `dirty`, `is_mine`,
    /// `focus_tickers`), ordered by cell id.
    pub fn list_all_cell_states(&self) -> Result<Vec<FullCellStateRow>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT cell_id, attention_score, polarity, color,
                    independent_sources, categories, velocity_5m, updated_at,
                    window_id, row_idx, col_idx, w_pin, dirty, is_mine, focus_tickers
             FROM cell_state ORDER BY cell_id ASC",
        )?;
        let rows = stmt.query_map([], map_full_cell_state)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Upserts one cell state row including the v1.1 columns.
    pub fn upsert_cell_state_full(&self, row: &FullCellStateRow) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO cell_state (cell_id, attention_score, polarity, color,
                                     independent_sources, categories, velocity_5m, updated_at,
                                     window_id, row_idx, col_idx, w_pin, dirty, is_mine,
                                     focus_tickers)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(cell_id) DO UPDATE SET
                attention_score=excluded.attention_score,
                polarity=excluded.polarity,
                color=excluded.color,
                independent_sources=excluded.independent_sources,
                categories=excluded.categories,
                velocity_5m=excluded.velocity_5m,
                updated_at=excluded.updated_at,
                window_id=excluded.window_id,
                row_idx=excluded.row_idx,
                col_idx=excluded.col_idx,
                w_pin=excluded.w_pin,
                dirty=excluded.dirty,
                is_mine=excluded.is_mine,
                focus_tickers=excluded.focus_tickers",
            params![
                row.cell_id,
                row.attention_score,
                row.polarity,
                row.color,
                row.independent_sources,
                row.categories,
                row.velocity_5m,
                row.updated_at,
                row.window_id,
                row.row_idx,
                row.col_idx,
                row.w_pin,
                row.dirty,
                row.is_mine,
                row.focus_tickers
            ],
        )?;
        Ok(())
    }

    /// Takes all dirty cells and clears the flag in one transaction
    /// (read `WHERE dirty = 1`, then `UPDATE ... SET dirty = 0`).
    pub fn take_dirty_cells(&self) -> Result<Vec<DirtyCellRow>, DbError> {
        let mut rows = Vec::new();
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "SELECT cell_id, w_pin, focus_tickers, is_mine, updated_at
                 FROM cell_state WHERE dirty = 1 ORDER BY cell_id ASC",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok(DirtyCellRow {
                    cell_id: r.get(0)?,
                    w_pin: r.get(1)?,
                    focus_tickers: r.get(2)?,
                    is_mine: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })?;
            rows.extend(mapped.collect::<Result<Vec<_>, _>>()?);
        }
        tx.execute("UPDATE cell_state SET dirty = 0 WHERE dirty = 1", [])?;
        tx.commit()?;
        Ok(rows)
    }

    /// Flags one cell as dirty (e.g. after a heatmap state change).
    pub fn mark_cell_dirty(&self, cell_id: &str) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE cell_state SET dirty = 1, updated_at = ?2 WHERE cell_id = ?1",
            params![cell_id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Stores the tickers currently in focus for the given risk cells and
    /// flags those cells dirty (design doc §4: hold/watch focus routing).
    pub fn set_focus_tickers(
        &self,
        focus_code: Option<&str>,
        risk_cells: &[String],
        now_iso: &str,
    ) -> Result<(), DbError> {
        let json = serde_json::to_string(&focus_code.unwrap_or(""))?;
        let tx = self.conn.unchecked_transaction()?;
        for cell in risk_cells {
            tx.execute(
                "UPDATE cell_state
                    SET focus_tickers = ?2, dirty = 1, updated_at = ?3
                  WHERE cell_id = ?1",
                params![cell, json, now_iso],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Upserts a recommended pick (advisory data only — never an order).
    pub fn upsert_recommended_pick(&self, pick: &RecommendedPick) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO recommended_picks (id, pick_date, ticker, company_name, verdict, rank,
                                            evidence_cells, reference_price_low, reference_price_high,
                                            score_history_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                pick_date=excluded.pick_date,
                ticker=excluded.ticker,
                company_name=excluded.company_name,
                verdict=excluded.verdict,
                rank=excluded.rank,
                evidence_cells=excluded.evidence_cells,
                reference_price_low=excluded.reference_price_low,
                reference_price_high=excluded.reference_price_high,
                score_history_json=excluded.score_history_json",
            params![
                pick.id,
                pick.pick_date,
                pick.ticker,
                pick.company_name,
                pick.verdict,
                pick.rank,
                pick.evidence_cells,
                pick.reference_price_low,
                pick.reference_price_high,
                pick.score_history_json
            ],
        )?;
        Ok(())
    }

    /// Lists recommended picks for a date, ranked ascending.
    pub fn recommended_picks_for_date(
        &self,
        pick_date: &str,
    ) -> Result<Vec<RecommendedPick>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, pick_date, ticker, company_name, verdict, rank,
                    evidence_cells, reference_price_low, reference_price_high, score_history_json
             FROM recommended_picks WHERE pick_date = ?1 ORDER BY rank ASC, ticker ASC",
        )?;
        let rows = stmt.query_map(params![pick_date], map_recommended_pick)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Upserts a rich recommended pick (v1.1 advisory columns).
    pub fn upsert_rich_recommended_pick(&self, pick: &RichRecommendedPick) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO recommended_picks (id, pick_date, ticker, company_name, verdict, rank,
                                            evidence_cells, reference_price_low, reference_price_high,
                                            score_history_json, catalyst_summary_ko,
                                            take_profit_guide, stop_loss_guide, confidence,
                                            dart_fresh, gate_ok, mine_cells_clear, status,
                                            forward_score, scored_at, scored_result)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT(id) DO UPDATE SET
                pick_date=excluded.pick_date,
                ticker=excluded.ticker,
                company_name=excluded.company_name,
                verdict=excluded.verdict,
                rank=excluded.rank,
                evidence_cells=excluded.evidence_cells,
                reference_price_low=excluded.reference_price_low,
                reference_price_high=excluded.reference_price_high,
                score_history_json=excluded.score_history_json,
                catalyst_summary_ko=excluded.catalyst_summary_ko,
                take_profit_guide=excluded.take_profit_guide,
                stop_loss_guide=excluded.stop_loss_guide,
                confidence=excluded.confidence,
                dart_fresh=excluded.dart_fresh,
                gate_ok=excluded.gate_ok,
                mine_cells_clear=excluded.mine_cells_clear,
                status=excluded.status,
                forward_score=excluded.forward_score,
                scored_at=excluded.scored_at,
                scored_result=excluded.scored_result",
            params![
                pick.id,
                pick.pick_date,
                pick.ticker,
                pick.company_name,
                pick.verdict,
                pick.rank,
                pick.evidence_cells,
                pick.reference_price_low,
                pick.reference_price_high,
                pick.score_history_json,
                pick.catalyst_summary_ko,
                pick.take_profit_guide,
                pick.stop_loss_guide,
                pick.confidence,
                pick.dart_fresh,
                pick.gate_ok,
                pick.mine_cells_clear,
                pick.status,
                pick.forward_score,
                pick.scored_at,
                pick.scored_result
            ],
        )?;
        Ok(())
    }

    /// Lists rich recommended picks for a date, ranked ascending.
    pub fn list_rich_picks_for_date(
        &self,
        pick_date: &str,
    ) -> Result<Vec<RichRecommendedPick>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, pick_date, ticker, company_name, verdict, rank,
                    evidence_cells, reference_price_low, reference_price_high, score_history_json,
                    catalyst_summary_ko, take_profit_guide, stop_loss_guide, confidence,
                    dart_fresh, gate_ok, mine_cells_clear, status, forward_score, scored_at,
                    scored_result
             FROM recommended_picks WHERE pick_date = ?1 ORDER BY rank ASC, ticker ASC",
        )?;
        let rows = stmt.query_map(params![pick_date], map_rich_pick)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Updates the lifecycle status and forward-scoring result of a pick.
    pub fn update_pick_status_and_score(
        &self,
        id: &str,
        status: &str,
        forward_score: Option<f64>,
        scored_at: Option<&str>,
        scored_result: Option<&str>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE recommended_picks
                SET status = ?2, forward_score = ?3, scored_at = ?4, scored_result = ?5
              WHERE id = ?1",
            params![id, status, forward_score, scored_at, scored_result],
        )?;
        Ok(())
    }

    /// Lists picks that have been forward-scored (latest first).
    pub fn list_scored_picks(&self) -> Result<Vec<RichRecommendedPick>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, pick_date, ticker, company_name, verdict, rank,
                    evidence_cells, reference_price_low, reference_price_high, score_history_json,
                    catalyst_summary_ko, take_profit_guide, stop_loss_guide, confidence,
                    dart_fresh, gate_ok, mine_cells_clear, status, forward_score, scored_at,
                    scored_result
             FROM recommended_picks
             WHERE scored_at IS NOT NULL
             ORDER BY scored_at DESC, rank ASC, ticker ASC",
        )?;
        let rows = stmt.query_map([], map_rich_pick)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Lists the most recently published raw items (newest first).
    pub fn list_recent_raw_items(&self, limit: usize) -> Result<Vec<RawItem>, DbError> {
        let sql = format!(
            "SELECT id, site_id, domain, title, url, published_at, category, payload_json
             FROM raw_items ORDER BY published_at DESC LIMIT {}",
            limit as i64
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_raw_item)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Upserts one user watchlist/holding row keyed by (ticker, kind).
    #[allow(clippy::too_many_arguments)] // flat upsert signature mirrors the table columns
    pub fn upsert_watchlist_holding(
        &self,
        ticker: &str,
        name_ko: &str,
        kind: &str,
        quantity: Option<i64>,
        avg_price: Option<f64>,
        risk_cells: &[String],
        notes: Option<&str>,
        now_iso: &str,
    ) -> Result<WatchlistHolding, DbError> {
        let risk_cells_json = serde_json::to_string(risk_cells)?;
        // Preserve the original registration time on update.
        let registered_at: String = self
            .conn
            .query_row(
                "SELECT registered_at FROM user_watchlist_holdings
                 WHERE ticker = ?1 AND kind = ?2",
                params![ticker, kind],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| now_iso.to_string());
        self.conn.execute(
            "INSERT INTO user_watchlist_holdings (ticker, name_ko, kind, quantity, avg_price,
                                                  risk_cells, notes, registered_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(ticker, kind) DO UPDATE SET
                name_ko=excluded.name_ko,
                quantity=excluded.quantity,
                avg_price=excluded.avg_price,
                risk_cells=excluded.risk_cells,
                notes=excluded.notes,
                active=1,
                updated_at=excluded.updated_at",
            params![
                ticker,
                name_ko,
                kind,
                quantity,
                avg_price,
                risk_cells_json,
                notes,
                registered_at,
                now_iso
            ],
        )?;
        Ok(self
            .get_watchlist_holding(ticker, kind)?
            .expect("row exists after upsert"))
    }

    /// Fetches one watchlist row by (ticker, kind).
    fn get_watchlist_holding(
        &self,
        ticker: &str,
        kind: &str,
    ) -> Result<Option<WatchlistHolding>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ticker, name_ko, kind, quantity, avg_price, risk_cells, alert_level,
                    last_alert_at, last_alert_cell, replace_hint_ticker, replace_hint_reason,
                    active, notes, registered_at, updated_at
             FROM user_watchlist_holdings WHERE ticker = ?1 AND kind = ?2",
        )?;
        Ok(stmt
            .query_row(params![ticker, kind], map_watchlist_holding)
            .optional()?)
    }

    /// Soft-removes (deactivates) a watchlist row; returns whether an active
    /// row was found (a second call on the same id is a no-op → `false`).
    pub fn remove_watchlist_holding(&self, id: i64, now_iso: &str) -> Result<bool, DbError> {
        let n = self.conn.execute(
            "UPDATE user_watchlist_holdings SET active = 0, updated_at = ?2
             WHERE id = ?1 AND active = 1",
            params![id, now_iso],
        )?;
        Ok(n > 0)
    }

    /// Lists active (not soft-removed) watchlist rows, most recently updated
    /// first.
    pub fn list_active_watchlist(&self) -> Result<Vec<WatchlistHolding>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ticker, name_ko, kind, quantity, avg_price, risk_cells, alert_level,
                    last_alert_at, last_alert_cell, replace_hint_ticker, replace_hint_reason,
                    active, notes, registered_at, updated_at
             FROM user_watchlist_holdings
             WHERE active = 1
             ORDER BY updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map([], map_watchlist_holding)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Clears every holding's focus flag, then marks `ticker` (when `Some`)
    /// as the only focused row. Returns how many rows were set to focused.
    pub fn set_focus_holding_exclusive(&self, ticker: Option<&str>) -> Result<usize, DbError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("UPDATE user_watchlist_holdings SET is_focus = 0", [])?;
        let focused = if let Some(ticker) = ticker {
            tx.execute(
                "UPDATE user_watchlist_holdings SET is_focus = 1 WHERE ticker = ?1",
                params![ticker],
            )?
        } else {
            0
        };
        tx.commit()?;
        Ok(focused)
    }

    /// Updates quantity, average price, and note on one watchlist row.
    ///
    /// `None` leaves that column unchanged. Returns `false` when `id` does
    /// not exist. The `note` argument writes the `notes` column.
    pub fn update_watchlist_holding_fields(
        &self,
        id: i64,
        quantity: Option<i64>,
        avg_price: Option<f64>,
        note: Option<&str>,
    ) -> Result<bool, DbError> {
        let exists = self
            .conn
            .query_row(
                "SELECT 1 FROM user_watchlist_holdings WHERE id = ?1",
                params![id],
                |_| Ok(1i64),
            )
            .optional()?
            .is_some();
        if !exists {
            return Ok(false);
        }
        let now = Utc::now().to_rfc3339();
        if let Some(quantity) = quantity {
            self.conn.execute(
                "UPDATE user_watchlist_holdings
                    SET quantity = ?2, updated_at = ?3
                  WHERE id = ?1",
                params![id, quantity, now],
            )?;
        }
        if let Some(avg_price) = avg_price {
            self.conn.execute(
                "UPDATE user_watchlist_holdings
                    SET avg_price = ?2, updated_at = ?3
                  WHERE id = ?1",
                params![id, avg_price, now],
            )?;
        }
        if let Some(note) = note {
            self.conn.execute(
                "UPDATE user_watchlist_holdings
                    SET notes = ?2, updated_at = ?3
                  WHERE id = ?1",
                params![id, note, now],
            )?;
        }
        Ok(true)
    }

    /// Deletes recommended picks for `date` whose ticker is not in
    /// `keep_tickers`. An empty keep-list deletes every pick on that date.
    /// Returns the number of deleted rows.
    pub fn delete_stale_picks_for_date(
        &self,
        date: &str,
        keep_tickers: &[String],
    ) -> Result<usize, DbError> {
        let picks = self.recommended_picks_for_date(date)?;
        let mut deleted = 0usize;
        for pick in picks {
            if keep_tickers.iter().any(|ticker| ticker == &pick.ticker) {
                continue;
            }
            deleted += self.conn.execute(
                "DELETE FROM recommended_picks WHERE id = ?1",
                params![pick.id],
            )?;
        }
        Ok(deleted)
    }

    /// Records the latest alert verdict for a watchlist row.
    pub fn update_watchlist_alert(
        &self,
        id: i64,
        alert_level: &str,
        last_alert_cell: Option<&str>,
        replace_hint_ticker: Option<&str>,
        replace_hint_reason: Option<&str>,
        now_iso: &str,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE user_watchlist_holdings
                SET alert_level = ?2,
                    last_alert_at = ?3,
                    last_alert_cell = ?4,
                    replace_hint_ticker = ?5,
                    replace_hint_reason = ?6,
                    updated_at = ?7
              WHERE id = ?1",
            params![
                id,
                alert_level,
                now_iso,
                last_alert_cell,
                replace_hint_ticker,
                replace_hint_reason,
                now_iso
            ],
        )?;
        Ok(())
    }

    /// Upserts one connector health row.
    pub fn upsert_connector_health(&self, row: &ConnectorHealthRow) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO connector_health (site_id, category, route_tier, feasibility,
                                           circuit_state, consecutive_failures, last_success_at,
                                           last_failure_at, last_latency_ms, tokens_available,
                                           bucket_per_min, key_configured, fallback_site_id,
                                           dart_last_ok_at, dart_fail_closed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(site_id) DO UPDATE SET
                category=excluded.category,
                route_tier=excluded.route_tier,
                feasibility=excluded.feasibility,
                circuit_state=excluded.circuit_state,
                consecutive_failures=excluded.consecutive_failures,
                last_success_at=excluded.last_success_at,
                last_failure_at=excluded.last_failure_at,
                last_latency_ms=excluded.last_latency_ms,
                tokens_available=excluded.tokens_available,
                bucket_per_min=excluded.bucket_per_min,
                key_configured=excluded.key_configured,
                fallback_site_id=excluded.fallback_site_id,
                dart_last_ok_at=excluded.dart_last_ok_at,
                dart_fail_closed=excluded.dart_fail_closed,
                updated_at=excluded.updated_at",
            params![
                row.site_id,
                row.category,
                row.route_tier,
                row.feasibility,
                row.circuit_state,
                row.consecutive_failures,
                row.last_success_at,
                row.last_failure_at,
                row.last_latency_ms,
                row.tokens_available,
                row.bucket_per_min,
                row.key_configured,
                row.fallback_site_id,
                row.dart_last_ok_at,
                row.dart_fail_closed,
                row.updated_at
            ],
        )?;
        Ok(())
    }

    /// Lists all connector health rows, ordered by site id.
    pub fn list_connector_health(&self) -> Result<Vec<ConnectorHealthRow>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT site_id, category, route_tier, feasibility, circuit_state,
                    consecutive_failures, last_success_at, last_failure_at, last_latency_ms,
                    tokens_available, bucket_per_min, key_configured, fallback_site_id,
                    dart_last_ok_at, dart_fail_closed, updated_at
             FROM connector_health ORDER BY site_id ASC",
        )?;
        let rows = stmt.query_map([], map_connector_health)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Deletes health rows whose site id is not in the current spec set.
    /// A removed connector must not keep a live health row.
    pub fn retain_connector_health(&self, site_ids: &[String]) -> Result<usize, DbError> {
        if site_ids.is_empty() {
            return Ok(self.conn.execute("DELETE FROM connector_health", [])?);
        }
        let mut marks = String::new();
        for (index, _) in site_ids.iter().enumerate() {
            if index > 0 {
                marks.push(',');
            }
            marks.push('?');
        }
        let sql = format!("DELETE FROM connector_health WHERE site_id NOT IN ({marks})");
        Ok(self
            .conn
            .execute(&sql, rusqlite::params_from_iter(site_ids.iter()))?)
    }

    /// Inserts a Jev decision.
    pub fn insert_jev_decision(
        &self,
        id: &str,
        decided_at: DateTime<Utc>,
        ticker: Option<&str>,
        action: &str,
        rationale: Option<&str>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO jev_decisions (id, decided_at, ticker, action, rationale) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, decided_at.to_rfc3339(), ticker, action, rationale],
        )?;
        Ok(())
    }

    /// Inserts an OpenBot briefing (from the atomic JSON bridge).
    pub fn insert_openbot_briefing(
        &self,
        id: &str,
        briefing_date: &str,
        payload_json: &str,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO openbot_briefings (id, briefing_date, payload_json) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET payload_json=excluded.payload_json",
            params![id, briefing_date, payload_json],
        )?;
        Ok(())
    }

    /// Upserts one quality-scored evidence row keyed by `item_hash`.
    pub fn upsert_raw_item_signal(&self, row: &RawItemSignalRow) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO raw_item_signals (item_hash, site_id, category, route_tier,
                                           title, url, published_at, cell_ids_json,
                                           ticker_hints_json, polarity, trust_weight,
                                           quality_score, quality_grade, cluster_u,
                                           ingested_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(item_hash) DO UPDATE SET
                site_id=excluded.site_id,
                category=excluded.category,
                route_tier=excluded.route_tier,
                title=excluded.title,
                url=excluded.url,
                published_at=excluded.published_at,
                cell_ids_json=excluded.cell_ids_json,
                ticker_hints_json=excluded.ticker_hints_json,
                polarity=excluded.polarity,
                trust_weight=excluded.trust_weight,
                quality_score=excluded.quality_score,
                quality_grade=excluded.quality_grade,
                cluster_u=excluded.cluster_u,
                ingested_at=excluded.ingested_at",
            params![
                row.item_hash,
                row.site_id,
                row.category,
                row.route_tier,
                row.title,
                row.url,
                row.published_at,
                row.cell_ids_json,
                row.ticker_hints_json,
                row.polarity,
                row.trust_weight,
                row.quality_score,
                row.quality_grade,
                row.cluster_u,
                row.ingested_at
            ],
        )?;
        Ok(())
    }

    /// Lists the highest-quality recent evidence rows that touch one cell.
    ///
    /// Matches `cell_ids_json LIKE '%"C03-02"%'` so the JSON array membership
    /// is resolved by SQLite; ties break by newest ingest.
    pub fn list_recent_evidence_for_cell(
        &self,
        cell_id: &str,
        limit: usize,
    ) -> Result<Vec<RawItemSignalRow>, DbError> {
        let pattern = format!("%\"{cell_id}\"%");
        let sql = format!(
            "SELECT {} FROM raw_item_signals
              WHERE cell_ids_json LIKE ?1
              ORDER BY quality_score DESC, ingested_at DESC
              LIMIT {}",
            RAW_ITEM_SIGNAL_COLS, limit as i64
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![pattern], map_raw_item_signal)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Lists the highest-quality recent evidence rows for any of `cell_ids`.
    ///
    /// One SQL round trip; each cell id is matched as an exact JSON string
    /// token so `C03-02` never matches `C03-20`.
    pub fn list_recent_evidence_for_cells(
        &self,
        cell_ids: &[&str],
        limit: usize,
    ) -> Result<Vec<RawItemSignalRow>, DbError> {
        if cell_ids.is_empty() {
            return Ok(Vec::new());
        }
        let clauses: Vec<String> = (1..=cell_ids.len())
            .map(|i| format!("cell_ids_json LIKE ?{i}"))
            .collect();
        let sql = format!(
            "SELECT {} FROM raw_item_signals
              WHERE {}
              ORDER BY quality_score DESC, ingested_at DESC
              LIMIT {}",
            RAW_ITEM_SIGNAL_COLS,
            clauses.join(" OR "),
            limit as i64
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let pattern_params: Vec<String> = cell_ids.iter().map(|c| format!("%\"{c}\"%")).collect();
        let rows = stmt.query_map(
            rusqlite::params_from_iter(pattern_params),
            map_raw_item_signal,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Lists the newest evidence rows, newest ingest first.
    pub fn list_recent_raw_item_signals(
        &self,
        limit: usize,
    ) -> Result<Vec<RawItemSignalRow>, DbError> {
        let sql = format!(
            "SELECT {RAW_ITEM_SIGNAL_COLS} FROM raw_item_signals
              ORDER BY ingested_at DESC
              LIMIT {}",
            limit as i64
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_raw_item_signal)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Lists every evidence row. Boot sanitization is the caller.
    pub fn list_all_raw_item_signals(&self) -> Result<Vec<RawItemSignalRow>, DbError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RAW_ITEM_SIGNAL_COLS} FROM raw_item_signals ORDER BY ingested_at ASC"
        ))?;
        let rows = stmt.query_map([], map_raw_item_signal)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Rewrites `cell_ids_json` when the stored text differs. Returns rows changed.
    pub fn update_raw_item_signal_cells(
        &self,
        item_hash: &str,
        cell_ids_json: &str,
    ) -> Result<usize, DbError> {
        Ok(self.conn.execute(
            "UPDATE raw_item_signals SET cell_ids_json = ?2
              WHERE item_hash = ?1 AND cell_ids_json != ?2",
            params![item_hash, cell_ids_json],
        )?)
    }

    /// Sets the mine flag when it differs. Returns rows changed.
    pub fn set_cell_is_mine(&self, cell_id: &str, is_mine: i64) -> Result<usize, DbError> {
        Ok(self.conn.execute(
            "UPDATE cell_state SET is_mine = ?2 WHERE cell_id = ?1 AND is_mine != ?2",
            params![cell_id, is_mine],
        )?)
    }

    /// Zeroes attention on a cell that no longer has a routed signal.
    ///
    /// A row that is already idle and already has `is_mine` is left untouched.
    pub fn clear_unreferenced_cell_attention(
        &self,
        cell_id: &str,
        is_mine: i64,
    ) -> Result<usize, DbError> {
        Ok(self.conn.execute(
            "UPDATE cell_state
                SET attention_score = 0, polarity = 0, color = 'dark_glass',
                    independent_sources = 0, categories = 0, velocity_5m = 0,
                    is_mine = ?2, dirty = 1, updated_at = ?3
              WHERE cell_id = ?1
                AND (attention_score != 0 OR polarity != 0 OR independent_sources != 0
                     OR categories != 0 OR velocity_5m != 0 OR color != 'dark_glass'
                     OR is_mine != ?2)",
            params![cell_id, is_mine, Utc::now().to_rfc3339()],
        )?)
    }

    /// Counts all quality-scored evidence rows.
    pub fn count_raw_item_signals(&self) -> Result<i64, DbError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM raw_item_signals", [], |r| r.get(0))?)
    }

    /// Quality breakdown over the evidence registry:
    /// `(total, grade_a, grade_b, avg_score)`.
    pub fn raw_item_quality_breakdown(&self) -> Result<(i64, i64, i64, f64), DbError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*),
                    SUM(CASE WHEN quality_grade = 'A' THEN 1 ELSE 0 END),
                    SUM(CASE WHEN quality_grade = 'B' THEN 1 ELSE 0 END),
                    AVG(quality_score)
               FROM raw_item_signals",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                    r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                ))
            },
        )?)
    }

    /// Inserts one hourly situation snapshot and returns its row id.
    pub fn insert_hourly_snapshot(&self, row: &HourlySituationSnapshotRow) -> Result<i64, DbError> {
        self.conn.execute(
            "INSERT INTO hourly_situation_snapshots (checked_at, kst_hour_bucket, regime,
                                                     prev_regime, lit_cells_count,
                                                     avg_quality_score, newly_lit_json,
                                                     cooled_json, flipped_json, summary_ko,
                                                     evidence_digest_json, snapshot_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                row.checked_at,
                row.kst_hour_bucket,
                row.regime,
                row.prev_regime,
                row.lit_cells_count,
                row.avg_quality_score,
                row.newly_lit_json,
                row.cooled_json,
                row.flipped_json,
                row.summary_ko,
                row.evidence_digest_json,
                row.snapshot_json
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Lists hourly snapshots, newest first.
    pub fn list_hourly_snapshots(
        &self,
        limit: usize,
    ) -> Result<Vec<HourlySituationSnapshotRow>, DbError> {
        let sql = format!(
            "SELECT {} FROM hourly_situation_snapshots
              ORDER BY checked_at DESC, id DESC LIMIT {}",
            SNAP_COLS, limit as i64
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_hourly_snapshot)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Returns the most recent hourly snapshot, if any.
    pub fn latest_hourly_snapshot(&self) -> Result<Option<HourlySituationSnapshotRow>, DbError> {
        let mut stmt = self.conn.prepare(
            // SNAP_COLS substituted via positional args below.
            "SELECT id, checked_at, kst_hour_bucket, regime, prev_regime,
                    lit_cells_count, avg_quality_score, newly_lit_json, cooled_json,
                    flipped_json, summary_ko, evidence_digest_json, snapshot_json
             FROM hourly_situation_snapshots
              ORDER BY checked_at DESC, id DESC LIMIT 1",
        )?;
        Ok(stmt.query_row([], map_hourly_snapshot).optional()?)
    }
}

/// Column list shared by the `raw_item_signals` readers.
const RAW_ITEM_SIGNAL_COLS: &str = "item_hash, site_id, category, route_tier, title, url,
    published_at, cell_ids_json, ticker_hints_json, polarity, trust_weight, quality_score,
    quality_grade, cluster_u, ingested_at";

/// Column list shared by the `hourly_situation_snapshots` readers.
const SNAP_COLS: &str = "id, checked_at, kst_hour_bucket, regime, prev_regime,
    lit_cells_count, avg_quality_score, newly_lit_json, cooled_json, flipped_json,
    summary_ko, evidence_digest_json, snapshot_json";

fn map_raw_item_signal(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawItemSignalRow> {
    Ok(RawItemSignalRow {
        item_hash: r.get(0)?,
        site_id: r.get(1)?,
        category: r.get(2)?,
        route_tier: r.get(3)?,
        title: r.get(4)?,
        url: r.get(5)?,
        published_at: r.get(6)?,
        cell_ids_json: r.get(7)?,
        ticker_hints_json: r.get(8)?,
        polarity: r.get(9)?,
        trust_weight: r.get(10)?,
        quality_score: r.get(11)?,
        quality_grade: r.get(12)?,
        cluster_u: r.get(13)?,
        ingested_at: r.get(14)?,
    })
}

fn map_hourly_snapshot(r: &rusqlite::Row<'_>) -> rusqlite::Result<HourlySituationSnapshotRow> {
    Ok(HourlySituationSnapshotRow {
        id: r.get(0)?,
        checked_at: r.get(1)?,
        kst_hour_bucket: r.get(2)?,
        regime: r.get(3)?,
        prev_regime: r.get(4)?,
        lit_cells_count: r.get(5)?,
        avg_quality_score: r.get(6)?,
        newly_lit_json: r.get(7)?,
        cooled_json: r.get(8)?,
        flipped_json: r.get(9)?,
        summary_ko: r.get(10)?,
        evidence_digest_json: r.get(11)?,
        snapshot_json: r.get(12)?,
    })
}

fn map_raw_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawItem> {
    Ok(RawItem {
        id: r.get(0)?,
        site_id: r.get(1)?,
        domain: r.get(2)?,
        title: r.get(3)?,
        url: r.get(4)?,
        published_at: r.get(5)?,
        category: r.get(6)?,
        payload_json: r.get(7)?,
    })
}

fn map_recommended_pick(r: &rusqlite::Row<'_>) -> rusqlite::Result<RecommendedPick> {
    Ok(RecommendedPick {
        id: r.get(0)?,
        pick_date: r.get(1)?,
        ticker: r.get(2)?,
        company_name: r.get(3)?,
        verdict: r.get(4)?,
        rank: r.get(5)?,
        evidence_cells: r.get(6)?,
        reference_price_low: r.get(7)?,
        reference_price_high: r.get(8)?,
        score_history_json: r.get(9)?,
    })
}

fn map_full_cell_state(r: &rusqlite::Row<'_>) -> rusqlite::Result<FullCellStateRow> {
    Ok(FullCellStateRow {
        cell_id: r.get(0)?,
        attention_score: r.get(1)?,
        polarity: r.get(2)?,
        color: r.get(3)?,
        independent_sources: r.get(4)?,
        categories: r.get(5)?,
        velocity_5m: r.get(6)?,
        updated_at: r.get(7)?,
        window_id: r.get(8)?,
        row_idx: r.get(9)?,
        col_idx: r.get(10)?,
        w_pin: r.get(11)?,
        dirty: r.get(12)?,
        is_mine: r.get(13)?,
        focus_tickers: r.get(14)?,
    })
}

fn map_rich_pick(r: &rusqlite::Row<'_>) -> rusqlite::Result<RichRecommendedPick> {
    Ok(RichRecommendedPick {
        id: r.get(0)?,
        pick_date: r.get(1)?,
        ticker: r.get(2)?,
        company_name: r.get(3)?,
        verdict: r.get(4)?,
        rank: r.get(5)?,
        evidence_cells: r.get(6)?,
        reference_price_low: r.get(7)?,
        reference_price_high: r.get(8)?,
        score_history_json: r.get(9)?,
        catalyst_summary_ko: r.get(10)?,
        take_profit_guide: r.get(11)?,
        stop_loss_guide: r.get(12)?,
        confidence: r.get(13)?,
        dart_fresh: r.get(14)?,
        gate_ok: r.get(15)?,
        mine_cells_clear: r.get(16)?,
        status: r.get(17)?,
        forward_score: r.get(18)?,
        scored_at: r.get(19)?,
        scored_result: r.get(20)?,
    })
}

fn map_watchlist_holding(r: &rusqlite::Row<'_>) -> rusqlite::Result<WatchlistHolding> {
    Ok(WatchlistHolding {
        id: r.get(0)?,
        ticker: r.get(1)?,
        name_ko: r.get(2)?,
        kind: r.get(3)?,
        quantity: r.get(4)?,
        avg_price: r.get(5)?,
        risk_cells: r.get(6)?,
        alert_level: r.get(7)?,
        last_alert_at: r.get(8)?,
        last_alert_cell: r.get(9)?,
        replace_hint_ticker: r.get(10)?,
        replace_hint_reason: r.get(11)?,
        active: r.get(12)?,
        notes: r.get(13)?,
        registered_at: r.get(14)?,
        updated_at: r.get(15)?,
    })
}

fn map_connector_health(r: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectorHealthRow> {
    Ok(ConnectorHealthRow {
        site_id: r.get(0)?,
        category: r.get(1)?,
        route_tier: r.get(2)?,
        feasibility: r.get(3)?,
        circuit_state: r.get(4)?,
        consecutive_failures: r.get(5)?,
        last_success_at: r.get(6)?,
        last_failure_at: r.get(7)?,
        last_latency_ms: r.get(8)?,
        tokens_available: r.get(9)?,
        bucket_per_min: r.get(10)?,
        key_configured: r.get(11)?,
        fallback_site_id: r.get(12)?,
        dart_last_ok_at: r.get(13)?,
        dart_fail_closed: r.get(14)?,
        updated_at: r.get(15)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(n: u32) -> RawItem {
        RawItem {
            id: format!("hash-{n}"),
            site_id: "fred".into(),
            domain: "fred.stlouisfed.org".into(),
            title: format!("CPI report {n}"),
            url: format!("https://fred.stlouisfed.org/series/{n}"),
            published_at: "2026-11-27T09:00:00Z".into(),
            category: "C01".into(),
            payload_json: "{}".into(),
        }
    }

    #[test]
    fn opens_memory_db_with_wal_settings() {
        let db = Db::open_in_memory().unwrap();
        // In-memory DBs report journal_mode=memory even after PRAGMA; verify
        // the pragma call succeeds and busy_timeout is applied.
        assert_eq!(db.busy_timeout_ms().unwrap(), BUSY_TIMEOUT_MS as i64);
        let tables = db.table_names().unwrap();
        for t in [
            Table::RawItems,
            Table::CellState,
            Table::OpenbotBriefings,
            Table::JevDecisions,
            Table::RecommendedPicks,
            Table::CellPins,
        ] {
            assert!(
                tables.iter().any(|name| name == t.as_str()),
                "missing {}",
                t.as_str()
            );
        }
    }

    #[test]
    fn file_db_uses_wal_journal_mode() {
        let dir = std::env::temp_dir().join(format!("cockpit_db_test_{}", std::process::id()));
        let path = dir.join("test.db");
        let db = Db::open(&path).unwrap();
        assert_eq!(db.journal_mode().unwrap(), "wal");
        assert_eq!(db.busy_timeout_ms().unwrap(), BUSY_TIMEOUT_MS as i64);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn seeds_100_cell_state_rows() {
        let db = Db::open_in_memory().unwrap();
        let row = db.get_cell_state("C01-01").unwrap().expect("seeded");
        assert_eq!(row.color, "dark_glass");
        assert_eq!(row.attention_score, 0.0);
        assert!(db.get_cell_state("C10-10").unwrap().is_some());
        assert!(db.get_cell_state("C11-01").unwrap().is_none());
    }

    #[test]
    fn raw_item_crud_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.count_raw_items().unwrap(), 0);
        db.upsert_raw_item(&sample_item(1)).unwrap();
        db.upsert_raw_item(&sample_item(2)).unwrap();
        // Idempotent upsert.
        db.upsert_raw_item(&sample_item(1)).unwrap();
        assert_eq!(db.count_raw_items().unwrap(), 2);
        let got = db.get_raw_item("hash-1").unwrap().unwrap();
        assert_eq!(got.title, "CPI report 1");
        assert_eq!(got.site_id, "fred");
        assert!(db.get_raw_item("missing").unwrap().is_none());
    }

    #[test]
    fn cell_state_upsert_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let row = CellStateRow {
            cell_id: "C03-01".into(),
            attention_score: 0.83,
            polarity: -0.5,
            color: "crimson".into(),
            independent_sources: 4,
            categories: 2,
            velocity_5m: 1,
            updated_at: "2026-11-27T09:00:00Z".into(),
        };
        db.upsert_cell_state(&row).unwrap();
        let got = db.get_cell_state("C03-01").unwrap().unwrap();
        assert_eq!(got, row);
        // Update overwrites.
        let mut row2 = row.clone();
        row2.attention_score = 0.1;
        row2.color = "dark_glass".into();
        db.upsert_cell_state(&row2).unwrap();
        assert_eq!(
            db.get_cell_state("C03-01")
                .unwrap()
                .unwrap()
                .attention_score,
            0.1
        );
    }

    #[test]
    fn cell_pin_default_and_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.get_cell_pin("C05-04").unwrap(), 1.0);
        let now = Utc::now();
        db.set_cell_pin("C05-04", 2.0, now).unwrap();
        assert_eq!(db.get_cell_pin("C05-04").unwrap(), 2.0);
        db.set_cell_pin("C05-04", 0.0, now).unwrap();
        assert_eq!(db.get_cell_pin("C05-04").unwrap(), 0.0);
    }

    #[test]
    fn recommended_pick_upsert_and_list_by_date() {
        let db = Db::open_in_memory().unwrap();
        let pick = |rank: i64, ticker: &str| RecommendedPick {
            id: format!("pick-20261127-{ticker}"),
            pick_date: "2026-11-27".into(),
            ticker: ticker.into(),
            company_name: "테스트전자".into(),
            verdict: if rank == 1 { "BUY" } else { "WATCH" }.into(),
            rank,
            evidence_cells: "C03-01,C09-02,C10-06".into(),
            reference_price_low: Some(70_000.0),
            reference_price_high: Some(75_000.0),
            score_history_json: r#"[{"at":"2026-11-27T09:00:00Z","score":0.83}]"#.into(),
        };
        db.upsert_recommended_pick(&pick(2, "000660")).unwrap();
        db.upsert_recommended_pick(&pick(1, "005930")).unwrap();
        // Idempotent upsert on the same id.
        db.upsert_recommended_pick(&pick(1, "005930")).unwrap();
        let picks = db.recommended_picks_for_date("2026-11-27").unwrap();
        assert_eq!(picks.len(), 2);
        assert_eq!(picks[0].ticker, "005930"); // rank 1 first
        assert_eq!(picks[0].verdict, "BUY");
        assert_eq!(picks[1].ticker, "000660");
        // Update overwrites (verdict changes on re-upsert).
        let mut updated = pick(1, "005930");
        updated.verdict = "HOLD".into();
        db.upsert_recommended_pick(&updated).unwrap();
        let picks = db.recommended_picks_for_date("2026-11-27").unwrap();
        assert_eq!(picks.len(), 2);
        assert_eq!(picks[0].verdict, "HOLD");
        // No picks on another date.
        assert!(db
            .recommended_picks_for_date("2026-11-28")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn jev_and_briefing_inserts() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc::now();
        db.insert_jev_decision("j-1", now, Some("005930"), "BUY", Some("U=4 K=3"))
            .unwrap();
        db.insert_openbot_briefing("b-1", "2026-11-27", r#"{"picks":[]}"#)
            .unwrap();
        // Duplicate briefing id upserts.
        db.insert_openbot_briefing("b-1", "2026-11-27", r#"{"picks":[1]}"#)
            .unwrap();
    }

    #[test]
    fn seeds_window_grid_and_mine_flags() {
        let db = Db::open_in_memory().unwrap();
        let all = db.list_all_cell_states().unwrap();
        assert_eq!(all.len(), 100);
        let c0101 = &all[0];
        assert_eq!(c0101.cell_id, "C01-01");
        assert_eq!(c0101.window_id, "C01");
        assert_eq!(c0101.row_idx, 0);
        assert_eq!(c0101.col_idx, 0);
        assert_eq!(c0101.w_pin, 1.0);
        assert_eq!(c0101.dirty, 0);
        // C01-06 is the 6th column → second grid row (row_idx=1, col_idx=0).
        let c0106 = all.iter().find(|c| c.cell_id == "C01-06").unwrap();
        assert_eq!((c0106.row_idx, c0106.col_idx), (1, 0));
        // MINE-shield flags only on C09-06 / C09-07.
        let mine: Vec<&str> = all
            .iter()
            .filter(|c| c.is_mine == 1)
            .map(|c| c.cell_id.as_str())
            .collect();
        assert_eq!(mine, vec!["C09-06", "C09-07"]);
    }

    #[test]
    fn cell_pin_trigger_syncs_w_pin_and_dirty() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc::now();
        db.set_cell_pin("C05-04", 2.0, now).unwrap();
        let full = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|c| c.cell_id == "C05-04")
            .unwrap();
        assert_eq!(full.w_pin, 2.0);
        assert_eq!(full.dirty, 1);
        // Update path of the trigger also fires.
        db.set_cell_pin("C05-04", 0.0, now).unwrap();
        let full = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|c| c.cell_id == "C05-04")
            .unwrap();
        assert_eq!(full.w_pin, 0.0);
        assert_eq!(full.dirty, 1);
    }

    #[test]
    fn dirty_cells_take_and_mark() {
        let db = Db::open_in_memory().unwrap();
        // Empty at seed time.
        assert!(db.take_dirty_cells().unwrap().is_empty());
        db.mark_cell_dirty("C02-03").unwrap();
        db.mark_cell_dirty("C02-04").unwrap();
        let taken = db.take_dirty_cells().unwrap();
        let ids: Vec<&str> = taken.iter().map(|c| c.cell_id.as_str()).collect();
        assert_eq!(ids, vec!["C02-03", "C02-04"]);
        // Consumed: the flag is cleared transactionally.
        assert!(db.take_dirty_cells().unwrap().is_empty());
        let states = db.list_all_cell_states().unwrap();
        assert!(states.iter().all(|c| c.dirty == 0));
        // Marking an unknown cell is a silent no-op.
        db.mark_cell_dirty("C99-99").unwrap();
    }

    #[test]
    fn focus_tickers_update_and_flag_dirty() {
        let db = Db::open_in_memory().unwrap();
        let cells = vec!["C09-08".to_string(), "C01-03".to_string()];
        db.set_focus_tickers(Some("005930"), &cells, "2026-11-27T09:00:00Z")
            .unwrap();
        let states = db.list_all_cell_states().unwrap();
        let c0908 = states.iter().find(|c| c.cell_id == "C09-08").unwrap();
        assert_eq!(c0908.focus_tickers, "\"005930\"");
        assert_eq!(c0908.dirty, 1);
        let c0103 = states.iter().find(|c| c.cell_id == "C01-03").unwrap();
        assert_eq!(c0103.focus_tickers, "\"005930\"");
        // Other cells untouched.
        let c0201 = states.iter().find(|c| c.cell_id == "C02-01").unwrap();
        assert_eq!(c0201.focus_tickers, "[]");
        assert_eq!(c0201.dirty, 0);
        // None clears the focus back to an empty marker.
        db.set_focus_tickers(None, &cells, "2026-11-27T09:05:00Z")
            .unwrap();
        let states = db.list_all_cell_states().unwrap();
        let c0908 = states.iter().find(|c| c.cell_id == "C09-08").unwrap();
        assert_eq!(c0908.focus_tickers, "\"\"");
    }

    #[test]
    fn full_cell_state_round_trip() {
        let db = Db::open_in_memory().unwrap();
        let row = FullCellStateRow {
            cell_id: "C03-01".into(),
            attention_score: 0.9,
            polarity: -0.4,
            color: "crimson".into(),
            independent_sources: 5,
            categories: 3,
            velocity_5m: 2,
            updated_at: "2026-11-27T09:00:00Z".into(),
            window_id: "C03".into(),
            row_idx: 0,
            col_idx: 0,
            w_pin: 1.5,
            dirty: 1,
            is_mine: 0,
            focus_tickers: r#"["005930"]"#.into(),
        };
        db.upsert_cell_state_full(&row).unwrap();
        let got = db.list_all_cell_states().unwrap();
        let c0301 = got.iter().find(|c| c.cell_id == "C03-01").unwrap();
        assert_eq!(c0301, &row);
    }

    #[test]
    fn watchlist_upsert_list_alert_and_soft_remove() {
        let db = Db::open_in_memory().unwrap();
        let risk = vec!["C09-08".to_string(), "C01-03".to_string()];
        let h = db
            .upsert_watchlist_holding(
                "005930",
                "삼성전자",
                "HOLDING",
                Some(100),
                Some(70_000.0),
                &risk,
                Some("메인 보유"),
                "2026-11-27T09:00:00Z",
            )
            .unwrap();
        assert_eq!(h.risk_cells, r#"["C09-08","C01-03"]"#);
        assert_eq!(h.alert_level, "NONE");
        assert_eq!(h.active, 1);
        // Re-upsert updates in place, preserving registered_at and id.
        let h2 = db
            .upsert_watchlist_holding(
                "005930",
                "삼성전자",
                "HOLDING",
                Some(150),
                Some(71_000.0),
                &risk,
                None,
                "2026-11-27T10:00:00Z",
            )
            .unwrap();
        assert_eq!(h2.id, h.id);
        assert_eq!(h2.registered_at, "2026-11-27T09:00:00Z");
        assert_eq!(h2.quantity, Some(150));
        assert_eq!(h2.notes, None);
        // WATCH row with the same ticker is a separate (ticker, kind) row.
        let w = db
            .upsert_watchlist_holding(
                "005930",
                "삼성전자",
                "WATCH",
                None,
                None,
                &risk,
                None,
                "2026-11-27T10:00:00Z",
            )
            .unwrap();
        assert_ne!(w.id, h.id);
        assert_eq!(db.list_active_watchlist().unwrap().len(), 2);
        // Alert update.
        db.update_watchlist_alert(
            h.id,
            "ALERT",
            Some("C09-08"),
            Some("000660"),
            Some("지뢰 셀 급등보"),
            "2026-11-27T11:00:00Z",
        )
        .unwrap();
        let listed = db.list_active_watchlist().unwrap();
        let alerted = listed.iter().find(|r| r.id == h.id).unwrap();
        assert_eq!(alerted.alert_level, "ALERT");
        assert_eq!(alerted.last_alert_cell.as_deref(), Some("C09-08"));
        assert_eq!(alerted.replace_hint_ticker.as_deref(), Some("000660"));
        // Soft remove hides the row but keeps it in the table.
        assert!(db
            .remove_watchlist_holding(w.id, "2026-11-27T12:00:00Z")
            .unwrap());
        assert!(!db
            .remove_watchlist_holding(w.id, "2026-11-27T12:00:00Z")
            .unwrap());
        let listed = db.list_active_watchlist().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, h.id);
        assert_eq!(db.count_raw_items().unwrap(), 0); // unrelated sanity
    }

    #[test]
    fn connector_health_round_trip() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.list_connector_health().unwrap().is_empty());
        let row = ConnectorHealthRow {
            site_id: "dart".into(),
            category: "C09".into(),
            route_tier: "1".into(),
            feasibility: "KEY_REQUIRED".into(),
            circuit_state: "OPEN".into(),
            consecutive_failures: 3,
            last_success_at: Some("2026-11-27T08:00:00Z".into()),
            last_failure_at: Some("2026-11-27T08:59:00Z".into()),
            last_latency_ms: Some(812),
            tokens_available: 0.5,
            bucket_per_min: 6.0,
            key_configured: 1,
            fallback_site_id: Some("kind".into()),
            dart_last_ok_at: Some("2026-11-27T08:00:00Z".into()),
            dart_fail_closed: 1,
            updated_at: "2026-11-27T09:00:00Z".into(),
        };
        db.upsert_connector_health(&row).unwrap();
        // Upsert overwrites by site_id.
        let mut updated = row.clone();
        updated.circuit_state = "CLOSED".into();
        updated.consecutive_failures = 0;
        db.upsert_connector_health(&updated).unwrap();
        let all = db.list_connector_health().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], updated);
        // Defaults applied for sparse rows (serde defaults mirror SQL ones).
        let sparse = ConnectorHealthRow {
            site_id: "fred".into(),
            updated_at: "2026-11-27T09:00:00Z".into(),
            ..Default::default()
        };
        db.upsert_connector_health(&sparse).unwrap();
        let all = db.list_connector_health().unwrap();
        assert_eq!(all.len(), 2);
        let fred = all.iter().find(|r| r.site_id == "fred").unwrap();
        assert_eq!(fred.circuit_state, "CLOSED");
        assert_eq!(fred.consecutive_failures, 0);
        assert_eq!(fred.tokens_available, 0.0);
        assert_eq!(fred.key_configured, 0);
        db.retain_connector_health(&["fred".to_string()]).unwrap();
        let kept = db.list_connector_health().unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].site_id, "fred");
    }

    #[test]
    fn rich_pick_round_trip_status_and_score() {
        let db = Db::open_in_memory().unwrap();
        let pick = RichRecommendedPick {
            id: "pick-20261127-005930".into(),
            pick_date: "2026-11-27".into(),
            ticker: "005930".into(),
            company_name: "삼성전자".into(),
            verdict: "BUY".into(),
            rank: 1,
            evidence_cells: "C03-01,C09-09".into(),
            reference_price_low: Some(70_000.0),
            reference_price_high: Some(75_000.0),
            score_history_json: "[]".into(),
            catalyst_summary_ko: "FOMC 비둘기파 + 목표가 상향".into(),
            take_profit_guide: Some(82_000.0),
            stop_loss_guide: Some(68_000.0),
            confidence: Some(0.82),
            dart_fresh: 1,
            gate_ok: 1,
            mine_cells_clear: 1,
            status: "PROPOSED".into(),
            forward_score: None,
            scored_at: None,
            scored_result: None,
        };
        db.upsert_rich_recommended_pick(&pick).unwrap();
        let got = db.list_rich_picks_for_date("2026-11-27").unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], pick);
        // Not on another date, and not yet "scored".
        assert!(db
            .list_rich_picks_for_date("2026-11-28")
            .unwrap()
            .is_empty());
        assert!(db.list_scored_picks().unwrap().is_empty());
        // Status/score update flows into the scored list.
        db.update_pick_status_and_score(
            &pick.id,
            "SCORED",
            Some(0.87),
            Some("2026-11-27T09:30:00Z"),
            Some(r#"{"forward":0.87}"#),
        )
        .unwrap();
        let scored = db.list_scored_picks().unwrap();
        assert_eq!(scored.len(), 1);
        assert_eq!(scored[0].status, "SCORED");
        assert_eq!(scored[0].forward_score, Some(0.87));
        assert_eq!(
            scored[0].scored_result.as_deref(),
            Some(r#"{"forward":0.87}"#)
        );
        // The legacy plain pick API still reads the same row.
        let legacy = db.recommended_picks_for_date("2026-11-27").unwrap();
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].ticker, "005930");
    }

    #[test]
    fn recent_raw_items_newest_first_with_limit() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_raw_item(&sample_item(1)).unwrap();
        db.upsert_raw_item(&sample_item(2)).unwrap();
        db.upsert_raw_item(&sample_item(3)).unwrap();
        let recent = db.list_recent_raw_items(2).unwrap();
        assert_eq!(recent.len(), 2);
        // All sample items share one published_at, so stable order suffices.
        assert!(recent
            .iter()
            .all(|i| i.published_at == "2026-11-27T09:00:00Z"));
        assert_eq!(db.list_recent_raw_items(10).unwrap().len(), 3);
    }

    fn sample_signal(hash: &str, cells: &[&str], score: i64, grade: &str) -> RawItemSignalRow {
        RawItemSignalRow {
            item_hash: hash.to_string(),
            site_id: "dart".into(),
            category: "C03".into(),
            route_tier: "T0_OFFICIAL_REST".into(),
            title: format!("시그널 {hash}"),
            url: format!("https://dart.fss.or.kr/{hash}"),
            published_at: "2026-11-28T01:00:00Z".into(),
            cell_ids_json: serde_json::to_string(cells).unwrap(),
            ticker_hints_json: r#"["005930"]"#.into(),
            polarity: -0.4,
            trust_weight: 0.95,
            quality_score: score,
            quality_grade: grade.into(),
            cluster_u: 2,
            ingested_at: "2026-11-28T01:05:00Z".into(),
        }
    }

    #[test]
    fn raw_item_signal_upsert_and_count() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.count_raw_item_signals().unwrap(), 0);
        let row = sample_signal("hash-a", &["C03-02", "C09-08"], 88, "A");
        db.upsert_raw_item_signal(&row).unwrap();
        // Idempotent re-upsert overwrites in place.
        let mut updated = row.clone();
        updated.quality_score = 91;
        updated.quality_grade = "A".into();
        db.upsert_raw_item_signal(&updated).unwrap();
        assert_eq!(db.count_raw_item_signals().unwrap(), 1);
        let evidence = db.list_recent_evidence_for_cell("C03-02", 10).unwrap();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].quality_score, 91);
        assert_eq!(evidence[0].item_hash, "hash-a");
        assert_eq!(evidence[0].cell_ids_json, r#"["C03-02","C09-08"]"#);
    }

    #[test]
    fn raw_item_signal_cell_matching_is_exact_token() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-1", &["C03-02"], 80, "A"))
            .unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-2", &["C03-20"], 70, "B"))
            .unwrap();
        // C03-02 must not match C03-20 and vice versa.
        let c0302 = db
            .list_recent_evidence_for_cell("C03-02", 10)
            .unwrap()
            .iter()
            .map(|r| r.item_hash.clone())
            .collect::<Vec<_>>();
        assert_eq!(c0302, vec!["hash-1"]);
        let c0320 = db
            .list_recent_evidence_for_cell("C03-20", 10)
            .unwrap()
            .iter()
            .map(|r| r.item_hash.clone())
            .collect::<Vec<_>>();
        assert_eq!(c0320, vec!["hash-2"]);
        // Unknown cell matches nothing.
        assert!(db
            .list_recent_evidence_for_cell("C07-07", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn raw_item_signal_orders_by_score_then_time() {
        let db = Db::open_in_memory().unwrap();
        let mut low = sample_signal("hash-low", &["C03-02"], 40, "C");
        low.ingested_at = "2026-11-28T02:00:00Z".into();
        let mut high = sample_signal("hash-high", &["C03-02"], 90, "A");
        high.ingested_at = "2026-11-28T01:00:00Z".into();
        let mut mid = sample_signal("hash-mid", &["C03-02"], 60, "B");
        mid.ingested_at = "2026-11-28T03:00:00Z".into();
        db.upsert_raw_item_signal(&low).unwrap();
        db.upsert_raw_item_signal(&high).unwrap();
        db.upsert_raw_item_signal(&mid).unwrap();
        let rows = db.list_recent_evidence_for_cell("C03-02", 2).unwrap();
        let hashes: Vec<&str> = rows.iter().map(|r| r.item_hash.as_str()).collect();
        assert_eq!(hashes, vec!["hash-high", "hash-mid"]);
        // Limit is respected.
        assert_eq!(
            db.list_recent_evidence_for_cell("C03-02", 1).unwrap().len(),
            1
        );
    }

    #[test]
    fn raw_item_signal_multi_cell_query() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-1", &["C03-02"], 80, "A"))
            .unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-2", &["C09-08", "C01-03"], 75, "A"))
            .unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-3", &["C10-06"], 50, "B"))
            .unwrap();
        let rows = db
            .list_recent_evidence_for_cells(&["C03-02", "C01-03"], 10)
            .unwrap();
        let hashes: Vec<&str> = rows.iter().map(|r| r.item_hash.as_str()).collect();
        assert_eq!(hashes.len(), 2);
        assert!(hashes.contains(&"hash-1"));
        assert!(hashes.contains(&"hash-2"));
        // Empty cell list returns nothing without touching the DB.
        assert!(db
            .list_recent_evidence_for_cells(&[], 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn raw_item_quality_breakdown_buckets() {
        let db = Db::open_in_memory().unwrap();
        // Empty table: zeroed, no NaN.
        assert_eq!(db.raw_item_quality_breakdown().unwrap(), (0, 0, 0, 0.0));
        db.upsert_raw_item_signal(&sample_signal("hash-1", &["C03-02"], 90, "A"))
            .unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-2", &["C03-02"], 70, "B"))
            .unwrap();
        db.upsert_raw_item_signal(&sample_signal("hash-3", &["C03-02"], 30, "C"))
            .unwrap();
        let (total, a, b, avg) = db.raw_item_quality_breakdown().unwrap();
        assert_eq!(total, 3);
        assert_eq!(a, 1);
        assert_eq!(b, 1);
        assert!((avg - (90.0 + 70.0 + 30.0) / 3.0).abs() < 1e-9);
    }

    fn sample_snapshot(bucket: &str, regime: &str, lit: i64) -> HourlySituationSnapshotRow {
        HourlySituationSnapshotRow {
            id: 0,
            checked_at: format!("{bucket}:00:00Z"),
            kst_hour_bucket: bucket.to_string(),
            regime: regime.to_string(),
            prev_regime: None,
            lit_cells_count: lit,
            avg_quality_score: 72.5,
            newly_lit_json: r#"["C03-02"]"#.into(),
            cooled_json: r#"["C01-01"]"#.into(),
            flipped_json: r#"[{"cell_id":"C09-08","from":-0.5,"to":0.6}]"#.into(),
            summary_ko: "C03 지뢰 셀 점등, 평가 점수 양호".into(),
            evidence_digest_json: r#"[{"hash":"hash-1","score":88}]"#.into(),
            snapshot_json: r#"{"cells":100}"#.into(),
        }
    }

    #[test]
    fn hourly_snapshot_insert_list_latest() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.latest_hourly_snapshot().unwrap().is_none());
        assert!(db.list_hourly_snapshots(10).unwrap().is_empty());
        let id1 = db
            .insert_hourly_snapshot(&sample_snapshot("2026-11-28T09", "NEUTRAL", 3))
            .unwrap();
        assert_eq!(id1, 1);
        let id2 = db
            .insert_hourly_snapshot(&sample_snapshot("2026-11-28T10", "RISK_OFF", 7))
            .unwrap();
        assert_eq!(id2, 2);
        // AUTOINCREMENT ids are independent of insertion order of reads.
        let latest = db.latest_hourly_snapshot().unwrap().unwrap();
        assert_eq!(latest.id, 2);
        assert_eq!(latest.regime, "RISK_OFF");
        assert_eq!(latest.lit_cells_count, 7);
        assert_eq!(latest.kst_hour_bucket, "2026-11-28T10");
        // Newest first listing with limit.
        let listed = db.list_hourly_snapshots(1).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, 2);
        let listed = db.list_hourly_snapshots(10).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, 2);
        assert_eq!(listed[1].id, 1);
    }

    #[test]
    fn hourly_snapshot_round_trips_all_fields() {
        let db = Db::open_in_memory().unwrap();
        let row = sample_snapshot("2026-11-28T09", "RISK_ON", 12);
        db.insert_hourly_snapshot(&row).unwrap();
        let got = db.latest_hourly_snapshot().unwrap().unwrap();
        assert_eq!(got.checked_at, "2026-11-28T09:00:00Z");
        assert_eq!(got.regime, "RISK_ON");
        assert_eq!(got.prev_regime, None);
        assert_eq!(got.avg_quality_score, 72.5);
        assert_eq!(got.newly_lit_json, r#"["C03-02"]"#);
        assert_eq!(got.cooled_json, r#"["C01-01"]"#);
        assert_eq!(
            got.flipped_json,
            r#"[{"cell_id":"C09-08","from":-0.5,"to":0.6}]"#
        );
        assert_eq!(got.summary_ko, "C03 지뢰 셀 점등, 평가 점수 양호");
        assert_eq!(
            got.evidence_digest_json,
            r#"[{"hash":"hash-1","score":88}]"#
        );
        assert_eq!(got.snapshot_json, r#"{"cells":100}"#);
        // prev_regime Some() round trip.
        let mut with_prev = sample_snapshot("2026-11-28T10", "RISK_OFF", 15);
        with_prev.prev_regime = Some("RISK_ON".to_string());
        db.insert_hourly_snapshot(&with_prev).unwrap();
        let got = db.latest_hourly_snapshot().unwrap().unwrap();
        assert_eq!(got.prev_regime.as_deref(), Some("RISK_ON"));
    }

    #[test]
    fn schema_creates_both_wave4_tables_idempotently() {
        let db = Db::open_in_memory().unwrap();
        let tables = db.table_names().unwrap();
        assert!(
            tables.iter().any(|t| t == "raw_item_signals"),
            "missing raw_item_signals"
        );
        assert!(
            tables.iter().any(|t| t == "hourly_situation_snapshots"),
            "missing hourly_situation_snapshots"
        );
        // Re-opening the same file must not fail on the new DDL.
        let dir = std::env::temp_dir().join(format!("cockpit_w4_{}", std::process::id()));
        let path = dir.join("w4.db");
        {
            let _db = Db::open(&path).unwrap();
        }
        let db2 = Db::open(&path).unwrap();
        assert_eq!(db2.count_raw_item_signals().unwrap(), 0);
        assert!(db2.latest_hourly_snapshot().unwrap().is_none());
        drop(db2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn focus_fields_and_stale_picks() {
        let db = Db::open_in_memory().unwrap();
        let now = "2026-11-28T00:00:00Z";
        let samsung = db
            .upsert_watchlist_holding(
                "005930",
                "삼성전자",
                "HOLDING",
                Some(10),
                Some(70_000.0),
                &[],
                None,
                now,
            )
            .unwrap();
        db.upsert_watchlist_holding(
            "000660",
            "SK하이닉스",
            "HOLDING",
            Some(3),
            Some(180_000.0),
            &[],
            None,
            now,
        )
        .unwrap();
        assert_eq!(db.set_focus_holding_exclusive(Some("005930")).unwrap(), 1);
        let focus = |ticker: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT is_focus FROM user_watchlist_holdings WHERE ticker = ?1",
                    params![ticker],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(focus("005930"), 1);
        assert_eq!(focus("000660"), 0);
        assert_eq!(db.set_focus_holding_exclusive(Some("000660")).unwrap(), 1);
        assert_eq!(focus("005930"), 0);
        assert_eq!(focus("000660"), 1);
        assert_eq!(db.set_focus_holding_exclusive(None).unwrap(), 0);
        assert_eq!(focus("000660"), 0);

        assert!(db
            .update_watchlist_holding_fields(samsung.id, Some(12), None, Some("메모"))
            .unwrap());
        let row = db
            .list_active_watchlist()
            .unwrap()
            .into_iter()
            .find(|holding| holding.id == samsung.id)
            .unwrap();
        assert_eq!(row.quantity, Some(12));
        assert_eq!(row.avg_price, Some(70_000.0));
        assert_eq!(row.notes.as_deref(), Some("메모"));
        assert!(!db
            .update_watchlist_holding_fields(9_999, Some(1), None, None)
            .unwrap());

        let pick = |ticker: &str| RecommendedPick {
            id: format!("pick-{ticker}"),
            pick_date: "2026-11-28".into(),
            ticker: ticker.into(),
            company_name: "테스트".into(),
            verdict: "WATCH".into(),
            rank: if ticker == "005930" { 1 } else { 2 },
            evidence_cells: "C03-01".into(),
            reference_price_low: None,
            reference_price_high: None,
            score_history_json: "[]".into(),
        };
        db.upsert_recommended_pick(&pick("005930")).unwrap();
        db.upsert_recommended_pick(&pick("000660")).unwrap();
        let deleted = db
            .delete_stale_picks_for_date("2026-11-28", &["005930".to_string()])
            .unwrap();
        assert_eq!(deleted, 1);
        let left = db.recommended_picks_for_date("2026-11-28").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].ticker, "005930");
    }
}
