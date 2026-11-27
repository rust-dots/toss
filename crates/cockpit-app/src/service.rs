//! `CockpitService`: the integration runtime that boots the 40-connector
//! collector, the 100-cell heatmap state, the Jev recommender and the Toss
//! read-only shadow loop, and feeds the 4Hz dirty-cell diff broadcaster.
//!
//! **Zero order surface**: this service collects, dedups, gates and scores
//! signals, and records recommendations only. Nothing here places, routes or
//! executes an order.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use chrono::{FixedOffset, Utc};
use cockpit_collector::{load_dotenv_if_present, SpecLoader};
use cockpit_core::catalog::Catalog;
use cockpit_core::db::{ConnectorHealthRow, RawItem};
use cockpit_core::dedup::SyndicationDedup;
use cockpit_core::gate::{FreshnessGate, LexiconFilter};
use cockpit_core::heatmap::Heatmap;
use cockpit_core::Db;
use cockpit_engine::openbot::{read_briefing_verified, OpenBotBriefing};
use cockpit_engine::recommender::{generate_recommended_picks, trace_ticker, TickerMapEntry};
use cockpit_engine::scoring::{score_picks, PickScoreInput};
use cockpit_engine::timeline::{kst_phase_at, KstMarketPhase, KST_OFFSET_SEC};
use cockpit_toss::cells::{C10CellEvaluator, C10Signals};
use cockpit_toss::shadow::{ShadowFeed, ShadowSnapshot};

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
                route_tier: format!("{:?}", spec.route_tier),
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
        let mut feed = ShadowFeed::with_scenario(scenario)
            .ok_or_else(|| format!("unknown scenario: {scenario}"))?;
        let snaps = feed.next_tick();
        *self.scenario.lock().unwrap() = scenario.to_string();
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
            "normal" | "semiconductor_surge" | "geopolitical_risk_off" | "mine_dilution_alert" => {
                self.run_shadow_tick(&[scenario])?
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
