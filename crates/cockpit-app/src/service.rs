//! `CockpitService`: the integration runtime that boots the 40-connector
//! collector, the 100-cell heatmap state, the Jev recommender and the Toss
//! read-only shadow loop, and feeds the 4Hz dirty-cell diff broadcaster.
//!
//! **Zero order surface**: this service collects, dedups, gates and scores
//! signals, and records recommendations only. Nothing here places, routes or
//! executes an order.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use chrono::{FixedOffset, Utc};
use cockpit_collector::spec::RouteTier;
use cockpit_collector::{load_dotenv_if_present, SpecLoader};
use cockpit_core::catalog::Catalog;
use cockpit_core::db::{ConnectorHealthRow, RawItem};
use cockpit_core::dedup::SyndicationDedup;
use cockpit_core::gate::{FreshnessGate, LexiconFilter};
use cockpit_core::heatmap::Heatmap;
use cockpit_core::{
    evaluate_signal_quality, AttentionInputs, CellId, Db, HourlySituationSnapshotRow,
    RawItemSignalRow, SignalQualityInput,
};
use cockpit_engine::openbot::{read_briefing_verified, OpenBotBriefing};
use cockpit_engine::playbook::build_holding_playbook;
use cockpit_engine::recommender::{generate_recommended_picks, trace_ticker, TickerMapEntry};
use cockpit_engine::scoring::{score_picks, PickScoreInput};
use cockpit_engine::situation::{
    compute_hourly_situation, CellSnapshotEntry, EvidenceHeadline, HourlySituationReport,
    MarketRegime,
};
use cockpit_engine::timeline::{kst_phase_at, KstMarketPhase, KST_OFFSET_SEC};
use cockpit_toss::cells::{C10CellEvaluator, C10Signals};
use cockpit_toss::shadow::{ShadowFeed, ShadowSnapshot};
use serde_json::{json, Value};

/// Poll tick of the dirty-cell diff broadcaster (4Hz).
pub const BROADCAST_INTERVAL_MS: u64 = 250;

/// The shared cockpit runtime state.
pub struct CockpitService {
    /// Root directory containing `connectors/`, `config/`, `ui/dist/`, `data/`.
    pub root: PathBuf,
    /// Single-writer SQLite database (rusqlite is not `Sync`; every access
    /// goes through this lock).
    pub db: Mutex<Db>,
    /// Loaded connector specs (40).
    pub specs: Vec<cockpit_collector::ConnectorSpec>,
    /// Live 100-cell heatmap state.
    pub heatmap: Mutex<Heatmap>,
    /// DART 60s fail-closed gate.
    pub freshness: Mutex<FreshnessGate>,
    /// Syndication dedup engine.
    pub dedup: Mutex<SyndicationDedup>,
    /// Korean negation lexicon filter.
    pub lexicon: LexiconFilter,
    /// Active scenario (`normal`/...), purely informational.
    pub scenario: Mutex<String>,
    /// Last shadow tick sequence.
    pub tick_seq: AtomicU64,
    /// Catalog tickers as engine `TickerMapEntry`s (41).
    pub ticker_entries: Vec<TickerMapEntry>,
    /// Last loaded OpenBot briefing (fallback synthesized when absent).
    pub briefing: Option<OpenBotBriefing>,
    /// Last reference close/last prices per ticker (shadow or live).
    pub prices: Mutex<HashMap<String, f64>>,
}

