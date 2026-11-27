//! SQLite persistence: single-writer WAL database with the 6 cockpit tables.
//!
//! Per design doc §5.2/§5.6 the Rust core is the **only** writer. The
//! connection is opened with `journal_mode=WAL` and `busy_timeout=5000` so a
//! reader (e.g. the Tauri UI) never blocks the writer, and external actors
//! (OpenBot) drop atomic JSON files instead of touching SQLite.
//!
//! Tables: `raw_items`, `cell_state`, `openbot_briefings`, `jev_decisions`,
//! `recommended_picks`, `cell_pins`.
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
                created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );
            CREATE INDEX IF NOT EXISTS idx_recommended_picks_date ON recommended_picks(pick_date);

            CREATE TABLE IF NOT EXISTS cell_pins (
                cell_id      TEXT PRIMARY KEY,
                weight       REAL NOT NULL DEFAULT 1.0,
                updated_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
            );
            "#,
        )?;
        // Seed all 100 cells so the UI can read a full grid from day one.
        let mut stmt = self
            .conn
            .prepare("INSERT OR IGNORE INTO cell_state (cell_id) VALUES (?1)")?;
        for row in 1..=10u8 {
            for col in 1..=10u8 {
                let cell_id = format!("C{row:02}-{col:02}");
                stmt.execute(params![cell_id])?;
            }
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
}
