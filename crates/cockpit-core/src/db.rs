//! SQLite persistence: single-writer WAL database with the 6 cockpit tables.
//!
//! Per design doc §5.2/§5.6 the Rust core is the **only** writer. The
//! connection is opened with `journal_mode=WAL` and `busy_timeout=5000` so a
//! reader (e.g. the Tauri UI) never blocks the writer, and external actors
//! (OpenBot) drop atomic JSON files instead of touching SQLite.
//!
//! Tables: `raw_items`, `cell_state`, `openbot_briefings`, `jev_decisions`,
//! `shadow_orders`, `cell_pins`.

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
    /// Jev decisions (BUY/SELL/HOLD/NEUTRAL/ROTATE/RISK_OFF).
    JevDecisions,
    /// Shadow (paper) orders, Phase 1.
    ShadowOrders,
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
            Table::ShadowOrders => "shadow_orders",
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

/// A shadow (paper) order to insert into `shadow_orders`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowOrder {
    /// Client-supplied idempotency key.
    pub id: String,
    /// Ticker code (e.g. `005930`).
    pub ticker: String,
    /// `buy` or `sell`.
    pub side: String,
    /// Limit price.
    pub limit_price: f64,
    /// Order quantity.
    pub quantity: i64,
    /// Optional OCO take-profit price.
    pub oco_price: Option<f64>,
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

            CREATE TABLE IF NOT EXISTS shadow_orders (
                id           TEXT PRIMARY KEY,
                created_at   TEXT NOT NULL,
                ticker       TEXT NOT NULL,
                side         TEXT NOT NULL,
                limit_price  REAL NOT NULL,
                quantity     INTEGER NOT NULL,
                oco_price    REAL,
                status       TEXT NOT NULL DEFAULT 'pending'
            );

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

    /// Inserts a shadow order; returns the rowid.
    pub fn insert_shadow_order(
        &self,
        order: &ShadowOrder,
        now: DateTime<Utc>,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO shadow_orders (id, created_at, ticker, side, limit_price, quantity, oco_price, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending')",
            params![
                order.id,
                now.to_rfc3339(),
                order.ticker,
                order.side,
                order.limit_price,
                order.quantity,
                order.oco_price
            ],
        )?;
        Ok(())
    }

    /// Updates a shadow order status.
    pub fn update_shadow_order_status(&self, id: &str, status: &str) -> Result<bool, DbError> {
        let n = self.conn.execute(
            "UPDATE shadow_orders SET status = ?2 WHERE id = ?1",
            params![id, status],
        )?;
        Ok(n > 0)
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
            Table::ShadowOrders,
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
    fn shadow_order_insert_and_status_update() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc::now();
        let order = ShadowOrder {
            id: "so-1".into(),
            ticker: "005930".into(),
            side: "buy".into(),
            limit_price: 75_000.0,
            quantity: 10,
            oco_price: Some(80_000.0),
        };
        db.insert_shadow_order(&order, now).unwrap();
        assert!(db.update_shadow_order_status("so-1", "filled").unwrap());
        assert!(!db.update_shadow_order_status("so-x", "filled").unwrap());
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