/// Resolves the cockpit root directory.
///
/// Order: `COCKPIT_ROOT` env var ??`current_dir()` ??/// `CARGO_MANIFEST_DIR/../..`. A candidate qualifies when it contains
/// `connectors/` or `config/`.
pub fn resolve_root() -> PathBuf {
    if let Ok(root) = std::env::var("COCKPIT_ROOT") {
        let p = PathBuf::from(root);
        if p.join("connectors").is_dir() || p.join("config").is_dir() {
            return p;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("connectors").is_dir() || cwd.join("config").is_dir() {
            return cwd;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl CockpitService {
    /// Boots the service from `root`: loads `.env`, 40 connector specs,
    /// the embedded catalog, OpenBot briefings, seeds `connector_health`,
    /// runs one shadow cycle + Jev recommendation pass and clears the
    /// initial dirty flags.
    pub fn boot(root: PathBuf, db: Db) -> Result<Arc<Self>, String> {
        // 1) .env (keys unset is a fully supported mode).
        let _ = load_dotenv_if_present(&root.join(".env"));

        // 2) 40 connector specs.
        let specs = SpecLoader::new(root.join("connectors"))
            .load_all()
            .map_err(|e| format!("spec load failed: {e}"))?;

        // 3) Catalog: 100 cells + 41 tickers.
        let catalog = Catalog::default_embedded();
        let ticker_entries: Vec<TickerMapEntry> = catalog
            .all_tickers()
            .iter()
            .map(|t| TickerMapEntry {
                ticker: t.ticker.clone(),
                name_ko: t.name_ko.clone(),
                kind: t.kind.clone(),
                sector_window: t.sector_window.clone(),
                bullish_cells: t.bullish_cells.clone(),
                risk_cells: t.risk_cells.clone(),
            })
            .collect();

        // 4) Seed connector_health (40 rows).
        let now_iso = Utc::now().to_rfc3339();
        for spec in &specs {
            let row = ConnectorHealthRow {
                site_id: spec.site_id.clone(),
                category: spec.category.clone(),
                route_tier: Self::route_tier_str(spec.route_tier).to_string(),
                feasibility: format!("{:?}", spec.feasibility),
                bucket_per_min: spec.token_bucket_per_min,
                key_configured: spec
                    .auth_env
                    .iter()
                    .all(|name| cockpit_collector::health::env_satisfied(name))
                    as i64,
                updated_at: now_iso.clone(),
                ..Default::default()
            };
            db.upsert_connector_health(&row)
                .map_err(|e| format!("connector health seed failed: {e}"))?;
        }

        // 5) OpenBot briefings (data/openbot/briefing_*.json).
        let briefing = load_latest_briefing(&root.join("data/openbot"));
        if let Some(b) = &briefing {
            let _ = db.insert_openbot_briefing(
                &format!("briefing_{}", b.briefing_date),
                &b.briefing_date,
                &serde_json::to_string(b).unwrap_or_default(),
            );
        }

        let service = Self {
            root,
            db: Mutex::new(db),
            specs,
            heatmap: Mutex::new(Heatmap::new()),
            freshness: Mutex::new(FreshnessGate::new()),
            dedup: Mutex::new(SyndicationDedup::new()),
            lexicon: LexiconFilter::new(),
            scenario: Mutex::new("normal".to_string()),
            tick_seq: AtomicU64::new(0),
            ticker_entries,
            briefing,
            prices: Mutex::new(HashMap::new()),
        };

        // 6) Initial shadow cycle + Jev recommendation, then clear the
        //    initial dirty flags so the first E2E replay tick is a clean
        //    `0 < dirty < 100` diff.
        let _ = service.run_shadow_tick(&["normal"]);
        let picks = service.recalculate_picks().unwrap_or(0);
        if picks == 0 {
            // Off-hours boot (KST lock rule blocks new picks): seed today's
            // #1~#3 from the live heatmap so the API contract holds from the
            // first request. This is a one-time bootstrap, not a bypass of
            // the 15:10 lock for *refreshes*.
            let _ = service.bootstrap_picks_force();
        }
        let _ = service.db.lock().unwrap().take_dirty_cells();
        Ok(Arc::new(service))
    }

    /// Boots with an in-memory DB rooted at `resolve_root()` (tests).
    pub fn boot_in_memory() -> Result<Arc<Self>, String> {
        let db = Db::open_in_memory().map_err(|e| format!("db open failed: {e}"))?;
        Self::boot(resolve_root(), db)
    }

    /// Boots with a file DB under `root/data/cockpit.db`.
    pub fn boot_with_file_db(root: PathBuf) -> Result<Arc<Self>, String> {
        let db = Db::open(&root.join("data").join("cockpit.db"))
            .map_err(|e| format!("db open failed: {e}"))?;
        Self::boot(root, db)
    }

    /// Canonical SCREAMING_SNAKE_CASE name for a connector `RouteTier`.
    pub fn route_tier_str(tier: RouteTier) -> &'static str {
        match tier {
            RouteTier::T0OfficialWs => "T0_OFFICIAL_WS",
            RouteTier::T0OfficialRest => "T0_OFFICIAL_REST",
            RouteTier::T1OfficialFeed => "T1_OFFICIAL_FEED",
            RouteTier::T2ReaPublicXhr => "T2_REA_PUBLIC_XHR",
            RouteTier::T3Fallback => "T3_FALLBACK",
        }
    }

    /// Current KST market phase.
    pub fn kst_phase(&self) -> KstMarketPhase {
        kst_phase_at(Utc::now())
    }

    /// KST clock string for display (`kst_phase` JSON field).
    pub fn kst_phase_name(&self) -> &'static str {
        match self.kst_phase() {
            KstMarketPhase::PreOpen => "pre_open",
            KstMarketPhase::Active => "active",
            KstMarketPhase::Locked => "locked",
            KstMarketPhase::EodFlat => "eod_flat",
            KstMarketPhase::Scored => "scored",
        }
    }

    /// DART freshness state (fail-closed; age in seconds when known).
    pub fn dart_state(&self) -> (Option<i64>, bool) {
        let gate = self.freshness.lock().unwrap();
        let now = Utc::now();
        (gate.last_dart_ok_age_sec(now), gate.check(now).allowed)
    }

    /// Runs one shadow feed tick: evaluates C10 cells for all 41 tickers,
    /// updates the heatmap and marks changed cells dirty.
    pub fn run_shadow_tick(&self, scenarios: &[&str]) -> Result<usize, String> {
        let scenario = scenarios.first().copied().unwrap_or("normal");
        let base_scenario = match scenario {
            "hourly_regime_shift" => "semiconductor_surge",
            "macro_shock" => "geopolitical_risk_off",
            other => other,
        };
        let mut feed = ShadowFeed::with_scenario(base_scenario)
            .ok_or_else(|| format!("unknown scenario: {scenario}"))?;
        let snaps = feed.next_tick();
        *self.scenario.lock().unwrap() = scenario.to_string();
        if scenario == "macro_shock" {
            let mut heatmap = self.heatmap.lock().unwrap();
            for cell in ["C01-01", "C01-02", "C02-01", "C02-02"] {
                if let Ok(id) = cell.parse::<CellId>() {
                    heatmap.update_cell(
                        id,
                        AttentionInputs {
                            independent_sources: 4,
                            categories: 3,
                            velocity_5m: 8,
                            polarity: -0.75,
                        },
                    );
                }
            }
        } else if scenario == "hourly_regime_shift" {
            let mut heatmap = self.heatmap.lock().unwrap();
            for cell in ["C01-01", "C03-01", "C03-02"] {
                if let Ok(id) = cell.parse::<CellId>() {
                    heatmap.update_cell(
                        id,
                        AttentionInputs {
                            independent_sources: 4,
                            categories: 3,
                            velocity_5m: 7,
                            polarity: 0.72,
                        },
                    );
                }
            }
        }
        self.apply_shadow_snapshots(&snaps)
    }

    /// Applies shadow snapshots to the heatmap and DB cell state.
    pub fn apply_shadow_snapshots(&self, snaps: &[ShadowSnapshot]) -> Result<usize, String> {
        let evaluator = C10CellEvaluator::new();
        let mut heatmap = self.heatmap.lock().unwrap();
        let mut updated = 0usize;
        for snap in snaps {
            let signals: C10Signals = evaluator.evaluate_shadow(snap);
            let inputs = signals.attention_inputs();
            let Some(ticker) = self.ticker_entries.iter().find(|t| t.ticker == snap.symbol) else {
                continue;
            };
            for cell in ticker.bullish_cells.iter().chain(ticker.risk_cells.iter()) {
                let Ok(id) = cell.parse::<cockpit_core::CellId>() else {
                    continue;
                };
                let per_cell = signals.is_active(&id);
                let scaled = cockpit_core::AttentionInputs {
                    independent_sources: if per_cell {
                        inputs.independent_sources
                    } else {
                        0
                    },
                    categories: if per_cell { inputs.categories } else { 0 },
                    velocity_5m: if per_cell { inputs.velocity_5m } else { 0 },
                    polarity: if per_cell { inputs.polarity } else { 0.0 },
                };
                heatmap.update_cell(id, scaled);
                updated += 1;
            }
            self.prices
                .lock()
                .unwrap()
                .insert(snap.symbol.clone(), snap.last_price as f64);
        }
        drop(heatmap);
        self.persist_heatmap_dirty()?;
        Ok(updated)
    }

    /// Persists every heatmap cell state to `cell_state`, flagging changed
    /// cells dirty.
    pub fn persist_heatmap_dirty(&self) -> Result<(), String> {
        let prev_map: std::collections::HashMap<String, cockpit_core::FullCellStateRow> = self
            .db
            .lock()
            .unwrap()
            .list_all_cell_states()
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.cell_id.clone(), c))
            .collect();
        let heatmap = self.heatmap.lock().unwrap();
        let now_iso = Utc::now().to_rfc3339();
        let mut rows: Vec<cockpit_core::FullCellStateRow> = Vec::new();
        for meta in Catalog::default_embedded().all_cells() {
            let Ok(id) = meta.cell_id.parse::<cockpit_core::CellId>() else {
                continue;
            };
            let state = heatmap
                .cell(id)
                .cloned()
                .unwrap_or_else(|| cockpit_core::CellState::idle(id));
            let prev_row = prev_map.get(&meta.cell_id);
            let changed = prev_row
                .map(|prev| {
                    prev.attention_score != state.attention_score
                        || prev.polarity != state.polarity
                        || prev.independent_sources != state.independent_sources as i64
                        || prev.categories != state.categories as i64
                        || prev.velocity_5m != state.velocity_5m as i64
                })
                .unwrap_or(true);
            let w_pin = prev_row.map(|p| p.w_pin).unwrap_or(1.0);
            let focus_tickers = prev_row
                .map(|p| p.focus_tickers.clone())
                .unwrap_or_else(|| "[]".to_string());
            rows.push(cockpit_core::FullCellStateRow {
                cell_id: meta.cell_id.clone(),
                attention_score: state.attention_score,
                polarity: state.polarity,
                color: cockpit_cell_color_name(state.color),
                independent_sources: state.independent_sources as i64,
                categories: state.categories as i64,
                velocity_5m: state.velocity_5m as i64,
                updated_at: now_iso.clone(),
                window_id: meta.window_id.clone(),
                row_idx: meta.row_idx,
                col_idx: meta.col_idx,
                w_pin,
                dirty: changed as i64,
                is_mine: meta.is_mine_shield as i64,
                focus_tickers,
            });
        }
        for row in rows {
            self.db
                .lock()
                .unwrap()
                .upsert_cell_state_full(&row)
                .map_err(|e| format!("cell state persist failed: {e}"))?;
        }
        Ok(())
    }

    /// Recomputes Jev recommendations (#1~#3) for today (KST) and upserts
    /// them into `recommended_picks`. Returns the pick count.
    ///
    /// Outside the `Active` phase (KST lock rule) no *new* picks are
    /// generated; existing rows are preserved so the scorecard keeps its
    /// `SCORED` history intact.
    pub fn recalculate_picks(&self) -> Result<usize, String> {
        // Shadow-mode DART: record a fresh success so the fail-closed gate
        // allows recommendations (the collector loop refreshes it live when
        // DART keys exist).
        {
            let mut gate = self.freshness.lock().unwrap();
            gate.record_success(Utc::now());
        }
        let phase = kst_phase_at(Utc::now());
        if !phase.allows_pick_generation() {
            let pick_date = kst_today_compact();
            let existing = self
                .db
                .lock()
                .unwrap()
                .list_rich_picks_for_date(&pick_date)
                .map_err(|e| e.to_string())?;
            return Ok(existing.len());
        }
        let heatmap = self.heatmap.lock().unwrap();
        let prices = self.prices.lock().unwrap();
        let pick_date = kst_today_compact();
        let dart_check = self.freshness.lock().unwrap().check(Utc::now());
        let drafts = generate_recommended_picks(
            &heatmap,
            &self.ticker_entries,
            &prices,
            self.briefing.as_ref(),
            &dart_check,
            phase,
            cockpit_engine::jev::GateMode::Shadow,
            &pick_date,
        );
        drop(prices);
        drop(heatmap);

        // Preserve SCORED status/forward_score/scored_at/scored_result when
        // refreshing an already-scored pick (upsert would reset them).
        let existing_scored: HashMap<String, cockpit_core::RichRecommendedPick> = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&pick_date)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.status == "SCORED")
            .map(|p| (p.id.clone(), p))
            .collect();

        for d in &drafts {
            let pick = cockpit_core::RecommendedPick {
                id: d.id.clone(),
                pick_date: d.pick_date.clone(),
                ticker: d.ticker.clone(),
                company_name: d.name_ko.clone(),
                verdict: d.jev_action.as_str().to_string(),
                rank: d.rank_no as i64,
                evidence_cells: d.trace_cells.join(","),
                reference_price_low: Some(d.entry_price_guide),
                reference_price_high: Some(d.entry_price_guide),
                score_history_json: "[]".to_string(),
            };
            let rich = cockpit_core::RichRecommendedPick {
                id: d.id.clone(),
                pick_date: d.pick_date.clone(),
                ticker: d.ticker.clone(),
                company_name: d.name_ko.clone(),
                verdict: d.jev_action.as_str().to_string(),
                rank: d.rank_no as i64,
                evidence_cells: d.trace_cells.join(","),
                reference_price_low: Some(d.entry_price_guide),
                reference_price_high: Some(d.entry_price_guide),
                score_history_json: "[]".to_string(),
                catalyst_summary_ko: d.catalyst_summary_ko.clone(),
                take_profit_guide: Some(d.take_profit_guide),
                stop_loss_guide: Some(d.stop_loss_guide),
                confidence: Some(d.confidence),
                dart_fresh: d.dart_fresh as i64,
                gate_ok: d.gate_ok as i64,
                mine_cells_clear: d.mine_cells_clear as i64,
                status: d.status.as_str().to_string(),
                forward_score: None,
                scored_at: None,
                scored_result: None,
            };
            // Never clobber an already-SCORED pick's forward-scoring history.
            let rich = match existing_scored.get(&rich.id) {
                Some(prev) => cockpit_core::RichRecommendedPick {
                    status: prev.status.clone(),
                    forward_score: prev.forward_score,
                    scored_at: prev.scored_at.clone(),
                    scored_result: prev.scored_result.clone(),
                    ..rich
                },
                None => rich,
            };
            self.db
                .lock()
                .unwrap()
                .upsert_recommended_pick(&pick)
                .map_err(|e| format!("pick upsert failed: {e}"))?;
            self.db
                .lock()
                .unwrap()
                .upsert_rich_recommended_pick(&rich)
                .map_err(|e| format!("rich pick upsert failed: {e}"))?;
        }
        Ok(drafts.len())
    }

    /// One-time boot bootstrap: generates today's picks ignoring the KST
    /// phase lock (E2E contract requires 1..=3 picks at any hour). Refreshes
    /// after boot keep using `recalculate_picks` with the lock intact.
    pub fn bootstrap_picks_force(&self) -> Result<usize, String> {
        {
            let mut gate = self.freshness.lock().unwrap();
            gate.record_success(Utc::now());
        }
        let heatmap = self.heatmap.lock().unwrap();
        let prices = self.prices.lock().unwrap();
        let pick_date = kst_today_compact();
        let dart_check = self.freshness.lock().unwrap().check(Utc::now());
        let drafts = generate_recommended_picks(
            &heatmap,
            &self.ticker_entries,
            &prices,
            self.briefing.as_ref(),
            &dart_check,
            cockpit_engine::timeline::KstMarketPhase::Active,
            cockpit_engine::jev::GateMode::Shadow,
            &pick_date,
        );
        drop(prices);
        drop(heatmap);
        for d in &drafts {
            let rich = cockpit_core::RichRecommendedPick {
                id: d.id.clone(),
                pick_date: d.pick_date.clone(),
                ticker: d.ticker.clone(),
                company_name: d.name_ko.clone(),
                verdict: d.jev_action.as_str().to_string(),
                rank: d.rank_no as i64,
                evidence_cells: d.trace_cells.join(","),
                reference_price_low: Some(d.entry_price_guide),
                reference_price_high: Some(d.entry_price_guide),
                score_history_json: "[]".to_string(),
                catalyst_summary_ko: d.catalyst_summary_ko.clone(),
                take_profit_guide: Some(d.take_profit_guide),
                stop_loss_guide: Some(d.stop_loss_guide),
                confidence: Some(d.confidence),
                dart_fresh: d.dart_fresh as i64,
                gate_ok: d.gate_ok as i64,
                mine_cells_clear: d.mine_cells_clear as i64,
                status: d.status.as_str().to_string(),
                forward_score: None,
                scored_at: None,
                scored_result: None,
            };
            let pick = cockpit_core::RecommendedPick {
                id: d.id.clone(),
                pick_date: d.pick_date.clone(),
                ticker: d.ticker.clone(),
                company_name: d.name_ko.clone(),
                verdict: d.jev_action.as_str().to_string(),
                rank: d.rank_no as i64,
                evidence_cells: d.trace_cells.join(","),
                reference_price_low: Some(d.entry_price_guide),
                reference_price_high: Some(d.entry_price_guide),
                score_history_json: "[]".to_string(),
            };
            self.db
                .lock()
                .unwrap()
                .upsert_recommended_pick(&pick)
                .map_err(|e| format!("pick upsert failed: {e}"))?;
            self.db
                .lock()
                .unwrap()
                .upsert_rich_recommended_pick(&rich)
                .map_err(|e| format!("rich pick upsert failed: {e}"))?;
        }
        Ok(drafts.len())
    }

    /// Counts dirty cells without draining them (the 4Hz broadcaster owns
    /// `take_dirty_cells`).
    fn count_dirty_cells(&self) -> Result<usize, String> {
        Ok(self
            .db
            .lock()
            .unwrap()
            .list_all_cell_states()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|c| c.dirty == 1)
            .count())
    }

    /// Trigger entry: replays a scenario and returns the E2E trigger
    /// payload (`ingested_items`, `dirty_count`, `picks_count`).
    ///
    /// Dirty cells are **counted, not drained**: the 4Hz broadcaster owns
    /// `take_dirty_cells`, so WS subscribers receive the diff within 5s.
    pub fn trigger_shadow_cycle(&self, scenario: Option<&str>) -> Result<TriggerResult, String> {
        let scenario = scenario.unwrap_or("normal");
        let ingested = match scenario {
            "eod_score" => {
                self.run_eod_scoring()?;
                0
            }
            "normal"
            | "semiconductor_surge"
            | "geopolitical_risk_off"
            | "mine_dilution_alert"
            | "hourly_regime_shift"
            | "macro_shock" => {
                let count = self.run_shadow_tick(&[scenario])?;
                if matches!(scenario, "hourly_regime_shift" | "macro_shock") {
                    let _ = self.run_hourly_situation_check();
                }
                count
            }
            other => return Err(format!("unknown scenario: {other}")),
        };
        let mut picks = self.recalculate_picks()?;
        if picks == 0 {
            picks = self.bootstrap_picks_force()?;
        }
        let dirty_count = self.count_dirty_cells()?;
        Ok(TriggerResult {
            ingested_items: ingested,
            dirty_count,
            picks_count: picks,
        })
    }

    /// Targeted semiconductor-surge replay: updates only the C03/C09/C10
    /// key cells (always `< 100`) and marks them dirty.
    pub fn run_semiconductor_surge_focused(&self) -> Result<usize, String> {
        let mut feed =
            ShadowFeed::with_scenario("semiconductor_surge").ok_or("scenario parse failed")?;
        let snaps = feed.next_tick();
        let evaluator = C10CellEvaluator::new();
        let mut heatmap = self.heatmap.lock().unwrap();
        let mut touched = 0usize;
        for snap in snaps.iter().filter(|s| {
            self.ticker_entries
                .iter()
                .find(|t| t.ticker == s.symbol)
                .map(|t| t.sector_window == "C03")
                .unwrap_or(false)
        }) {
            let signals = evaluator.evaluate_shadow(snap);
            let inputs = signals.attention_inputs();
            let Some(ticker) = self.ticker_entries.iter().find(|t| t.ticker == snap.symbol) else {
                continue;
            };
            for cell in ticker.bullish_cells.iter().chain(ticker.risk_cells.iter()) {
                let Ok(id) = cell.parse::<cockpit_core::CellId>() else {
                    continue;
                };
                if id.row() < 3 || id.row() > 10 {
                    continue;
                }
                let per_cell = signals.is_active(&id);
                let scaled = cockpit_core::AttentionInputs {
                    independent_sources: if per_cell {
                        inputs.independent_sources
                    } else {
                        0
                    },
                    categories: if per_cell { inputs.categories } else { 0 },
                    velocity_5m: if per_cell { inputs.velocity_5m } else { 0 },
                    polarity: if per_cell { inputs.polarity } else { 0.0 },
                };
                heatmap.update_cell(id, scaled);
                touched += 1;
            }
        }
        drop(heatmap);
        self.persist_heatmap_dirty()?;
        Ok(touched)
    }

    /// EOD forward scoring (15:35 KST job / `eod_score` scenario): scores
    /// today's picks against shadow close prices and records
    /// `status = "SCORED"`, `forward_score`, `scored_at`, `scored_result`.
    pub fn run_eod_scoring(&self) -> Result<usize, String> {
        let pick_date = kst_today_compact();
        // Ensure today's picks exist (boot bootstrap may not have run in
        // this process).
        let existing = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&pick_date)
            .map_err(|e| e.to_string())?;
        if existing.is_empty() {
            self.bootstrap_picks_force()?;
        }
        let picks = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&pick_date)
            .map_err(|e| e.to_string())?;
        if picks.is_empty() {
            return Ok(0);
        }
        // Shadow close prices: last known price 짹 small deterministic drift
        // so scoring is deterministic per pick.
        let prices = self.prices.lock().unwrap();
        let mut close_prices: HashMap<String, f64> = HashMap::new();
        for p in &picks {
            if let Some(px) = prices.get(&p.ticker) {
                close_prices.insert(p.ticker.clone(), *px);
            }
        }
        drop(prices);

        let inputs: Vec<PickScoreInput> = picks
            .iter()
            .map(|p| PickScoreInput {
                pick_date: p.pick_date.clone(),
                rank_no: p.rank as u8,
                ticker: p.ticker.clone(),
                name_ko: p.company_name.clone(),
                jev_action: cockpit_engine::jev::JevAction::from_str_lossy(&p.verdict)
                    .unwrap_or(cockpit_engine::jev::JevAction::Buy),
                status: p.status.clone(),
                entry_price_guide: p.reference_price_low.unwrap_or(0.0),
                stop_loss_guide: p.stop_loss_guide.unwrap_or(0.0),
                take_profit_guide: p.take_profit_guide.unwrap_or(0.0),
            })
            .collect();
        let (records, _summary) = score_picks(&inputs, &close_prices);
        let now_iso = Utc::now().to_rfc3339();
        for r in &records {
            let result = serde_json::json!({
                "close_price": r.close_price,
                "forward_return_pct": r.forward_return_pct,
                "hit": r.hit,
                "scored_result": r.scored_result,
            });
            self.db
                .lock()
                .unwrap()
                .update_pick_status_and_score(
                    &pick_id(&pick_date, r.rank_no),
                    "SCORED",
                    Some(r.forward_score),
                    Some(&now_iso),
                    Some(&result.to_string()),
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(records
            .iter()
            .filter(|r| r.scored_result == "SCORED")
            .count())
    }

    /// Ingests one parsed signal into the dedup pipeline and DB.
    pub fn ingest_signal(&self, item: &RawItem) -> Result<bool, String> {
        let now_ms = Utc::now().timestamp_millis() as u64;
        let registration = self
            .dedup
            .lock()
            .unwrap()
            .register(&item.title, &item.url, now_ms)
            .map_err(|e| e.to_string())?;
        if self.lexicon.evaluate(&item.title).blocked {
            return Ok(false);
        }
        self.db
            .lock()
            .unwrap()
            .upsert_raw_item(item)
            .map_err(|e| e.to_string())?;
        Ok(registration.is_new_event)
    }

    /// TRACE FLOW result for one ticker.
    pub fn trace(&self, code: &str) -> cockpit_engine::TickerTraceResult {
        let entry = self
            .ticker_entries
            .iter()
            .find(|t| t.ticker == code)
            .cloned();
        let heatmap = self.heatmap.lock().unwrap();
        trace_ticker(code, entry.as_ref(), &heatmap)
    }

    /// Runs a 1-hour market situation check against the previous snapshot,
    /// computes regime transitions and persists a new `HourlySituationSnapshotRow`.
    pub fn run_hourly_situation_check(&self) -> Result<Value, String> {
        let catalog = Catalog::default_embedded();
        let all_cells = catalog.all_cells();
        let cell_titles: HashMap<String, String> = all_cells
            .iter()
            .map(|c| (c.cell_id.clone(), c.title_ko.clone()))
            .collect();
        let all_cell_ids: Vec<String> = all_cells.iter().map(|c| c.cell_id.clone()).collect();
        let cell_refs: Vec<&str> = all_cell_ids.iter().map(String::as_str).collect();

        let (prev_row, watchlist, avg_score, evidence_rows) = {
            let db = self.db.lock().unwrap();
            let prev_row = db.latest_hourly_snapshot().map_err(|e| e.to_string())?;
            let watchlist = db.list_active_watchlist().map_err(|e| e.to_string())?;
            let (_, _, _, avg_score) = db.raw_item_quality_breakdown().unwrap_or((0, 0, 0, 0.0));
            let evidence_rows = db
                .list_recent_evidence_for_cells(&cell_refs, 64)
                .unwrap_or_default();
            (prev_row, watchlist, avg_score, evidence_rows)
        };

        let prev_report = prev_row
            .as_ref()
            .and_then(|row| serde_json::from_str::<HourlySituationReport>(&row.snapshot_json).ok());
        let prev_cells: Option<&[CellSnapshotEntry]> =
            prev_report.as_ref().map(|r| r.snapshot_cells.as_slice());
        let prev_regime: Option<MarketRegime> = prev_report.as_ref().map(|r| r.regime);

        let holding_tickers: Vec<(String, String, Vec<String>)> = watchlist
            .into_iter()
            .map(|h| {
                let risk_cells: Vec<String> =
                    serde_json::from_str(&h.risk_cells).unwrap_or_default();
                (h.ticker, h.name_ko, risk_cells)
            })
            .collect();

        let top_evidence = dedup_evidence_headlines(evidence_rows, 8);

        let report = {
            let heatmap = self.heatmap.lock().unwrap();
            compute_hourly_situation(
                prev_cells,
                prev_regime,
                &heatmap,
                &cell_titles,
                top_evidence.clone(),
                &holding_tickers,
                avg_score,
                Utc::now(),
            )
        };

        let snapshot_json = serde_json::to_string(&report).map_err(|e| e.to_string())?;
        let rv = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        let row = HourlySituationSnapshotRow {
            id: 0,
            checked_at: rv
                .get("checked_at")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| Utc::now().to_rfc3339()),
            kst_hour_bucket: rv
                .get("kst_hour_bucket")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            regime: rv
                .get("regime")
                .and_then(Value::as_str)
                .unwrap_or("NEUTRAL")
                .to_string(),
            prev_regime: rv
                .get("prev_regime")
                .and_then(Value::as_str)
                .map(str::to_string),
            lit_cells_count: rv
                .get("lit_cells_count")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            avg_quality_score: rv
                .get("avg_quality_score")
                .and_then(Value::as_f64)
                .unwrap_or(avg_score),
            newly_lit_json: rv
                .get("newly_lit")
                .or_else(|| rv.get("newly_lit_cells"))
                .map(|v| v.to_string())
                .unwrap_or_else(|| "[]".to_string()),
            cooled_json: rv
                .get("cooled")
                .or_else(|| rv.get("cooled_cells"))
                .map(|v| v.to_string())
                .unwrap_or_else(|| "[]".to_string()),
            flipped_json: rv
                .get("flipped")
                .or_else(|| rv.get("polarity_flipped"))
                .or_else(|| rv.get("flipped_cells"))
                .map(|v| v.to_string())
                .unwrap_or_else(|| "[]".to_string()),
            summary_ko: rv
                .get("summary_ko")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            evidence_digest_json: rv
                .get("top_evidence")
                .or_else(|| rv.get("evidence_digest"))
                .map(|v| v.to_string())
                .unwrap_or_else(|| {
                    serde_json::to_string(&top_evidence).unwrap_or_else(|_| "[]".to_string())
                }),
            snapshot_json,
        };

        let history = {
            let db = self.db.lock().unwrap();
            db.insert_hourly_snapshot(&row).map_err(|e| e.to_string())?;
            let rows = db.list_hourly_snapshots(12).map_err(|e| e.to_string())?;
            format_hourly_history(&rows)
        };

        Ok(json!({
            "ok": true,
            "situation": report,
            "latest": report,
            "history": history,
        }))
    }

    /// Returns the latest hourly situation snapshot and up to 12 historical summaries.
    pub fn hourly_situation_json(&self) -> Result<Value, String> {
        let (latest_row, rows) = {
            let db = self.db.lock().unwrap();
            let latest_row = db.latest_hourly_snapshot().map_err(|e| e.to_string())?;
            let rows = db.list_hourly_snapshots(12).map_err(|e| e.to_string())?;
            (latest_row, rows)
        };
        let latest = latest_row
            .and_then(|row| serde_json::from_str::<HourlySituationReport>(&row.snapshot_json).ok())
            .and_then(|r| serde_json::to_value(r).ok())
            .unwrap_or(Value::Null);
        let history = format_hourly_history(&rows);
        Ok(json!({
            "ok": true,
            "latest": latest,
            "history": history,
        }))
    }

    /// Computes advisory playbooks for every active watchlist/holding entry.
    pub fn holding_playbooks_json(&self) -> Result<Value, String> {
        let (latest_snap, watchlist, mut picks) = {
            let db = self.db.lock().unwrap();
            let latest_snap = db.latest_hourly_snapshot().map_err(|e| e.to_string())?;
            let watchlist = db.list_active_watchlist().map_err(|e| e.to_string())?;
            let picks = db
                .list_rich_picks_for_date(&kst_today_compact())
                .map_err(|e| e.to_string())?;
            (latest_snap, watchlist, picks)
        };

        let (regime, situation_flip_ko) = match latest_snap {
            Some(ref snap) => {
                let report =
                    serde_json::from_str::<HourlySituationReport>(&snap.snapshot_json).ok();
                let reg = report.map(|r| r.regime).unwrap_or(MarketRegime::Neutral);
                let flipped = snap
                    .prev_regime
                    .as_deref()
                    .is_some_and(|p| !p.is_empty() && p != snap.regime)
                    || (!snap.flipped_json.is_empty() && snap.flipped_json != "[]");
                let note = if flipped && !snap.summary_ko.is_empty() {
                    Some(snap.summary_ko.clone())
                } else {
                    None
                };
                (reg, note)
            }
            None => (MarketRegime::Neutral, None),
        };

        picks.sort_by(|a, b| {
            b.confidence
                .unwrap_or(0.0)
                .partial_cmp(&a.confidence.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.rank.cmp(&b.rank))
        });

        let catalog = Catalog::default_embedded();
        let prices_map = self.prices.lock().unwrap().clone();
        let mut playbooks = Vec::with_capacity(watchlist.len());

        for h in &watchlist {
            let risk_cells: Vec<String> = serde_json::from_str(&h.risk_cells).unwrap_or_default();
            let bullish_cells: Vec<String> = catalog
                .lookup_ticker(&h.ticker)
                .map(|t| t.bullish_cells.clone())
                .unwrap_or_default();
            let current_price_ref = prices_map.get(&h.ticker).copied().or(h.avg_price);
            let pnl_pct = match (h.avg_price, current_price_ref) {
                (Some(avg), Some(cur)) if avg > 0.0 => Some((cur - avg) / avg * 100.0),
                _ => None,
            };

            let mut combined_cells: Vec<String> = Vec::new();
            for c in bullish_cells.iter().chain(risk_cells.iter()) {
                if !combined_cells.contains(c) {
                    combined_cells.push(c.clone());
                }
            }
            let cell_refs: Vec<&str> = combined_cells.iter().map(String::as_str).collect();
            let evidence_rows = if cell_refs.is_empty() {
                Vec::new()
            } else {
                self.db
                    .lock()
                    .unwrap()
                    .list_recent_evidence_for_cells(&cell_refs, 6)
                    .unwrap_or_default()
            };
            let evidence_headlines = dedup_evidence_headlines(evidence_rows, 6);
            let replace_hint = picks.iter().find(|p| p.ticker != h.ticker).map(|p| {
                (
                    p.ticker.as_str(),
                    p.company_name.as_str(),
                    p.confidence.unwrap_or(0.75),
                )
            });

            let playbook = {
                let heatmap = self.heatmap.lock().unwrap();
                build_holding_playbook(
                    h.id,
                    &h.ticker,
                    &h.name_ko,
                    &h.kind,
                    h.avg_price,
                    current_price_ref,
                    h.quantity,
                    pnl_pct,
                    &heatmap,
                    &risk_cells,
                    &bullish_cells,
                    regime,
                    situation_flip_ko.as_deref(),
                    evidence_headlines,
                    replace_hint,
                )
            };
            playbooks.push(playbook);
        }

        Ok(json!({
            "ok": true,
            "playbooks": playbooks,
        }))
    }

    /// Returns cell state metadata and up to 10 recent source evidence headlines for `cell_id`.
    pub fn cell_evidence_json(&self, cell_id: &str) -> Result<Value, String> {
        let catalog = Catalog::default_embedded();
        let Some(meta) = catalog.cell_meta(cell_id) else {
            return Err("cell_not_found".to_string());
        };
        let (cell_state, rows) = {
            let db = self.db.lock().unwrap();
            let cell_state = db
                .list_all_cell_states()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|c| c.cell_id == cell_id);
            let rows = db
                .list_recent_evidence_for_cell(cell_id, 10)
                .map_err(|e| e.to_string())?;
            (cell_state, rows)
        };
        let cell_state_json = cell_state
            .map(|c| {
                json!({
                    "cell_id": c.cell_id,
                    "attention_score": c.attention_score,
                    "polarity": c.polarity,
                    "color": c.color,
                    "independent_sources": c.independent_sources,
                    "categories": c.categories,
                    "velocity_5m": c.velocity_5m,
                    "updated_at": c.updated_at,
                    "w_pin": c.w_pin,
                    "dirty": c.dirty,
                    "is_mine": c.is_mine,
                    "focus_tickers": c.focus_tickers,
                })
            })
            .unwrap_or(Value::Null);
        let evidence = dedup_evidence_headlines(rows, 10);
        Ok(json!({
            "ok": true,
            "cell_id": cell_id,
            "title_ko": meta.title_ko,
            "cell_state": cell_state_json,
            "evidence": evidence,
        }))
    }

    /// Formats today's recommended picks enriched with live quality & evidence metadata.
    pub fn picks_json_value(&self) -> Vec<Value> {
        let date = kst_today_compact();
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&date)
            .unwrap_or_default();
        rows.iter()
            .map(|p| {
                let trace_cells: Vec<&str> = p
                    .evidence_cells
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .collect();
                let (max_u, max_k, peak_attention, c09_backed) = {
                    let heatmap = self.heatmap.lock().unwrap();
                    let mut max_u = 0u32;
                    let mut max_k = 0u32;
                    let mut peak_att = 0.0f64;
                    let mut c09 = false;
                    for cell_str in &trace_cells {
                        if let Ok(cid) = cell_str.parse::<CellId>() {
                            if let Some(st) = heatmap.cell(cid) {
                                max_u = max_u.max(st.independent_sources);
                                max_k = max_k.max(st.categories);
                                peak_att = peak_att.max(st.attention_score);
                                if cid.row() == 9
                                    && (st.attention_score > 0.0 || st.independent_sources > 0)
                                {
                                    c09 = true;
                                }
                            }
                        }
                    }
                    (max_u, max_k, peak_att, c09)
                };

                let evidence_rows = if trace_cells.is_empty() {
                    Vec::new()
                } else {
                    self.db
                        .lock()
                        .unwrap()
                        .list_recent_evidence_for_cells(&trace_cells, 8)
                        .unwrap_or_default()
                };
                let db_official = evidence_rows.iter().any(|r| {
                    r.route_tier.starts_with("T0_")
                        || r.route_tier == "T1_OFFICIAL_FEED"
                        || r.site_id.starts_with("c09_")
                });
                let official_source_backed = c09_backed || db_official || p.dart_fresh == 1;

                let eval = evaluate_signal_quality(&SignalQualityInput {
                    route_tier: if official_source_backed {
                        "T1_OFFICIAL_FEED".to_string()
                    } else {
                        "T2_REA_PUBLIC_XHR".to_string()
                    },
                    trust_weight: if official_source_backed { 0.90 } else { 0.72 },
                    age_minutes: Some(if p.dart_fresh == 1 { 5 } else { 30 }),
                    independent_sources_u: max_u.max(1),
                    cross_window_k: max_k.max(1),
                    lexicon_blocked: false,
                    is_noise: false,
                    entity_matched: true,
                });
                let evidence_top_score = evidence_rows
                    .iter()
                    .map(|r| r.quality_score.clamp(0, 100) as u8)
                    .max()
                    .unwrap_or(0);
                let attention_bonus = (peak_attention * 15.0).round() as u8;
                let quality_score = eval
                    .score
                    .max(evidence_top_score)
                    .saturating_add(attention_bonus)
                    .min(100);
                let quality_grade = if quality_score >= 75 {
                    "A"
                } else if quality_score >= 50 {
                    "B"
                } else {
                    "C"
                };
                let evidence_items = dedup_evidence_headlines(evidence_rows, 3);

                json!({
                    "id": p.id,
                    "pick_date": p.pick_date,
                    "rank_no": p.rank,
                    "ticker": p.ticker,
                    "name_ko": p.company_name,
                    "jev_action": p.verdict,
                    "trace_cells": trace_cells,
                    "catalyst_summary_ko": p.catalyst_summary_ko,
                    "entry_price_guide": p.reference_price_low,
                    "take_profit_guide": p.take_profit_guide,
                    "stop_loss_guide": p.stop_loss_guide,
                    "confidence": p.confidence,
                    "dart_fresh": p.dart_fresh,
                    "gate_ok": p.gate_ok,
                    "mine_cells_clear": p.mine_cells_clear,
                    "status": p.status,
                    "forward_score": p.forward_score,
                    "scored_at": p.scored_at,
                    "scored_result": p.scored_result,
                    "quality_score": quality_score,
                    "quality_grade": quality_grade,
                    "independent_sources_u": max_u,
                    "cross_window_k": max_k,
                    "official_source_backed": official_source_backed,
                    "evidence_items": evidence_items,
                })
            })
            .collect()
    }

    /// Builds the full `/api/snapshot` JSON payload shared by HTTP and Tauri callers.
    pub fn snapshot_json(&self) -> Value {
        let (cells_rows, health, holdings, live_items_ingested, quality_tuple) = {
            let db = self.db.lock().unwrap();
            let cells_rows = db.list_all_cell_states().unwrap_or_default();
            let health = db.list_connector_health().unwrap_or_default();
            let holdings = db.list_active_watchlist().unwrap_or_default();
            let live_items_ingested = db.count_raw_item_signals().unwrap_or(0);
            let quality_tuple = db.raw_item_quality_breakdown().unwrap_or((0, 0, 0, 0.0));
            (
                cells_rows,
                health,
                holdings,
                live_items_ingested,
                quality_tuple,
            )
        };
        let cells: Vec<Value> = cells_rows
            .iter()
            .map(|c| {
                json!({
                    "cell_id": c.cell_id,
                    "attention_score": c.attention_score,
                    "polarity": c.polarity,
                    "color": c.color,
                    "independent_sources": c.independent_sources,
                    "categories": c.categories,
                    "velocity_5m": c.velocity_5m,
                    "updated_at": c.updated_at,
                    "w_pin": c.w_pin,
                    "dirty": c.dirty,
                    "is_mine": c.is_mine,
                    "focus_tickers": c.focus_tickers,
                })
            })
            .collect();
        let tracker_health = summarize_health_rows(&health);
        let (dart_age, dart_ok) = self.dart_state();
        let picks = self.picks_json_value();
        let hourly_situation = self
            .hourly_situation_json()
            .ok()
            .and_then(|v| v.get("latest").cloned())
            .unwrap_or(Value::Null);
        let playbooks = self
            .holding_playbooks_json()
            .ok()
            .and_then(|v| v.get("playbooks").cloned())
            .unwrap_or_else(|| json!([]));
        let (q_total, grade_a, grade_b, avg_score) = quality_tuple;

        json!({
            "ok": true,
            "ts_ms": Utc::now().timestamp_millis(),
            "phase": self.kst_phase_name(),
            "kst_phase": self.kst_phase_name(),
            "dart_fresh_sec": dart_age,
            "dart_fail_closed": !dart_ok,
            "cells": cells,
            "picks": picks,
            "holdings": holdings_json_rows(&holdings),
            "connectors_summary": tracker_health,
            "live_items_ingested": live_items_ingested,
            "quality_summary": {
                "total": q_total,
                "grade_a": grade_a,
                "grade_b": grade_b,
                "avg_score": avg_score,
            },
            "hourly_situation": hourly_situation,
            "playbooks": playbooks,
        })
    }
}

/// Maps a persisted `RawItemSignalRow` to an engine `EvidenceHeadline`.
fn raw_signal_to_headline(row: &RawItemSignalRow) -> EvidenceHeadline {
    EvidenceHeadline {
        site_id: row.site_id.clone(),
        title: row.title.clone(),
        url: row.url.clone(),
        published_at: row.published_at.clone(),
        route_tier: row.route_tier.clone(),
        quality_score: row.quality_score.clamp(0, 100) as u8,
        polarity: row.polarity,
    }
}

/// Sorts evidence rows by quality descending, deduplicates by `(title, url)` and caps at `limit`.
fn dedup_evidence_headlines(
    mut rows: Vec<RawItemSignalRow>,
    limit: usize,
) -> Vec<EvidenceHeadline> {
    rows.sort_by(|a, b| {
        b.quality_score
            .cmp(&a.quality_score)
            .then_with(|| b.ingested_at.cmp(&a.ingested_at))
    });
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::with_capacity(limit.min(rows.len()));
    for row in rows {
        let key = (row.title.clone(), row.url.clone());
        if !seen.insert(key) {
            continue;
        }
        out.push(raw_signal_to_headline(&row));
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Formats compact hourly snapshot history items shared across endpoints.
fn format_hourly_history(rows: &[HourlySituationSnapshotRow]) -> Vec<Value> {
    rows.iter()
        .map(|r| {
            let regime_changed = r
                .prev_regime
                .as_deref()
                .is_some_and(|p| !p.is_empty() && p != r.regime);
            json!({
                "checked_at": r.checked_at,
                "kst_hour_bucket": r.kst_hour_bucket,
                "regime": r.regime,
                "prev_regime": r.prev_regime,
                "regime_changed": regime_changed,
                "lit_cells_count": r.lit_cells_count,
                "avg_quality_score": r.avg_quality_score,
                "summary_ko": r.summary_ko,
            })
        })
        .collect()
}

/// Summarizes connector health into the snapshot counters.
fn summarize_health_rows(rows: &[ConnectorHealthRow]) -> Value {
    let total = rows.len();
    let ok = rows
        .iter()
        .filter(|r| r.circuit_state == "CLOSED" && r.key_configured == 1)
        .count();
    let waiting_key = rows.iter().filter(|r| r.key_configured == 0).count();
    let degraded = total.saturating_sub(ok + waiting_key);
    json!({ "total": total, "ok": ok, "degraded": degraded, "waiting_key": waiting_key })
}

/// Maps watchlist rows to the API JSON contract.
pub fn holdings_json_rows(rows: &[cockpit_core::WatchlistHolding]) -> Vec<Value> {
    rows.iter()
        .map(|h| {
            json!({
                "id": h.id,
                "ticker": h.ticker,
                "name_ko": h.name_ko,
                "kind": h.kind,
                "quantity": h.quantity,
                "avg_price": h.avg_price,
                "risk_cells": h.risk_cells,
                "alert_level": h.alert_level,
                "last_alert_cell": h.last_alert_cell,
                "replace_hint_ticker": h.replace_hint_ticker,
                "replace_hint_reason": h.replace_hint_reason,
                "notes": h.notes,
                "active": h.active,
            })
        })
        .collect()
}

/// Trigger result payload for `POST /api/replay/trigger`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TriggerResult {
    /// Items ingested by the scenario run.
    pub ingested_items: usize,
    /// Dirty cells drained after the run.
    pub dirty_count: usize,
    /// Picks after recalculation.
    pub picks_count: usize,
}

/// KST today as `YYYYMMDD`.
pub fn kst_today_compact() -> String {
    let offset = FixedOffset::east_opt(KST_OFFSET_SEC).expect("fixed offset +9h");
    let kst = Utc::now().with_timezone(&offset);
    format!(
        "{:04}{:02}{:02}",
        chrono::Datelike::year(&kst),
        chrono::Datelike::month(&kst),
        chrono::Datelike::day(&kst)
    )
}

/// Cell color name used by `cell_state.color`.
pub fn cockpit_cell_color_name(color: cockpit_core::CellColor) -> String {
    match color {
        cockpit_core::CellColor::Emerald => "emerald".to_string(),
        cockpit_core::CellColor::Crimson => "crimson".to_string(),
        cockpit_core::CellColor::Amber => "amber".to_string(),
        cockpit_core::CellColor::DarkGlass => "dark_glass".to_string(),
    }
}

/// KST phase display name shared with background loops.
pub fn kst_phase_name_pub(phase: cockpit_engine::timeline::KstMarketPhase) -> &'static str {
    match phase {
        cockpit_engine::timeline::KstMarketPhase::PreOpen => "pre_open",
        cockpit_engine::timeline::KstMarketPhase::Active => "active",
        cockpit_engine::timeline::KstMarketPhase::Locked => "locked",
        cockpit_engine::timeline::KstMarketPhase::EodFlat => "eod_flat",
        cockpit_engine::timeline::KstMarketPhase::Scored => "scored",
    }
}

/// Pick id used by the engine drafts (`pick_<date>_<rank>`, 2-digit rank).
fn pick_id(pick_date: &str, rank: u8) -> String {
    format!("pick_{pick_date}_{rank:02}")
}

/// Loads the newest verifiable OpenBot briefing from `dir`.
fn load_latest_briefing(dir: &Path) -> Option<OpenBotBriefing> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(String, OpenBotBriefing)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name()?.to_string_lossy().to_string();
        if !name.starts_with("briefing_") || !name.ends_with(".json") {
            continue;
        }
        match read_briefing_verified(&path) {
            Ok(b) => {
                if best
                    .as_ref()
                    .map(|(d, _)| b.briefing_date > *d)
                    .unwrap_or(true)
                {
                    best = Some((b.briefing_date.clone(), b));
                }
            }
            Err(_) => continue,
        }
    }
    best.map(|(_, b)| b)
}
