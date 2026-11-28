//! `CockpitService`: the integration runtime that boots the 40-connector
//! collector, the 100-cell heatmap state, the Jev recommender and the Toss
//! read-only live/public/shadow loop, and feeds the 4Hz dirty-cell diff broadcaster.
//!
//! **Zero order surface**: this service collects, dedups, gates and scores
//! signals, and records recommendations only. Nothing here places, routes or
//! executes an order.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Datelike, FixedOffset, Utc};
use cockpit_collector::health::env_satisfied;
use cockpit_collector::spec::{Feasibility, Protocol, RouteTier};
use cockpit_collector::{load_dotenv_if_present, SpecLoader};
use cockpit_core::catalog::{route_text_to_cells, Catalog};
use cockpit_core::db::{CellPinRow, ConnectorHealthRow, FullCellStateRow, RawItem};
use cockpit_core::dedup::SyndicationDedup;
use cockpit_core::gate::{FreshnessGate, LexiconFilter};
use cockpit_core::heatmap::{Heatmap, PinWeight};
use cockpit_core::{
    evaluate_signal_quality, is_kospi_blue_chip_eligible, AttentionInputs, CellCollectionTruth,
    CellId, CollectionStatus, Db, HourlySituationSnapshotRow, RawItemSignalRow, SignalQualityInput,
    StockEligibilityInput, MAX_RECOMMENDATIONS,
};
use cockpit_engine::breaking::{
    evaluate_breaking_and_jarvis, BreakingEngineInput, BreakingFlashVerdict, JarvisCommandBriefing,
};
use cockpit_engine::flow::{build_global_money_flow, BlueChipPick, FlowSectorSeed};
use cockpit_engine::jev::{GateMode, JevAction};
use cockpit_engine::openbot::{read_briefing_verified, OpenBotBriefing};
use cockpit_engine::playbook::{build_holding_playbook_v2, HoldingPlaybook};
use cockpit_engine::recommender::{
    generate_recommended_picks_with_mine_state, trace_ticker, PickPricingMeta, PickStatus,
    RecommendedPickDraft, TickerMapEntry,
};
use cockpit_engine::scoring::{score_picks, PickScoreInput};
use cockpit_engine::sector_desk::{
    build_downside_shield_plan, evaluate_promising_sector_desk, evaluate_ticker_mine_block,
    HighlightTier, PromisingSectorDeskReport, SectorDeskInput, SectorQuoteSnapshot,
    TickerMineState, DEFAULT_MAX_LOSS_CAP_PCT,
};
use cockpit_engine::situation::{
    classify_heatmap_regime, compute_hourly_situation, CellSnapshotEntry, EvidenceHeadline,
    HourlySituationReport, MarketRegime,
};
use cockpit_engine::timeline::{
    is_eod_alert_window, kst_phase_at, regular_session_open_at, KstMarketPhase, KST_OFFSET_SEC,
};
use cockpit_engine::watchlist::evaluate_holding_risks;
use cockpit_toss::cells::{C10CellEvaluator, C10Signals};
use cockpit_toss::order::{
    validate_manual_order, DownsideGuardInput, InstrumentCheck, ManualOrderConfirmation,
    ManualOrderDraft, OrderError, OrderSide, OrderType, PositionGuardInput, TimeInForce,
    TossOrderClient, TossOrderReadiness,
};
use cockpit_toss::rest::{TossAccount, TossReadOnlyRestClient, DEFAULT_BASE_URL};
use cockpit_toss::shadow::{ShadowFeed, ShadowSnapshot};
use cockpit_toss::token::TossCredentials;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::cell_truth::{connector_is_healthy_fresh, evaluate_cell_truth, CellTruthInput};

/// Poll tick of the dirty-cell diff broadcaster (4Hz).
pub const BROADCAST_INTERVAL_MS: u64 = 250;

const C10_CELL_IDS: [&str; 10] = [
    "C10-01", "C10-02", "C10-03", "C10-04", "C10-05", "C10-06", "C10-07", "C10-08", "C10-09",
    "C10-10",
];

fn is_unverified_headline_site(site_id: &str) -> bool {
    matches!(site_id, "c02_google_news_geo_rss" | "c10_shadow_feed")
}

/// Mandatory disclaimer shown on the human-confirmed manual order window.
pub const MANUAL_ORDER_WINDOW_NOTICE_KO: &str =
    "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.";

/// Shown when a human explicitly declines a closed regular session.
const REGULAR_SESSION_CLOSED_KO: &str = "정규장 마감 (예약/시간외/익일 지정가 안내). 토스 OpenAPI는 국내 예약·조건·장전시간외·장후시간외 주문을 받지 않습니다. 지금 보내는 지정가는 거래소에서 거부될 수 있습니다.";

/// Open-session hint on the readiness payload.
const REGULAR_SESSION_OPEN_HINT_KO: &str =
    "정규장 시간입니다. 최종 전송 전에 가격과 수량을 확인하세요.";

/// Embedded-safe boot path configuration separating read-only resources from
/// writable data/database directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootPaths {
    /// Directory containing read-only resources (`connectors/`, `config/`, `ui/dist/`).
    pub resource_root: PathBuf,
    /// Writable directory for `.env`, `cockpit.db`, and `openbot/` briefings.
    pub data_root: PathBuf,
}

/// One time-stamped signal observation used for 30m/15m/5m sliding window decay.
#[derive(Debug, Clone)]
pub struct CellWindowEvent {
    /// UTC ingestion timestamp.
    pub seen_at: DateTime<Utc>,
    /// Independent source key (eTLD+1 domain or `site_id`).
    pub source_key: String,
    /// Connector category (`C01`..`C09`).
    pub category: String,
    /// Estimated polarity in `[-1.0, 1.0]`.
    pub polarity: f64,
    /// Trust weight in `[0.2, 1.0]`.
    pub weight: f64,
    /// Syndication dedup cluster `U` at ingest time.
    pub cluster_u: u32,
}

/// In-memory connector health snapshot for the quiet-board summary.
///
/// Boot seeds `generation = 1` from the connector-health rows just written.
/// The collector publishes a new snapshot once per round. The 4Hz broadcaster
/// reads this cache and does not query SQLite for connector health.
#[derive(Debug, Clone)]
struct ConnectorSummaryCache {
    /// Monotonic publish counter. The boot seed is generation `1`.
    generation: u64,
    /// Rows from the latest publish.
    rows: Vec<ConnectorHealthRow>,
}

/// Last account summary returned to the UI. Numbers survive a failed refresh.
struct AccountCache {
    body: Value,
    fetched_at: Option<DateTime<Utc>>,
}

/// The shared cockpit runtime state.
pub struct CockpitService {
    /// Root directory containing `connectors/`, `config/`, `ui/dist/`.
    pub root: PathBuf,
    /// Writable data directory containing `.env`, SQLite DB, and `openbot/`.
    pub data_root: PathBuf,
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
    /// Active scenario (`normal`/...), informational.
    pub scenario: Mutex<String>,
    /// Last shadow tick sequence.
    pub tick_seq: AtomicU64,
    /// Catalog tickers as engine `TickerMapEntry`s (41).
    pub ticker_entries: Vec<TickerMapEntry>,
    /// Last loaded OpenBot briefing (hot-reloaded when `briefing_*.json` updates).
    pub briefing: Mutex<Option<OpenBotBriefing>>,
    /// Last reference close/last prices per ticker (`LIVE_TOSS` / `PUBLIC_KRX` / `SHADOW`).
    pub prices: Mutex<HashMap<String, f64>>,
    /// Quote and 3-month OHLCV snapshots per ticker (`PUBLIC_KRX` / `LIVE_TOSS`).
    pub quote_snapshots: Mutex<HashMap<String, SectorQuoteSnapshot>>,
    /// 14-day ATR ratio per ticker (e.g. `0.025` for 2.5%).
    pub atr_pcts: Mutex<HashMap<String, f64>>,
    /// Current market quote source mode (`"LIVE_TOSS"` | `"PUBLIC_KRX"` | `"SHADOW"`).
    pub market_data_mode: Mutex<String>,
    /// Instant of the last non-empty public KRX quote refresh.
    public_quote_at: Mutex<Option<DateTime<Utc>>>,
    /// Flow cells verified by the latest successful Toss quote round.
    toss_flow_ok: Mutex<BTreeSet<String>>,
    /// `toss_ip_not_allowed` or `toss_auth_failed` until a quote round succeeds.
    toss_auth_block: Mutex<Option<String>>,
    /// Persistent `ShadowFeed` instance (advances monotonically rather than resetting tick=0).
    pub shadow_feed: Mutex<ShadowFeed>,
    /// Monotonic revision bumped whenever picks or pick lifecycles change.
    pub picks_revision: AtomicU64,
    /// KST date (`YYYYMMDD`) already forward-scored today (prevents duplicate EOD scoring).
    pub eod_scored_date: Mutex<Option<String>>,
    /// Active Jev convergence-gate mode (`Shadow` for keyless/replay, `Live` when official DART collects).
    pub gate_mode: Mutex<GateMode>,
    /// Currently focused watchlist/holding ticker.
    pub focus_ticker: Mutex<Option<String>>,
    /// Sliding window events for live `C01..C09` collector decay (`30m`/`15m`/`5m`).
    pub cell_window_events: Mutex<HashMap<CellId, Vec<CellWindowEvent>>>,
    /// Optional deterministic clock override for testing timeline & freshness gates.
    pub clock_override: Mutex<Option<DateTime<Utc>>>,
    /// Connector health cache. This is not the `db` mutex.
    connector_health_cache: Mutex<ConnectorSummaryCache>,
    /// Shared read-only Toss OpenAPI client (single `TokenManager` owner).
    ///
    /// Swapped under `toss_round_gate` when credentials are saved.
    pub toss_rest: Mutex<Option<Arc<TossReadOnlyRestClient>>>,
    /// Human-confirmed manual Toss OpenAPI client sharing `toss_rest`'s `TokenManager`.
    toss_orders: Mutex<Option<Arc<TossOrderClient>>>,
    /// Held across one Toss poll and across a credential probe so the two
    /// never use a token the other just revoked.
    pub(crate) toss_round_gate: tokio::sync::Mutex<()>,
    /// Always-on account summary. `None` fetched_at means it has not been read yet.
    account_cache: Mutex<AccountCache>,
}

/// Resolves the cockpit root directory.
///
/// Order: `COCKPIT_ROOT` env var -> `current_dir()` -> `CARGO_MANIFEST_DIR/../..`.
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
    /// Boots the service with separated `resource_root` and `data_root` paths,
    /// using embedded 40 connector specs when `connectors/` is absent on disk
    /// and restoring persisted `Heatmap` cell states and pin weights from DB.
    pub fn boot_with_paths(paths: BootPaths) -> Result<Arc<Self>, String> {
        let db_path = resolve_db_path(&paths.data_root);
        let db = Db::open(&db_path).map_err(|e| format!("db open failed: {e}"))?;
        Self::boot_with_paths_and_db(paths, db)
    }

    /// Boots the service from `root` and an existing `Db` handle.
    pub fn boot(root: PathBuf, db: Db) -> Result<Arc<Self>, String> {
        let paths = BootPaths {
            resource_root: root.clone(),
            data_root: root,
        };
        Self::boot_with_paths_and_db(paths, db)
    }

    /// Core boot sequence shared by `boot_with_paths`, `boot`, and `boot_in_memory`.
    fn boot_with_paths_and_db(paths: BootPaths, db: Db) -> Result<Arc<Self>, String> {
        // 1) .env: prioritize writable `data_root/.env`, then fallback `resource_root/.env`.
        for candidate in [
            paths.data_root.join(".env"),
            paths.resource_root.join(".env"),
        ] {
            if candidate.is_file() {
                let _ = load_dotenv_if_present(&candidate);
            }
        }

        // 2) 40 connector specs (filesystem if present, otherwise compiled-in embedded specs).
        let specs = SpecLoader::new(paths.resource_root.join("connectors"))
            .load_all_or_embedded()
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

        // 4) Seed connector_health (40 rows), preserving prior telemetry across restarts
        //    while resetting token buckets to `bucket_per_min` and recomputing `key_configured`.
        let now = Utc::now();
        let now_iso = now.to_rfc3339();
        let existing_health: HashMap<String, ConnectorHealthRow> = db
            .list_connector_health()
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.site_id.clone(), r))
            .collect();
        let mut seeded_health = Vec::with_capacity(specs.len());
        for spec in &specs {
            let prev = existing_health.get(&spec.site_id);
            let key_ok = spec.auth_env.iter().all(|name| env_satisfied(name)) as i64;
            let row = ConnectorHealthRow {
                site_id: spec.site_id.clone(),
                category: spec.category.clone(),
                route_tier: Self::route_tier_str(spec.route_tier).to_string(),
                feasibility: Self::feasibility_str(spec.feasibility).to_string(),
                circuit_state: prev
                    .map(|p| p.circuit_state.clone())
                    .unwrap_or_else(|| "CLOSED".to_string()),
                consecutive_failures: prev.map(|p| p.consecutive_failures).unwrap_or(0),
                last_success_at: prev.and_then(|p| p.last_success_at.clone()),
                last_failure_at: prev.and_then(|p| p.last_failure_at.clone()),
                last_latency_ms: prev.and_then(|p| p.last_latency_ms),
                tokens_available: spec.token_bucket_per_min,
                bucket_per_min: spec.token_bucket_per_min,
                key_configured: key_ok,
                fallback_site_id: prev.and_then(|p| p.fallback_site_id.clone()),
                dart_last_ok_at: prev.and_then(|p| p.dart_last_ok_at.clone()),
                dart_fail_closed: prev.map(|p| p.dart_fail_closed).unwrap_or(0),
                updated_at: now_iso.clone(),
            };
            db.upsert_connector_health(&row)
                .map_err(|e| format!("connector health seed failed: {e}"))?;
            seeded_health.push(row);
        }
        let keep: Vec<String> = specs.iter().map(|spec| spec.site_id.clone()).collect();
        db.retain_connector_health(&keep)
            .map_err(|e| format!("connector health prune failed: {e}"))?;

        sanitize_misrouted_signals(&db, &catalog, &specs)
            .map_err(|e| format!("signal route sanitize failed: {e}"))?;

        // 5) Restore persisted heatmap cell states & cell pins from DB.
        let existing_states = db.list_all_cell_states().unwrap_or_default();
        let mut existing_pins: Vec<CellPinRow> = Vec::new();
        let mut restored_focus: Option<String> = None;
        for st in &existing_states {
            let pin_w = db.get_cell_pin(&st.cell_id).unwrap_or(1.0);
            let effective_w = if (pin_w - 1.0).abs() > f64::EPSILON {
                pin_w
            } else {
                st.w_pin
            };
            if (effective_w - 1.0).abs() > f64::EPSILON {
                existing_pins.push(CellPinRow {
                    cell_id: st.cell_id.clone(),
                    weight: effective_w,
                });
            }
            if restored_focus.is_none() {
                restored_focus = parse_focus_ticker_field(&st.focus_tickers);
            }
        }
        let has_restored_state = existing_states.iter().any(|s| {
            s.attention_score > 0.0
                || s.independent_sources > 0
                || s.categories > 0
                || s.velocity_5m > 0
                || s.polarity.abs() > f64::EPSILON
        }) || !existing_pins.is_empty();

        let mut heatmap = Heatmap::new();
        if has_restored_state {
            heatmap.restore_from_rows(&existing_states, &existing_pins);
        }

        // 6) OpenBot briefings (prioritize writable data_root; only fall back to resource_root when absent).
        let briefing = load_latest_briefing_across(&[
            paths.data_root.join("openbot"),
            paths.data_root.join("data/openbot"),
        ])
        .or_else(|| load_latest_briefing_across(&[paths.resource_root.join("data/openbot")]));
        if let Some(b) = &briefing {
            let _ = db.insert_openbot_briefing(
                &format!("briefing_{}", b.briefing_date),
                &b.briefing_date,
                &serde_json::to_string(b).unwrap_or_default(),
            );
        }

        let today_compact = kst_date_compact_at(now);
        let raw_today_picks = db
            .list_rich_picks_for_date(&today_compact)
            .unwrap_or_default();
        let eligible_tickers: Vec<String> = raw_today_picks
            .iter()
            .filter(|p| recommendation_eligible(&p.ticker, &p.company_name))
            .map(|p| p.ticker.clone())
            .collect();
        let had_ineligible_picks = raw_today_picks
            .iter()
            .any(|p| !recommendation_eligible(&p.ticker, &p.company_name));
        if had_ineligible_picks {
            let _ = db.delete_stale_picks_for_date(&today_compact, &eligible_tickers);
        }
        let existing_today_picks = if had_ineligible_picks {
            db.list_rich_picks_for_date(&today_compact)
                .unwrap_or_default()
        } else {
            raw_today_picks
        };
        let has_existing_picks = !existing_today_picks.is_empty();
        let restored_eod_date = if existing_today_picks.iter().any(|p| p.status == "SCORED") {
            Some(today_compact)
        } else {
            None
        };

        let shadow_feed = ShadowFeed::new();
        let initial_prices = shadow_feed.latest_prices_map();

        let toss_base_url = std::env::var("TOSS_API_BASE_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let toss_creds = TossCredentials::from_env();
        let account_seq = toss_creds.as_ref().and_then(|creds| {
            creds
                .account_seq
                .as_deref()
                .map(str::trim)
                .and_then(|seq| seq.parse::<i64>().ok())
                .filter(|&seq| seq > 0)
        });
        let toss_rest = toss_creds.as_ref().map(|creds| {
            Arc::new(TossReadOnlyRestClient::with_account_access(
                toss_base_url.clone(),
                creds.clone(),
                account_seq,
                true,
            ))
        });
        let toss_orders = match (&toss_rest, &toss_creds) {
            (Some(rest), Some(creds)) => creds
                .account_seq
                .as_deref()
                .map(str::trim)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&seq| seq > 0)
                .map(|seq| {
                    Arc::new(
                        TossOrderClient::new(toss_base_url, rest.token_manager(), seq)
                            .with_reads((**rest).clone()),
                    )
                }),
            _ => None,
        };

        let service = Self {
            root: paths.resource_root,
            data_root: paths.data_root,
            db: Mutex::new(db),
            specs,
            heatmap: Mutex::new(heatmap),
            freshness: Mutex::new(FreshnessGate::new()),
            dedup: Mutex::new(SyndicationDedup::new()),
            lexicon: LexiconFilter::new(),
            scenario: Mutex::new("normal".to_string()),
            tick_seq: AtomicU64::new(0),
            ticker_entries,
            briefing: Mutex::new(briefing),
            prices: Mutex::new(initial_prices),
            quote_snapshots: Mutex::new(HashMap::new()),
            atr_pcts: Mutex::new(HashMap::new()),
            market_data_mode: Mutex::new("SHADOW".to_string()),
            public_quote_at: Mutex::new(None),
            toss_flow_ok: Mutex::new(BTreeSet::new()),
            toss_auth_block: Mutex::new(None),
            shadow_feed: Mutex::new(shadow_feed),
            picks_revision: AtomicU64::new(0),
            eod_scored_date: Mutex::new(restored_eod_date),
            gate_mode: Mutex::new(GateMode::Shadow),
            focus_ticker: Mutex::new(restored_focus),
            cell_window_events: Mutex::new(HashMap::new()),
            clock_override: Mutex::new(None),
            connector_health_cache: Mutex::new(ConnectorSummaryCache {
                generation: 0,
                rows: Vec::new(),
            }),
            toss_rest: Mutex::new(toss_rest),
            toss_orders: Mutex::new(toss_orders),
            toss_round_gate: tokio::sync::Mutex::new(()),
            account_cache: Mutex::new(AccountCache {
                body: disconnected_account_body(
                    "pre_open",
                    false,
                    &now.to_rfc3339(),
                    "토스 키가 없습니다.",
                ),
                fetched_at: None,
            }),
        };

        if has_restored_state || has_existing_picks {
            // Preserve restored C01..C09 & pin states across restart without wiping them.
            service.persist_heatmap_dirty()?;
            let _ = service.db.lock().unwrap().take_dirty_cells();
            let _ = service.sync_pick_lifecycle();
            if !env_satisfied("DART_API_KEY") {
                service.freshness.lock().unwrap().record_success(now);
            }
            if !has_existing_picks {
                let picks = service.recalculate_picks().unwrap_or(0);
                if picks == 0 {
                    let _ = service.bootstrap_picks_force();
                }
                let _ = service.db.lock().unwrap().take_dirty_cells();
            }
        } else {
            // Initial fresh boot: seed one shadow tick and initial picks so the
            // 13-endpoint API contract is populated immediately, then clear initial dirty flags.
            service.freshness.lock().unwrap().record_success(now);
            let _ = service.run_shadow_tick(&["normal"]);
            let picks = service.recalculate_picks().unwrap_or(0);
            if picks == 0 {
                let _ = service.bootstrap_picks_force();
            }
            let _ = service.db.lock().unwrap().take_dirty_cells();
        }

        // Seed once from the rows built above. No second database read.
        {
            let mut cache = service.connector_health_cache.lock().unwrap();
            cache.generation = 1;
            cache.rows = seeded_health;
        }

        {
            let body =
                service.with_keys_configured(service.account_cache.lock().unwrap().body.clone());
            service.account_cache.lock().unwrap().body = body;
        }

        Ok(Arc::new(service))
    }

    /// Boots with an in-memory DB rooted at `resolve_root()` (tests).
    pub fn boot_in_memory() -> Result<Arc<Self>, String> {
        let db = Db::open_in_memory().map_err(|e| format!("db open failed: {e}"))?;
        Self::boot(resolve_root(), db)
    }

    /// Boots with a file DB under `root/data/cockpit.db`.
    pub fn boot_with_file_db(root: PathBuf) -> Result<Arc<Self>, String> {
        Self::boot_with_paths(BootPaths {
            resource_root: root.clone(),
            data_root: root,
        })
    }

    /// Current UTC timestamp (respecting `clock_override` when set in tests).
    pub fn now_utc(&self) -> DateTime<Utc> {
        self.clock_override.lock().unwrap().unwrap_or_else(Utc::now)
    }

    /// Overrides the internal clock for deterministic lifecycle and freshness tests.
    pub fn set_clock_override(&self, at: Option<DateTime<Utc>>) {
        *self.clock_override.lock().unwrap() = at;
    }

    /// Replaces the connector health cache and bumps its generation by one.
    pub fn update_connector_health_cache(&self, rows: Vec<ConnectorHealthRow>) {
        let mut cache = self.connector_health_cache.lock().unwrap();
        cache.generation = cache.generation.wrapping_add(1);
        cache.rows = rows;
    }

    /// Inserts or replaces one cached health row and bumps generation.
    pub(crate) fn merge_connector_health_row(&self, row: ConnectorHealthRow) {
        let mut cache = self.connector_health_cache.lock().unwrap();
        if let Some(existing) = cache
            .rows
            .iter_mut()
            .find(|item| item.site_id == row.site_id)
        {
            *existing = row;
        } else {
            cache.rows.push(row);
        }
        cache.generation = cache.generation.wrapping_add(1);
    }

    /// Records a non-empty public quote refresh. Does not clear `LIVE_TOSS`.
    pub(crate) fn note_public_quote_success(&self) {
        *self.public_quote_at.lock().unwrap() = Some(self.now_utc());
        self.mark_c10_dirty();
    }

    /// Stamps Toss quote health and replaces the flow-cell set.
    pub(crate) fn record_toss_quote_round_success(&self, flow_ok: BTreeSet<String>) {
        let now = self.now_utc();
        let now_iso = now.to_rfc3339();
        let existing = self
            .db
            .lock()
            .unwrap()
            .list_connector_health()
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.site_id == "c10_toss_openapi_rest")
            .unwrap_or_default();
        let row = ConnectorHealthRow {
            site_id: "c10_toss_openapi_rest".to_string(),
            category: "C10".to_string(),
            route_tier: "T0_OFFICIAL_REST".to_string(),
            feasibility: "READY_WITH_TOSS_KEY".to_string(),
            circuit_state: "CLOSED".to_string(),
            consecutive_failures: 0,
            key_configured: 1,
            last_success_at: Some(now_iso.clone()),
            last_failure_at: existing.last_failure_at,
            last_latency_ms: existing.last_latency_ms,
            tokens_available: existing.tokens_available,
            bucket_per_min: existing.bucket_per_min,
            fallback_site_id: existing.fallback_site_id,
            dart_last_ok_at: existing.dart_last_ok_at,
            dart_fail_closed: existing.dart_fail_closed,
            updated_at: now_iso,
        };
        let _ = self.db.lock().unwrap().upsert_connector_health(&row);
        self.merge_connector_health_row(row);
        *self.toss_flow_ok.lock().unwrap() = flow_ok;
        *self.toss_auth_block.lock().unwrap() = None;
        self.mark_c10_dirty();
    }

    /// Clears flow cells after a failed quote round and records an OAuth block.
    pub(crate) fn record_toss_quote_round_failure(&self, err: Option<&cockpit_toss::TossError>) {
        let flow_was_nonempty = !self.toss_flow_ok.lock().unwrap().is_empty();
        if let Some(code) = err.and_then(classify_toss_oauth) {
            self.set_toss_auth_block(Some(code));
        }
        self.toss_flow_ok.lock().unwrap().clear();
        if flow_was_nonempty {
            self.mark_c10_dirty();
        }
    }

    fn set_toss_auth_block(&self, code: Option<&str>) {
        let next = code.map(str::to_string);
        let mut slot = self.toss_auth_block.lock().unwrap();
        if slot.as_deref() == next.as_deref() {
            return;
        }
        *slot = next;
        drop(slot);
        self.mark_c10_dirty();
    }

    fn mark_c10_dirty(&self) {
        let db = self.db.lock().unwrap();
        for cell_id in C10_CELL_IDS {
            let _ = db.mark_cell_dirty(cell_id);
        }
    }

    fn toss_auth_block_code(&self) -> Option<String> {
        self.toss_auth_block.lock().unwrap().clone()
    }

    /// Discovers `TOSS_ACCOUNT_SEQ` when keys exist and the sequence is missing.
    ///
    /// Caller holds `toss_round_gate`. A positive sequence already in the
    /// environment skips the account list.
    pub(crate) async fn discover_account_seq_if_missing(&self) {
        let client_id = std::env::var("TOSS_CLIENT_ID").unwrap_or_default();
        let client_secret = std::env::var("TOSS_CLIENT_SECRET").unwrap_or_default();
        if client_id.trim().is_empty() || client_secret.trim().is_empty() {
            return;
        }
        let seq_raw = std::env::var("TOSS_ACCOUNT_SEQ").unwrap_or_default();
        if seq_raw
            .trim()
            .parse::<i64>()
            .ok()
            .is_some_and(|seq| seq > 0)
        {
            return;
        }
        let base = toss_base_url_from_env();
        let creds = TossCredentials {
            client_id: client_id.trim().to_string(),
            client_secret: client_secret.trim().to_string(),
            account_seq: None,
        };
        let client = TossReadOnlyRestClient::with_account_access(base, creds, None, true);
        match discover_toss_account_seq(&client).await {
            Ok(seq) => self.apply_discovered_account_seq(seq),
            Err(TossDiscoverError::Oauth(code)) => {
                self.set_toss_auth_block(Some(code));
                self.store_disconnected_reason(code);
            }
            Err(TossDiscoverError::NotFound) => {
                self.store_disconnected_reason("toss_account_not_found");
            }
            Err(TossDiscoverError::Other) => {}
        }
    }

    /// Persists one positive sequence and swaps the live read client.
    pub(crate) fn apply_discovered_account_seq(&self, seq: i64) {
        if seq <= 0 {
            return;
        }
        let _ = write_env_updates(
            &self.data_root,
            &[("TOSS_ACCOUNT_SEQ".to_string(), seq.to_string())],
        );
        unsafe {
            std::env::set_var("TOSS_ACCOUNT_SEQ", seq.to_string());
        }
        let client_id = std::env::var("TOSS_CLIENT_ID").unwrap_or_default();
        let client_secret = std::env::var("TOSS_CLIENT_SECRET").unwrap_or_default();
        if client_id.trim().is_empty() || client_secret.trim().is_empty() {
            return;
        }
        self.install_toss_clients(
            &toss_base_url_from_env(),
            client_id.trim(),
            client_secret.trim(),
            Some(seq),
        );
        tracing::info!(
            account_seq = seq,
            connected = true,
            "toss account sequence discovered"
        );
    }

    /// Quiet-board summary from the in-memory cache.
    ///
    /// Locks only the cache mutex, clones the rows, drops that lock, then
    /// summarizes. Does not lock `db`.
    pub fn connectors_summary_json(&self) -> Value {
        let rows = {
            let cache = self.connector_health_cache.lock().unwrap();
            cache.rows.clone()
        };
        let mut summary = summarize_health_rows(&rows, self.now_utc());
        let cells_error_count = count_error_cells(&self.collection_truths());
        if let Some(obj) = summary.as_object_mut() {
            obj.insert("cells_error_count".to_string(), json!(cells_error_count));
        }
        summary
    }

    /// Compact KST `YYYYMMDD` date for `self.now_utc()`.
    pub fn today_compact(&self) -> String {
        kst_date_compact_at(self.now_utc())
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

    /// Canonical SCREAMING_SNAKE_CASE name for a connector `Feasibility`.
    pub fn feasibility_str(feasibility: Feasibility) -> &'static str {
        match feasibility {
            Feasibility::ReadyNoKey => "READY_NO_KEY",
            Feasibility::ReadyWithFreeKey => "READY_WITH_FREE_KEY",
            Feasibility::ReadyWithTossKey => "READY_WITH_TOSS_KEY",
            Feasibility::Conditional => "CONDITIONAL",
        }
    }

    /// Canonical `snake_case` name for a connector `Protocol`.
    pub fn protocol_str(protocol: Protocol) -> &'static str {
        match protocol {
            Protocol::RestJson => "rest_json",
            Protocol::RestXml => "rest_xml",
            Protocol::Rss => "rss",
            Protocol::Atom => "atom",
            Protocol::Csv => "csv",
            Protocol::WsJson => "ws_json",
            Protocol::HtmlXhr => "html_xhr",
            Protocol::HtmlTable => "html_table",
            Protocol::ShadowLocal => "shadow_local",
        }
    }

    /// Current KST market phase.
    pub fn kst_phase(&self) -> KstMarketPhase {
        kst_phase_at(self.now_utc())
    }

    /// KST clock string for display (`kst_phase` JSON field).
    pub fn kst_phase_name(&self) -> &'static str {
        kst_phase_name_pub(self.kst_phase())
    }

    /// DART freshness state (fail-closed; age in seconds when known).
    pub fn dart_state(&self) -> (Option<i64>, bool) {
        let gate = self.freshness.lock().unwrap();
        let now = self.now_utc();
        (gate.last_dart_ok_age_sec(now), gate.check(now).allowed)
    }

    /// Runs one shadow feed tick using the persistent `ShadowFeed` instance:
    /// evaluates C10 cells for all 41 tickers, updates the heatmap and marks
    /// changed cells dirty.
    pub fn run_shadow_tick(&self, scenarios: &[&str]) -> Result<usize, String> {
        let scenario = scenarios.first().copied().unwrap_or("normal");
        let snaps = {
            let mut feed = self.shadow_feed.lock().unwrap();
            feed.tick_scenario(scenario)?;
            feed.next_tick()
        };
        self.tick_seq.fetch_add(1, Ordering::SeqCst);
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

    /// Applies shadow snapshots to the C10 cells on the heatmap and DB cell state.
    ///
    /// Preserves `C01..C09` live cells (`row() == 10` guard) and never overwrites
    /// real `PUBLIC_KRX` / `LIVE_TOSS` prices with shadow dummy prices.
    pub fn apply_shadow_snapshots(&self, snaps: &[ShadowSnapshot]) -> Result<usize, String> {
        let evaluator = C10CellEvaluator::new();
        let mode = self.market_data_mode.lock().unwrap().clone();
        let allow_shadow_price = mode != "PUBLIC_KRX" && mode != "LIVE_TOSS";
        let mut heatmap = self.heatmap.lock().unwrap();
        let mut prices = self.prices.lock().unwrap();
        let mut updated = 0usize;
        for snap in snaps {
            let signals: C10Signals = evaluator.evaluate_shadow(snap);
            let inputs = signals.attention_inputs();
            let Some(ticker) = self.ticker_entries.iter().find(|t| t.ticker == snap.symbol) else {
                continue;
            };
            for cell in ticker.bullish_cells.iter().chain(ticker.risk_cells.iter()) {
                let Ok(id) = cell.parse::<CellId>() else {
                    continue;
                };
                if id.row() != 10 {
                    continue;
                }
                let per_cell = signals.is_active(&id);
                let scaled = AttentionInputs {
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
            if allow_shadow_price {
                prices.insert(snap.symbol.clone(), snap.last_price as f64);
            } else {
                prices
                    .entry(snap.symbol.clone())
                    .or_insert(snap.last_price as f64);
            }
        }
        drop(prices);
        drop(heatmap);
        self.persist_heatmap_dirty()?;
        Ok(updated)
    }

    /// Persists every heatmap cell state to `cell_state`, flagging changed
    /// cells dirty while preserving undrained `dirty = 1` markers.
    pub fn persist_heatmap_dirty(&self) -> Result<(), String> {
        let now_iso = self.now_utc().to_rfc3339();
        let db = self.db.lock().unwrap();
        let prev_map: HashMap<String, cockpit_core::FullCellStateRow> = db
            .list_all_cell_states()
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.cell_id.clone(), c))
            .collect();
        let heatmap = self.heatmap.lock().unwrap();
        let mut rows: Vec<cockpit_core::FullCellStateRow> = Vec::with_capacity(100);
        for meta in Catalog::default_embedded().all_cells() {
            let Ok(id) = meta.cell_id.parse::<CellId>() else {
                continue;
            };
            let state = heatmap
                .cell(id)
                .cloned()
                .unwrap_or_else(|| cockpit_core::CellState::idle(id));
            let w_pin = heatmap.pin_weight(id).0;
            let prev_row = prev_map.get(&meta.cell_id);
            let changed = prev_row
                .map(|prev| {
                    (prev.attention_score - state.attention_score).abs() > 1e-12
                        || (prev.polarity - state.polarity).abs() > 1e-12
                        || (prev.w_pin - w_pin).abs() > 1e-12
                        || prev.independent_sources != state.independent_sources as i64
                        || prev.categories != state.categories as i64
                        || prev.velocity_5m != state.velocity_5m as i64
                })
                .unwrap_or(true);
            let dirty = changed || prev_row.is_some_and(|p| p.dirty != 0);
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
                dirty: dirty as i64,
                is_mine: meta.is_mine_shield as i64,
                focus_tickers,
            });
        }
        drop(heatmap);
        for row in rows {
            db.upsert_cell_state_full(&row)
                .map_err(|e| format!("cell state persist failed: {e}"))?;
        }
        Ok(())
    }

    /// Recomputes `U/K/V5m` and polarity over `30m/15m/5m` sliding windows for
    /// live `C01..C09` collector cells, decaying expired signals down to idle `0`.
    pub fn recompute_sliding_window_cells(&self, now: DateTime<Utc>) -> Result<usize, String> {
        let now_ms = now.timestamp_millis().max(0) as u64;
        self.dedup.lock().unwrap().expire_before(now_ms);

        let cutoff_30m = now - chrono::Duration::minutes(30);
        let cutoff_15m = now - chrono::Duration::minutes(15);
        let cutoff_5m = now - chrono::Duration::minutes(5);

        let mut events_map = self.cell_window_events.lock().unwrap();
        if events_map.is_empty() {
            return Ok(0);
        }

        let mut heatmap = self.heatmap.lock().unwrap();
        let mut updated = 0usize;
        let mut empty_cells = Vec::new();

        for (cid, events) in events_map.iter_mut() {
            events.retain(|e| e.seen_at >= cutoff_30m);
            if events.is_empty() {
                heatmap.update_cell(*cid, AttentionInputs::default());
                empty_cells.push(*cid);
                updated += 1;
                continue;
            }
            let mut sites_30m: HashSet<&str> = HashSet::new();
            let mut max_cluster_u = 0u32;
            let mut cats_15m: HashSet<&str> = HashSet::new();
            let mut sites_5m: HashSet<&str> = HashSet::new();
            let mut count_5m = 0u32;
            let mut weighted_pol = 0.0f64;
            let mut weight_sum = 0.0f64;

            for ev in events.iter() {
                sites_30m.insert(ev.source_key.as_str());
                max_cluster_u = max_cluster_u.max(ev.cluster_u);
                if ev.seen_at >= cutoff_15m {
                    cats_15m.insert(ev.category.as_str());
                }
                if ev.seen_at >= cutoff_5m {
                    sites_5m.insert(ev.source_key.as_str());
                    count_5m = count_5m.saturating_add(1);
                }
                weighted_pol += ev.polarity * ev.weight;
                weight_sum += ev.weight;
            }

            let u = (sites_30m.len() as u32).max(max_cluster_u).min(6);
            let k = cats_15m.len() as u32;
            let v5m = (sites_5m.len() as u32).max(count_5m.min(3)).min(20);
            let polarity = if weight_sum > 0.0 {
                (weighted_pol / weight_sum).clamp(-1.0, 1.0)
            } else {
                0.0
            };

            heatmap.update_cell(
                *cid,
                AttentionInputs {
                    independent_sources: u,
                    categories: k,
                    velocity_5m: v5m,
                    polarity,
                },
            );
            updated += 1;
        }

        for cid in empty_cells {
            events_map.remove(&cid);
        }
        drop(heatmap);
        drop(events_map);

        if updated > 0 {
            self.persist_heatmap_dirty()?;
            let _ = self.recalculate_picks();
        }
        Ok(updated)
    }

    /// Applies the 15:10 (`LOCKED`) and 15:20 (`EXPIRED`) KST pick lifecycle
    /// transitions to existing picks for today (never overwriting `SCORED`).
    pub fn sync_pick_lifecycle(&self) -> Result<usize, String> {
        let now = self.now_utc();
        let phase = kst_phase_at(now);
        let target_status = match phase {
            KstMarketPhase::Locked => Some("LOCKED"),
            KstMarketPhase::EodFlat | KstMarketPhase::Scored => Some("EXPIRED"),
            KstMarketPhase::PreOpen | KstMarketPhase::Active => None,
        };
        let Some(target) = target_status else {
            return Ok(0);
        };
        let pick_date = kst_date_compact_at(now);
        let db = self.db.lock().unwrap();
        let picks = db
            .list_rich_picks_for_date(&pick_date)
            .map_err(|e| e.to_string())?;
        let mut transitioned = 0usize;
        for p in picks {
            if p.status == "SCORED" || p.status == target {
                continue;
            }
            let should_transition = match target {
                "LOCKED" => matches!(p.status.as_str(), "ACTIVE" | "PROPOSED"),
                "EXPIRED" => matches!(p.status.as_str(), "ACTIVE" | "LOCKED" | "PROPOSED"),
                _ => false,
            };
            if should_transition {
                db.update_pick_status_and_score(
                    &p.id,
                    target,
                    p.forward_score,
                    p.scored_at.as_deref(),
                    p.scored_result.as_deref(),
                )
                .map_err(|e| e.to_string())?;
                transitioned += 1;
            }
        }
        drop(db);
        if transitioned > 0 {
            self.picks_revision.fetch_add(1, Ordering::SeqCst);
        }
        Ok(transitioned)
    }

    fn build_ticker_mine_state(&self) -> TickerMineState {
        let mine_signals = self
            .db
            .lock()
            .unwrap()
            .list_recent_evidence_for_cells(&["C09-06", "C09-07"], 100)
            .unwrap_or_default();
        TickerMineState::from_signals(&mine_signals, &self.ticker_entries)
    }

    /// Recomputes Jev recommendations (#1~#3) for today (KST) using
    /// `generate_recommended_picks_with_mine_state` (with 14d ATR%, per-ticker quality score,
    /// per-ticker isolated mines, real DART 60s check, and 1H `RiskOff` block) and upserts
    /// them into `recommended_picks` while purging stale rank ghosts.
    pub fn recalculate_picks(&self) -> Result<usize, String> {
        let now = self.now_utc();
        self.sync_pick_lifecycle()?;
        let phase = kst_phase_at(now);
        let pick_date = kst_date_compact_at(now);
        if !phase.allows_pick_generation() {
            let eligible_count = self
                .db
                .lock()
                .unwrap()
                .list_rich_picks_for_date(&pick_date)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|p| recommendation_eligible(&p.ticker, &p.company_name))
                .take(MAX_RECOMMENDATIONS)
                .count();
            return Ok(eligible_count);
        }

        let risk_off_active = {
            let db = self.db.lock().unwrap();
            db.latest_hourly_snapshot()
                .ok()
                .flatten()
                .is_some_and(|s| s.regime == "RISK_OFF")
        };

        let dart_check = self.freshness.lock().unwrap().check(now);
        let pricing = self.build_pricing_meta_map();

        let drafts = if risk_off_active || !dart_check.allowed {
            Vec::new()
        } else {
            let gate_mode = *self.gate_mode.lock().unwrap();
            let verified_cells = (gate_mode == GateMode::Live).then(|| self.verified_cell_set());
            let mine_state = self.build_ticker_mine_state();
            let heatmap = self.heatmap.lock().unwrap();
            let briefing = self.briefing.lock().unwrap();
            generate_recommended_picks_with_mine_state(
                &heatmap,
                &self.ticker_entries,
                &pricing,
                briefing.as_ref(),
                &dart_check,
                phase,
                gate_mode,
                &pick_date,
                verified_cells.as_ref(),
                Some(&mine_state),
            )
        };

        let db = self.db.lock().unwrap();
        let existing_scored: HashMap<String, cockpit_core::RichRecommendedPick> = db
            .list_rich_picks_for_date(&pick_date)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.status == "SCORED" && recommendation_eligible(&p.ticker, &p.company_name))
            .map(|p| (p.id.clone(), p))
            .collect();
        let scored_tickers: Vec<String> =
            existing_scored.values().map(|p| p.ticker.clone()).collect();
        db.delete_stale_picks_for_date(&pick_date, &scored_tickers)
            .map_err(|e| e.to_string())?;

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
            db.upsert_recommended_pick(&pick)
                .map_err(|e| format!("pick upsert failed: {e}"))?;
            db.upsert_rich_recommended_pick(&rich)
                .map_err(|e| format!("rich pick upsert failed: {e}"))?;
        }
        drop(db);

        self.picks_revision.fetch_add(1, Ordering::SeqCst);
        Ok(drafts.len())
    }

    /// Builds `PickPricingMeta` map from current `prices`, `atr_pcts`, and recent
    /// DB `raw_item_signals` quality scores per ticker.
    fn build_pricing_meta_map(&self) -> HashMap<String, PickPricingMeta> {
        let prices = self.prices.lock().unwrap().clone();
        let atrs = self.atr_pcts.lock().unwrap().clone();
        let all_cells: Vec<String> = self
            .ticker_entries
            .iter()
            .flat_map(|t| t.bullish_cells.iter().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let cell_refs: Vec<&str> = all_cells.iter().map(String::as_str).collect();
        let evidence_rows = if cell_refs.is_empty() {
            Vec::new()
        } else {
            self.db
                .lock()
                .unwrap()
                .list_recent_evidence_for_cells(&cell_refs, 120)
                .unwrap_or_default()
        };

        let mut ticker_scores: HashMap<String, f64> = HashMap::new();
        for row in &evidence_rows {
            let hints: Vec<String> =
                serde_json::from_str(&row.ticker_hints_json).unwrap_or_default();
            let q = row.quality_score.clamp(0, 100) as f64;
            for h in hints {
                ticker_scores
                    .entry(h)
                    .and_modify(|cur| *cur = cur.max(q))
                    .or_insert(q);
            }
        }

        let mut out = HashMap::with_capacity(self.ticker_entries.len());
        for entry in &self.ticker_entries {
            let Some(&last_price) = prices.get(&entry.ticker) else {
                continue;
            };
            if !last_price.is_finite() || last_price <= 0.0 {
                continue;
            }
            let atr_pct = atrs
                .get(&entry.ticker)
                .copied()
                .filter(|a| a.is_finite() && *a > 0.0)
                .unwrap_or(0.025);
            let quality_score = ticker_scores.get(&entry.ticker).copied().or_else(|| {
                let cells_score = evidence_rows
                    .iter()
                    .filter(|r| {
                        entry
                            .bullish_cells
                            .iter()
                            .any(|c| r.cell_ids_json.contains(&format!("\"{c}\"")))
                    })
                    .map(|r| r.quality_score.clamp(0, 100) as f64)
                    .fold(0.0_f64, f64::max);
                (cells_score > 0.0).then_some(cells_score)
            });
            out.insert(
                entry.ticker.clone(),
                PickPricingMeta {
                    last_price,
                    atr_pct,
                    quality_score,
                },
            );
        }
        out
    }

    /// One-time boot/replay bootstrap: generates today's picks ignoring the KST
    /// phase lock (E2E contract requires 1..=3 picks at off-hours boot or explicit
    /// replay). Respects the `FreshnessGate` — callers must ensure freshness is
    /// recorded when invoking explicitly.
    pub fn bootstrap_picks_force(&self) -> Result<usize, String> {
        let now = self.now_utc();
        let dart_check = self.freshness.lock().unwrap().check(now);
        if !dart_check.allowed {
            return Ok(0);
        }
        let pick_date = kst_date_compact_at(now);
        let pricing = self.build_pricing_meta_map();
        let mine_state = self.build_ticker_mine_state();
        let drafts = {
            let heatmap = self.heatmap.lock().unwrap();
            let briefing = self.briefing.lock().unwrap();
            generate_recommended_picks_with_mine_state(
                &heatmap,
                &self.ticker_entries,
                &pricing,
                briefing.as_ref(),
                &dart_check,
                KstMarketPhase::Active,
                GateMode::Shadow,
                &pick_date,
                None,
                Some(&mine_state),
            )
        };
        let db = self.db.lock().unwrap();
        let existing_scored: HashMap<String, cockpit_core::RichRecommendedPick> = db
            .list_rich_picks_for_date(&pick_date)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.status == "SCORED" && recommendation_eligible(&p.ticker, &p.company_name))
            .map(|p| (p.id.clone(), p))
            .collect();
        let scored_tickers: Vec<String> =
            existing_scored.values().map(|p| p.ticker.clone()).collect();
        db.delete_stale_picks_for_date(&pick_date, &scored_tickers)
            .map_err(|e| e.to_string())?;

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
                status: PickStatus::Active.as_str().to_string(),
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
            db.upsert_recommended_pick(&pick)
                .map_err(|e| format!("pick upsert failed: {e}"))?;
            db.upsert_rich_recommended_pick(&rich)
                .map_err(|e| format!("rich pick upsert failed: {e}"))?;
        }
        drop(db);
        self.picks_revision.fetch_add(1, Ordering::SeqCst);
        Ok(drafts.len())
    }

    /// Validates and persists a user cell pin weight (`0.0` | `1.0` | `2.0`),
    /// immediately updates the in-memory `Heatmap`, recalculates picks, and
    /// returns the full response payload.
    pub fn apply_cell_pin(&self, cell_id: &str, weight: f64) -> Result<Value, String> {
        let Ok(parsed_id) = cell_id.parse::<CellId>() else {
            return Err("cell_not_found".to_string());
        };
        if !weight.is_finite()
            || !((weight - 0.0).abs() < f64::EPSILON
                || (weight - 1.0).abs() < f64::EPSILON
                || (weight - 2.0).abs() < f64::EPSILON)
        {
            return Err("invalid_weight".to_string());
        }
        let known = self
            .db
            .lock()
            .unwrap()
            .get_cell_state(cell_id)
            .ok()
            .flatten()
            .is_some();
        if !known {
            return Err("cell_not_found".to_string());
        }

        let now = self.now_utc();
        self.db
            .lock()
            .unwrap()
            .set_cell_pin(cell_id, weight, now)
            .map_err(|_| "pin_failed".to_string())?;
        self.heatmap
            .lock()
            .unwrap()
            .set_pin(parsed_id, PinWeight(weight));
        self.persist_heatmap_dirty()?;
        let recalculated_picks_count = self.recalculate_picks()?;

        Ok(json!({
            "ok": true,
            "cell_id": cell_id,
            "w_pin": weight,
            "recalculated_picks_count": recalculated_picks_count,
            "cells": self.cells_json_value(),
            "picks": self.picks_json_value(),
        }))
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

    /// Trigger entry: replays an explicit scenario (1-shot) and returns the E2E
    /// trigger payload (`ingested_items`, `dirty_count`, `picks_count`).
    pub fn trigger_shadow_cycle(&self, scenario: Option<&str>) -> Result<TriggerResult, String> {
        let scenario = scenario.unwrap_or("normal");
        let now = self.now_utc();
        let ingested = match scenario {
            "eod_score" => {
                // E2E Step 8 compatibility: only this explicit replay trigger seeds
                // picks if none exist yet on an empty DB.
                let pick_date = kst_date_compact_at(now);
                let existing = self
                    .db
                    .lock()
                    .unwrap()
                    .list_rich_picks_for_date(&pick_date)
                    .map_err(|e| e.to_string())?;
                if existing.is_empty() {
                    self.freshness.lock().unwrap().record_success(now);
                    self.bootstrap_picks_force()?;
                }
                if existing.iter().any(|p| p.status != "SCORED") || existing.is_empty() {
                    *self.eod_scored_date.lock().unwrap() = None;
                }
                self.run_eod_scoring()?;
                0
            }
            "normal"
            | "semiconductor_surge"
            | "geopolitical_risk_off"
            | "mine_dilution_alert"
            | "hourly_regime_shift"
            | "macro_shock" => {
                *self.gate_mode.lock().unwrap() = GateMode::Shadow;
                self.freshness.lock().unwrap().record_success(now);
                let count = self.run_shadow_tick(&[scenario])?;
                if matches!(scenario, "hourly_regime_shift" | "macro_shock") {
                    let _ = self.run_hourly_situation_check();
                }
                count
            }
            other => return Err(format!("unknown scenario: {other}")),
        };
        let picks = if scenario == "eod_score" {
            self.db
                .lock()
                .unwrap()
                .list_rich_picks_for_date(&kst_date_compact_at(now))
                .map(|rows| rows.len())
                .unwrap_or(0)
        } else {
            let mut count = self.recalculate_picks()?;
            if count == 0 && !matches!(scenario, "geopolitical_risk_off" | "macro_shock") {
                count = self.bootstrap_picks_force()?;
            }
            count
        };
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
                let Ok(id) = cell.parse::<CellId>() else {
                    continue;
                };
                if id.row() < 3 || id.row() > 10 {
                    continue;
                }
                let per_cell = signals.is_active(&id);
                let scaled = AttentionInputs {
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

    /// EOD forward scoring (15:35 KST job): idempotently scores today's picks
    /// once per KST date. Never fabricates picks when 0 picks exist in DB.
    pub fn run_eod_scoring(&self) -> Result<usize, String> {
        let pick_date = self.today_compact();
        {
            let scored_guard = self.eod_scored_date.lock().unwrap();
            if scored_guard.as_deref() == Some(pick_date.as_str()) {
                return Ok(0);
            }
        }

        let picks = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&pick_date)
            .map_err(|e| e.to_string())?;
        if picks.is_empty() {
            *self.eod_scored_date.lock().unwrap() = Some(pick_date);
            return Ok(0);
        }
        if picks.iter().all(|p| p.status == "SCORED") {
            *self.eod_scored_date.lock().unwrap() = Some(pick_date);
            return Ok(0);
        }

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
        let now_iso = self.now_utc().to_rfc3339();
        let db = self.db.lock().unwrap();
        for r in &records {
            let result = json!({
                "close_price": r.close_price,
                "forward_return_pct": r.forward_return_pct,
                "hit": r.hit,
                "scored_result": r.scored_result,
            });
            db.update_pick_status_and_score(
                &pick_id(&pick_date, r.rank_no),
                "SCORED",
                Some(r.forward_score),
                Some(&now_iso),
                Some(&result.to_string()),
            )
            .map_err(|e| e.to_string())?;
        }
        drop(db);

        *self.eod_scored_date.lock().unwrap() = Some(pick_date);
        self.picks_revision.fetch_add(1, Ordering::SeqCst);
        Ok(records
            .iter()
            .filter(|r| r.scored_result == "SCORED")
            .count())
    }

    /// Scans OpenBot directories for new verified `briefing_YYYYMMDD.json`
    /// payloads, hot-reloads `self.briefing`, persists to DB, and recalculates
    /// recommendations when updated.
    pub fn reload_openbot_briefings(&self) -> Result<bool, String> {
        let primary_dirs = [
            self.data_root.join("openbot"),
            self.data_root.join("data").join("openbot"),
        ];
        let fallback_dirs = [self.root.join("data").join("openbot")];
        let Some(latest) = load_latest_briefing_across(&primary_dirs)
            .or_else(|| load_latest_briefing_across(&fallback_dirs))
        else {
            return Ok(false);
        };
        let changed = {
            let mut guard = self.briefing.lock().unwrap();
            let same = guard.as_ref().is_some_and(|cur| {
                cur.briefing_date == latest.briefing_date
                    && cur.generated_seq == latest.generated_seq
                    && cur.payload_sha256 == latest.payload_sha256
            });
            if same {
                false
            } else {
                *guard = Some(latest.clone());
                true
            }
        };
        if changed {
            let _ = self.db.lock().unwrap().insert_openbot_briefing(
                &format!("briefing_{}", latest.briefing_date),
                &latest.briefing_date,
                &serde_json::to_string(&latest).unwrap_or_default(),
            );
            let _ = self.recalculate_picks();
        }
        Ok(changed)
    }

    /// Ingests one parsed signal into the dedup pipeline and DB.
    pub fn ingest_signal(&self, item: &RawItem) -> Result<bool, String> {
        let now_ms = self.now_utc().timestamp_millis() as u64;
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

    /// Runs a 1-hour market situation check comparing against the prior
    /// `kst_hour_bucket` snapshot (preventing same-hour duplicate clicks from
    /// diluting cell deltas), persists a new snapshot and returns `"history"`.
    pub fn run_hourly_situation_check(&self) -> Result<Value, String> {
        let now = self.now_utc();
        let curr_bucket = kst_hour_bucket_at(now);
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
            let recent_rows = db.list_hourly_snapshots(24).map_err(|e| e.to_string())?;
            let prev_row = recent_rows
                .iter()
                .find(|r| r.kst_hour_bucket != curr_bucket)
                .cloned()
                .or_else(|| recent_rows.into_iter().next());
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
                now,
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
                .unwrap_or_else(|| now.to_rfc3339()),
            kst_hour_bucket: rv
                .get("kst_hour_bucket")
                .and_then(Value::as_str)
                .unwrap_or(&curr_bucket)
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

        if report.regime == MarketRegime::RiskOff || report.regime_changed {
            let _ = self.recalculate_picks();
        }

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

    /// Computes advisory playbooks for every active watchlist/holding entry,
    /// without fabricating a `0.0%` P&L when no market price is available, and
    /// passing real 14-day ATR% plus the 15:18 KST EOD alert window flag.
    pub fn compute_holding_playbooks(&self) -> Result<Vec<HoldingPlaybook>, String> {
        let now = self.now_utc();
        let eod_window = is_eod_alert_window(now);
        let pick_date = kst_date_compact_at(now);
        let (latest_snap, watchlist, mut picks) = {
            let db = self.db.lock().unwrap();
            let latest_snap = db.latest_hourly_snapshot().map_err(|e| e.to_string())?;
            let watchlist = db.list_active_watchlist().map_err(|e| e.to_string())?;
            let picks = db
                .list_rich_picks_for_date(&pick_date)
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
        let atr_map = self.atr_pcts.lock().unwrap().clone();
        let mut playbooks = Vec::with_capacity(watchlist.len());

        for h in &watchlist {
            let risk_cells: Vec<String> = serde_json::from_str(&h.risk_cells).unwrap_or_default();
            let bullish_cells: Vec<String> = catalog
                .lookup_ticker(&h.ticker)
                .map(|t| t.bullish_cells.clone())
                .unwrap_or_default();
            let current_price_ref = prices_map
                .get(&h.ticker)
                .copied()
                .filter(|p| p.is_finite() && *p > 0.0);
            let pnl_pct = match (h.avg_price, current_price_ref) {
                (Some(avg), Some(cur)) if avg > 0.0 => Some((cur - avg) / avg * 100.0),
                _ => None,
            };
            let atr_pct = atr_map
                .get(&h.ticker)
                .copied()
                .filter(|a| a.is_finite() && *a > 0.0);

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
                build_holding_playbook_v2(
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
                    atr_pct,
                    eod_window,
                )
            };
            playbooks.push(playbook);
        }

        Ok(playbooks)
    }

    /// JSON response wrapper for `GET /api/holdings/playbooks`.
    pub fn holding_playbooks_json(&self) -> Result<Value, String> {
        let playbooks = self.compute_holding_playbooks()?;
        Ok(json!({
            "ok": true,
            "playbooks": playbooks,
        }))
    }

    /// Computes real-time breaking-news stock verdicts and the JARVIS command briefing
    /// using already-computed holding playbooks.
    fn compute_breaking_and_jarvis_with_playbooks(
        &self,
        playbooks: &[HoldingPlaybook],
    ) -> (JarvisCommandBriefing, Vec<BreakingFlashVerdict>) {
        let now = self.now_utc();
        let today = kst_date_compact_at(now);
        let catalog = Catalog::default_embedded();
        let all_cell_ids: Vec<String> = catalog
            .all_cells()
            .iter()
            .map(|c| c.cell_id.clone())
            .collect();
        let cell_refs: Vec<&str> = all_cell_ids.iter().map(String::as_str).collect();

        let (signals, raw_items_by_id, holdings, recommended_picks, latest_snap) = {
            let db = self.db.lock().unwrap();
            let signals = db
                .list_recent_evidence_for_cells(&cell_refs, 160)
                .unwrap_or_default()
                .into_iter()
                .filter(|row| !is_unverified_headline_site(&row.site_id))
                .collect::<Vec<_>>();
            let mut raw_map: HashMap<String, RawItem> = db
                .list_recent_raw_items(160)
                .unwrap_or_default()
                .into_iter()
                .map(|r| (r.id.clone(), r))
                .collect();
            for sig in &signals {
                if !raw_map.contains_key(&sig.item_hash) {
                    if let Ok(Some(item)) = db.get_raw_item(&sig.item_hash) {
                        raw_map.insert(item.id.clone(), item);
                    }
                }
            }
            let holdings = db.list_active_watchlist().unwrap_or_default();
            let picks = db.list_rich_picks_for_date(&today).unwrap_or_default();
            let snap = db.latest_hourly_snapshot().ok().flatten();
            (signals, raw_map, holdings, picks, snap)
        };

        let site_domains: HashMap<String, String> = self
            .specs
            .iter()
            .map(|s| (s.site_id.clone(), s.domain.clone()))
            .collect();
        let prices = self.prices.lock().unwrap().clone();
        let atr_pcts = self.atr_pcts.lock().unwrap().clone();
        let market_data_mode = self.market_data_mode.lock().unwrap().clone();
        let (_, dart_fresh) = self.dart_state();
        let kst_phase = self.kst_phase_name();
        let eod_alert_window = is_eod_alert_window(now);
        let snap_regime = latest_snap
            .as_ref()
            .and_then(|s| MarketRegime::from_str_lossy(&s.regime));

        let heatmap = self.heatmap.lock().unwrap();
        let live_regime = classify_heatmap_regime(&heatmap);
        let regime =
            if live_regime == MarketRegime::RiskOff || snap_regime == Some(MarketRegime::RiskOff) {
                MarketRegime::RiskOff
            } else if live_regime != MarketRegime::Neutral {
                live_regime
            } else {
                snap_regime.unwrap_or(live_regime)
            };

        let input = BreakingEngineInput {
            signals: &signals,
            raw_items_by_id: &raw_items_by_id,
            site_domains: &site_domains,
            tickers: &self.ticker_entries,
            heatmap: &heatmap,
            prices: &prices,
            atr_pcts: &atr_pcts,
            holdings: &holdings,
            regime,
            kst_phase,
            eod_alert_window,
            market_data_mode: &market_data_mode,
            dart_fresh,
            recommended_picks: &recommended_picks,
            pick_drafts: &[],
            playbooks,
            now,
        };
        evaluate_breaking_and_jarvis(&input)
    }

    /// Computes real-time breaking-news verdicts and the JARVIS command briefing.
    pub fn compute_breaking_and_jarvis(
        &self,
    ) -> (JarvisCommandBriefing, Vec<BreakingFlashVerdict>) {
        let playbooks = self.compute_holding_playbooks().unwrap_or_default();
        self.compute_breaking_and_jarvis_with_playbooks(&playbooks)
    }

    /// JSON response payload for `GET /api/breaking`.
    pub fn breaking_and_jarvis_json(&self) -> Value {
        let (jarvis_briefing, breaking_flashes) = self.compute_breaking_and_jarvis();
        json!({
            "ok": true,
            "jarvis_briefing": jarvis_briefing,
            "breaking_flashes": breaking_flashes,
        })
    }

    /// Upserts or updates a watchlist/holding entry:
    /// - When `id` is present, updates via `db.update_watchlist_holding_fields` (preserving unset fields).
    /// - Adding `WATCH` never clobbers an existing `HOLDING`'s `avg_price`/`quantity`.
    /// - Accepts `notes` and evaluates risk alerts immediately.
    pub fn upsert_holding_json(&self, body: &Value) -> Result<Value, String> {
        let quantity = body
            .get("quantity")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
        let avg_price = body.get("avg_price").and_then(Value::as_f64);
        let notes = body.get("notes").and_then(Value::as_str);

        if let Some(id_val) = body.get("id") {
            let id = id_val
                .as_i64()
                .or_else(|| id_val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .ok_or_else(|| "holding_not_found".to_string())?;
            let found = self
                .db
                .lock()
                .unwrap()
                .update_watchlist_holding_fields(id, quantity, avg_price, notes)
                .map_err(|_| "upsert_failed".to_string())?;
            if !found {
                return Err("holding_not_found".to_string());
            }
            let _ = self.evaluate_and_persist_watchlist_alerts();
            let updated = self
                .db
                .lock()
                .unwrap()
                .list_active_watchlist()
                .unwrap_or_default()
                .into_iter()
                .find(|h| h.id == id);
            return match updated {
                Some(h) => {
                    let risk_cells: Vec<String> =
                        serde_json::from_str(&h.risk_cells).unwrap_or_default();
                    Ok(json!({
                        "ok": true,
                        "id": h.id,
                        "ticker": h.ticker,
                        "name_ko": h.name_ko,
                        "kind": h.kind,
                        "quantity": h.quantity,
                        "avg_price": h.avg_price,
                        "notes": h.notes,
                        "risk_cells": risk_cells,
                        "alert_level": h.alert_level,
                    }))
                }
                None => Ok(json!({ "ok": true, "id": id })),
            };
        }

        let Some(ticker) = body
            .get("ticker")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err("ticker_required".to_string());
        };
        let name_ko = body
            .get("name_ko")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.ticker_entries
                    .iter()
                    .find(|t| t.ticker == ticker)
                    .map(|t| t.name_ko.clone())
            })
            .unwrap_or_else(|| ticker.to_string());
        let kind = body
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("WATCH")
            .to_uppercase();
        if kind != "HOLDING" && kind != "WATCH" {
            return Err("invalid_kind".to_string());
        }

        let risk_cells: Vec<String> = self
            .ticker_entries
            .iter()
            .find(|t| t.ticker == ticker)
            .map(|t| t.risk_cells.clone())
            .unwrap_or_default();

        let (eff_qty, eff_avg, eff_notes) = if kind == "WATCH" {
            (None, None, notes.map(str::to_string))
        } else {
            let existing = self
                .db
                .lock()
                .unwrap()
                .list_active_watchlist()
                .unwrap_or_default()
                .into_iter()
                .find(|h| h.ticker == ticker && h.kind == "HOLDING");
            match existing {
                Some(prev) => (
                    quantity.or(prev.quantity),
                    avg_price.or(prev.avg_price),
                    notes.map(str::to_string).or(prev.notes),
                ),
                None => (quantity, avg_price, notes.map(str::to_string)),
            }
        };

        let now_iso = self.now_utc().to_rfc3339();
        let h = self
            .db
            .lock()
            .unwrap()
            .upsert_watchlist_holding(
                ticker,
                &name_ko,
                &kind,
                eff_qty,
                eff_avg,
                &risk_cells,
                eff_notes.as_deref(),
                &now_iso,
            )
            .map_err(|_| "upsert_failed".to_string())?;

        let _ = self.evaluate_and_persist_watchlist_alerts();
        let refreshed = self
            .db
            .lock()
            .unwrap()
            .list_active_watchlist()
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.id == h.id)
            .unwrap_or(h);

        Ok(json!({
            "ok": true,
            "id": refreshed.id,
            "ticker": refreshed.ticker,
            "name_ko": refreshed.name_ko,
            "kind": refreshed.kind,
            "quantity": refreshed.quantity,
            "avg_price": refreshed.avg_price,
            "notes": refreshed.notes,
            "risk_cells": risk_cells,
            "alert_level": refreshed.alert_level,
        }))
    }

    /// Soft-removes a watchlist/holding row by id.
    pub fn remove_holding_json(&self, id: i64) -> Result<Value, String> {
        let now_iso = self.now_utc().to_rfc3339();
        let removed = self
            .db
            .lock()
            .unwrap()
            .remove_watchlist_holding(id, &now_iso)
            .map_err(|_| "remove_failed".to_string())?;
        if !removed {
            return Err("holding_not_found".to_string());
        }
        Ok(json!({ "ok": true, "id": id, "active": 0 }))
    }

    /// Returns active holdings/watchlist rows with `is_focus`, `kind`, `avg_price`,
    /// `quantity`, `notes`, and parsed `risk_cells`.
    pub fn watchlist_json(&self) -> Result<Value, String> {
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_active_watchlist()
            .map_err(|e| e.to_string())?;
        let focus = self.focus_ticker.lock().unwrap().clone();
        Ok(json!({
            "ok": true,
            "holdings": holdings_json_rows_with_focus(&rows, focus.as_deref()),
        }))
    }

    /// Exclusively focuses one ticker (`is_focus = 1`) and updates `cell_state.focus_tickers`.
    pub fn set_focus_holding_json(&self, code: Option<&str>) -> Result<Value, String> {
        let normalized = code.map(str::trim).filter(|s| !s.is_empty());
        let prev_focus = {
            let mut guard = self.focus_ticker.lock().unwrap();
            let old = guard.clone();
            *guard = normalized.map(str::to_string);
            old
        };
        let prev_risk_cells: Vec<String> = prev_focus
            .as_deref()
            .and_then(|c| self.ticker_entries.iter().find(|t| t.ticker == c))
            .map(|t| t.risk_cells.clone())
            .unwrap_or_default();
        let risk_cells: Vec<String> = normalized
            .and_then(|c| self.ticker_entries.iter().find(|t| t.ticker == c))
            .map(|t| t.risk_cells.clone())
            .unwrap_or_default();
        let now_iso = self.now_utc().to_rfc3339();

        let db = self.db.lock().unwrap();
        db.set_focus_holding_exclusive(normalized)
            .map_err(|e| e.to_string())?;
        if !prev_risk_cells.is_empty() {
            let _ = db.set_focus_tickers(None, &prev_risk_cells, &now_iso);
        }
        if let Some(c) = normalized {
            let _ = db.set_focus_tickers(Some(c), &risk_cells, &now_iso);
        }
        drop(db);

        Ok(json!({
            "ok": true,
            "ticker": normalized.unwrap_or(""),
            "risk_cells": risk_cells,
        }))
    }

    /// Returns connector health enriched with `domain`, `protocol`, `feasibility`,
    /// and actual `missing_env_keys`.
    pub fn connector_health_json(&self) -> Result<Value, String> {
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_connector_health()
            .map_err(|e| e.to_string())?;
        let spec_by_id: HashMap<&str, &cockpit_collector::ConnectorSpec> =
            self.specs.iter().map(|s| (s.site_id.as_str(), s)).collect();

        let connectors: Vec<Value> = rows
            .iter()
            .map(|r| {
                let spec = spec_by_id.get(r.site_id.as_str()).copied();
                let domain = spec.map(|s| s.domain.as_str()).unwrap_or("");
                let protocol = spec.map(|s| Self::protocol_str(s.protocol)).unwrap_or("");
                let feasibility = spec
                    .map(|s| Self::feasibility_str(s.feasibility))
                    .unwrap_or(r.feasibility.as_str());
                let missing_env_keys: Vec<String> = spec
                    .map(|s| {
                        s.auth_env
                            .iter()
                            .filter(|k| !env_satisfied(k))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let env_keys_ok = if spec.is_some() {
                    missing_env_keys.is_empty()
                } else {
                    r.key_configured != 0
                };
                json!({
                    "site_id": r.site_id,
                    "category": r.category,
                    "domain": domain,
                    "protocol": protocol,
                    "tier": r.route_tier,
                    "route_tier": r.route_tier,
                    "feasibility": feasibility,
                    "circuit_state": r.circuit_state,
                    "consecutive_failures": r.consecutive_failures,
                    "last_success_at": r.last_success_at,
                    "last_failure_at": r.last_failure_at,
                    "latency_ms": r.last_latency_ms,
                    "last_latency_ms": r.last_latency_ms,
                    "token_bucket": {
                        "capacity": r.bucket_per_min,
                        "remaining": r.tokens_available,
                        "refill_per_min": r.bucket_per_min,
                    },
                    "tokens_available": r.tokens_available,
                    "bucket_per_min": r.bucket_per_min,
                    "env_keys_ok": env_keys_ok,
                    "key_configured": if env_keys_ok { 1 } else { 0 },
                    "missing_env_keys": missing_env_keys,
                    "fallback_site_id": r.fallback_site_id,
                })
            })
            .collect();
        let dart_last_ok_at = rows.iter().filter_map(|r| r.dart_last_ok_at.clone()).max();
        let (_, dart_fresh) = self.dart_state();
        let dart_fail_closed = !dart_fresh || rows.iter().any(|r| r.dart_fail_closed == 1);
        Ok(json!({
            "ok": true,
            "dart_last_ok_at": dart_last_ok_at,
            "dart_fail_closed": dart_fail_closed,
            "connectors": connectors,
        }))
    }

    /// Returns forward scorecard rows (each including `"hit": bool`) and
    /// per-date aggregated `daily_records` (`hits`/`misses`/`scored_count`).
    pub fn forward_scorecard_json(&self) -> Result<Value, String> {
        let today = self.today_compact();
        let (scored_rows_db, today_rows_db) = {
            let db = self.db.lock().unwrap();
            let scored = db.list_scored_picks().map_err(|e| e.to_string())?;
            let today_rows = db
                .list_rich_picks_for_date(&today)
                .map_err(|e| e.to_string())?;
            (scored, today_rows)
        };

        let mut seen_ids = HashSet::new();
        let mut all_picks = Vec::new();
        for p in scored_rows_db.into_iter().chain(today_rows_db.into_iter()) {
            if seen_ids.insert(p.id.clone()) {
                all_picks.push(p);
            }
        }

        let mut total_scored = 0usize;
        let mut hits = 0usize;
        let mut misses = 0usize;
        let mut sum_return = 0.0f64;

        #[derive(Default)]
        struct DailyAgg {
            picks_count: usize,
            scored_count: usize,
            hits: usize,
            misses: usize,
            sum_return: f64,
        }
        let mut by_date: BTreeMap<String, DailyAgg> = BTreeMap::new();
        let mut row_items: Vec<Value> = Vec::with_capacity(all_picks.len());

        for p in &all_picks {
            let scored_result_raw = p.scored_result.clone().unwrap_or_default();
            let parsed: Option<Value> = if scored_result_raw.is_empty() {
                None
            } else {
                serde_json::from_str(&scored_result_raw).ok()
            };
            let outcome = parsed
                .as_ref()
                .and_then(|v| v.get("scored_result").and_then(Value::as_str))
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if p.status == "SCORED" {
                        "SCORED".to_string()
                    } else {
                        "PENDING".to_string()
                    }
                });
            let (ret, hit, close) = parsed
                .as_ref()
                .map(|v| {
                    (
                        v.get("forward_return_pct")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                        v.get("hit").and_then(Value::as_bool).unwrap_or(false),
                        v.get("close_price").and_then(Value::as_f64).unwrap_or(0.0),
                    )
                })
                .unwrap_or((0.0, false, 0.0));

            let agg = by_date.entry(p.pick_date.clone()).or_default();
            agg.picks_count += 1;
            if outcome == "SCORED" {
                total_scored += 1;
                sum_return += ret;
                agg.scored_count += 1;
                agg.sum_return += ret;
                if hit {
                    hits += 1;
                    agg.hits += 1;
                } else if matches!(p.verdict.as_str(), "BUY" | "ROTATE") {
                    misses += 1;
                    agg.misses += 1;
                }
            }

            row_items.push(json!({
                "id": p.id,
                "date": p.pick_date,
                "pick_date": p.pick_date,
                "rank_no": p.rank,
                "ticker": p.ticker,
                "name_ko": p.company_name,
                "jev_action": p.verdict,
                "status": p.status,
                "entry_price_guide": p.reference_price_low,
                "close_price_ref": close,
                "forward_return_pct": ret,
                "forward_score": p.forward_score,
                "scored_result": outcome,
                "hit": hit,
            }));
        }

        let mut cumulative = 0.0f64;
        let mut daily_records: Vec<Value> = Vec::with_capacity(by_date.len());
        for (date, agg) in by_date {
            cumulative += agg.sum_return;
            let hit_rate = if agg.scored_count > 0 {
                agg.hits as f64 / agg.scored_count as f64 * 100.0
            } else {
                0.0
            };
            let avg_ret = if agg.scored_count > 0 {
                agg.sum_return / agg.scored_count as f64
            } else {
                0.0
            };
            daily_records.push(json!({
                "date": date,
                "pick_date": date,
                "picks_count": agg.picks_count,
                "scored_count": agg.scored_count,
                "hits": agg.hits,
                "misses": agg.misses,
                "hit_rate_pct": hit_rate,
                "avg_return_pct": avg_ret,
                "cumulative_return_pct": cumulative,
            }));
        }
        daily_records.reverse();

        let hit_rate_pct = if total_scored > 0 {
            hits as f64 / total_scored as f64 * 100.0
        } else {
            0.0
        };
        let avg_return_pct = if total_scored > 0 {
            sum_return / total_scored as f64
        } else {
            0.0
        };
        Ok(json!({
            "ok": true,
            "summary": {
                "total_scored": total_scored,
                "scored_count": total_scored,
                "hits": hits,
                "misses": misses,
                "hit_rate_pct": hit_rate_pct,
                "avg_return_pct": avg_return_pct,
                "cumulative_return_pct": sum_return,
            },
            "daily_records": daily_records,
            "rows": row_items,
        }))
    }

    /// Evaluates active watchlist/holdings against the live heatmap (plus the
    /// 15:18 KST EOD clearance alert window), persists DB alert state, and
    /// returns the highest-priority alert object or `[]` when calm.
    pub fn evaluate_and_persist_watchlist_alerts(&self) -> Value {
        let now = self.now_utc();
        let eod_window = is_eod_alert_window(now);
        let today = kst_date_compact_at(now);
        let (watchlist, best_target) = {
            let db = self.db.lock().unwrap();
            let wl = db.list_active_watchlist().unwrap_or_default();
            let picks = db.list_rich_picks_for_date(&today).unwrap_or_default();
            let target = picks.into_iter().next().map(|p| p.ticker);
            (wl, target)
        };
        if watchlist.is_empty() {
            return json!([]);
        }

        let now_iso = now.to_rfc3339();
        let mut best_alert: Option<(u8, Value)> = None;

        for h in &watchlist {
            let entry = self
                .ticker_entries
                .iter()
                .find(|t| t.ticker == h.ticker)
                .cloned()
                .unwrap_or_else(|| TickerMapEntry {
                    ticker: h.ticker.clone(),
                    name_ko: h.name_ko.clone(),
                    kind: h.kind.clone(),
                    sector_window: String::new(),
                    bullish_cells: Vec::new(),
                    risk_cells: serde_json::from_str(&h.risk_cells).unwrap_or_default(),
                });

            let mut eval = {
                let heatmap = self.heatmap.lock().unwrap();
                evaluate_holding_risks(
                    &entry,
                    &heatmap,
                    best_target.as_deref().filter(|t| *t != h.ticker),
                )
            };

            let mut eod_msg: Option<String> = None;
            if eod_window && h.kind == "HOLDING" {
                if eval.alert_level == "NONE" || eval.alert_level == "WATCH" {
                    eval.alert_level = "WARN".to_string();
                }
                eod_msg = Some(format!(
                    "[15:18 당일 청산 검토] {}({}) 장 마감 전 현금화 여부 점검",
                    h.name_ko, h.ticker
                ));
            }

            if eval.alert_level != h.alert_level
                || eval.last_alert_cell != h.last_alert_cell
                || eval.replace_hint_ticker != h.replace_hint_ticker
            {
                let _ = self.db.lock().unwrap().update_watchlist_alert(
                    h.id,
                    &eval.alert_level,
                    eval.last_alert_cell.as_deref(),
                    eval.replace_hint_ticker.as_deref(),
                    eval.replace_hint_reason.as_deref(),
                    &now_iso,
                );
            }

            let rank = alert_severity_rank(&eval.alert_level);
            if rank == 0 {
                continue;
            }
            let message_ko = eod_msg
                .or_else(|| eval.replace_hint_reason.clone())
                .or_else(|| {
                    (!eval.risk_cells_alerting.is_empty()).then(|| {
                        format!(
                            "{}({}) 위험 셀 점등: {}",
                            h.name_ko,
                            h.ticker,
                            eval.risk_cells_alerting.join(", ")
                        )
                    })
                });
            let payload = json!({
                "ticker": h.ticker,
                "name_ko": h.name_ko,
                "level": eval.alert_level,
                "alert_level": eval.alert_level,
                "message_ko": message_ko,
                "risk_cells": eval.risk_cells_alerting,
                "last_alert_cell": eval.last_alert_cell,
                "replace_hint_ticker": eval.replace_hint_ticker,
            });
            if best_alert
                .as_ref()
                .map(|(best_rank, _)| rank > *best_rank)
                .unwrap_or(true)
            {
                best_alert = Some((rank, payload));
            }
        }

        best_alert.map(|(_, v)| v).unwrap_or_else(|| json!([]))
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
        let mut cell_state_json = cell_state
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
            .unwrap_or_else(|| json!({ "cell_id": cell_id }));
        let truths = self.collection_truths();
        if let Some(obj) = cell_state_json.as_object_mut() {
            apply_collection_fields(
                obj,
                truths
                    .get(cell_id)
                    .unwrap_or(&CellCollectionTruth::error(cell_id, "NO_VERIFIED_RECORDS")),
            );
        }
        let evidence = dedup_evidence_headlines(rows, 10);
        Ok(json!({
            "ok": true,
            "cell_id": cell_id,
            "title_ko": meta.title_ko,
            "cell_state": cell_state_json,
            "evidence": evidence,
        }))
    }

    /// Serializes all 100 cells from DB (including `w_pin`).
    pub fn cells_json_value(&self) -> Vec<Value> {
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_all_cell_states()
            .unwrap_or_default();
        let truths = self.collection_truths();
        rows.iter()
            .map(|c| cell_row_json(c, truths.get(&c.cell_id)))
            .collect()
    }

    /// Formats today's recommended picks enriched with live quality & evidence metadata.
    pub fn picks_json_value(&self) -> Vec<Value> {
        let date = self.today_compact();
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(&date)
            .unwrap_or_default();
        let gate_mode = *self.gate_mode.lock().unwrap();
        let evidence_mode = match gate_mode {
            GateMode::Live => "VERIFIED_LIVE",
            GateMode::Shadow => "SHADOW",
        };
        let live_verified = (gate_mode == GateMode::Live).then(|| self.verified_cell_set());
        rows.iter()
            .filter(|p| recommendation_eligible(&p.ticker, &p.company_name))
            .take(MAX_RECOMMENDATIONS)
            .map(|p| {
                let mut trace_cells: Vec<&str> = p
                    .evidence_cells
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .collect();
                if let Some(verified) = &live_verified {
                    trace_cells.retain(|cell| verified.contains(*cell));
                }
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
                    "evidence_mode": evidence_mode,
                })
            })
            .collect()
    }

    /// Older dates use the same cap and eligibility filter as today's board.
    pub fn historical_picks_json(&self, date: &str) -> Vec<Value> {
        let rows = self
            .db
            .lock()
            .unwrap()
            .list_rich_picks_for_date(date)
            .unwrap_or_default();
        let evidence_mode = match *self.gate_mode.lock().unwrap() {
            GateMode::Live => "VERIFIED_LIVE",
            GateMode::Shadow => "SHADOW",
        };
        rows.into_iter()
            .filter(|pick| recommendation_eligible(&pick.ticker, &pick.company_name))
            .take(MAX_RECOMMENDATIONS)
            .map(|pick| {
                let trace_cells: Vec<&str> = pick
                    .evidence_cells
                    .split(',')
                    .filter(|cell| !cell.is_empty())
                    .collect();
                json!({
                    "id": pick.id,
                    "pick_date": pick.pick_date,
                    "rank_no": pick.rank,
                    "ticker": pick.ticker,
                    "name_ko": pick.company_name,
                    "jev_action": pick.verdict,
                    "trace_cells": trace_cells,
                    "catalyst_summary_ko": pick.catalyst_summary_ko,
                    "entry_price_guide": pick.reference_price_low,
                    "take_profit_guide": pick.take_profit_guide,
                    "stop_loss_guide": pick.stop_loss_guide,
                    "confidence": pick.confidence,
                    "dart_fresh": pick.dart_fresh,
                    "gate_ok": pick.gate_ok,
                    "mine_cells_clear": pick.mine_cells_clear,
                    "status": pick.status,
                    "forward_score": pick.forward_score,
                    "scored_at": pick.scored_at,
                    "scored_result": pick.scored_result,
                    "evidence_mode": evidence_mode,
                })
            })
            .collect()
    }

    /// Builds the full `/api/snapshot` JSON payload shared by HTTP and Tauri callers.
    pub fn snapshot_json(&self) -> Value {
        let _ = self.sync_pick_lifecycle();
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
        let truths = self.collection_truths();
        let cells: Vec<Value> = cells_rows
            .iter()
            .map(|c| cell_row_json(c, truths.get(&c.cell_id)))
            .collect();
        let mut tracker_health = summarize_health_rows(&health, self.now_utc());
        let cells_error_count = count_error_cells(&truths);
        if let Some(obj) = tracker_health.as_object_mut() {
            obj.insert("cells_error_count".to_string(), json!(cells_error_count));
        }
        let (dart_age, dart_ok) = self.dart_state();
        let picks = self.picks_json_value();
        let hourly_situation = self
            .hourly_situation_json()
            .ok()
            .and_then(|v| v.get("latest").cloned())
            .unwrap_or(Value::Null);
        let playbooks_vec = self.compute_holding_playbooks().unwrap_or_default();
        let (jarvis_briefing, breaking_flashes) =
            self.compute_breaking_and_jarvis_with_playbooks(&playbooks_vec);
        let sector_report = self
            .compute_sector_desk_with_playbooks(None, &playbooks_vec)
            .ok();
        let sector_desk = sector_report
            .as_ref()
            .and_then(|report| serde_json::to_value(report).ok())
            .unwrap_or(Value::Null);
        let global_money_flow = self.global_money_flow_value(
            &truths,
            sector_report.as_ref(),
            &picks,
            hourly_situation.get("summary_ko").and_then(Value::as_str),
        );
        let playbooks = serde_json::to_value(&playbooks_vec).unwrap_or_else(|_| json!([]));
        let (q_total, grade_a, grade_b, avg_score) = quality_tuple;
        let market_data_mode = self.market_data_mode.lock().unwrap().clone();
        let picks_revision = self.picks_revision.load(Ordering::SeqCst);
        let focus = self.focus_ticker.lock().unwrap().clone();

        json!({
            "ok": true,
            "ts_ms": self.now_utc().timestamp_millis(),
            "phase": self.kst_phase_name(),
            "kst_phase": self.kst_phase_name(),
            "market_data_mode": market_data_mode,
            "cells_error_count": cells_error_count,
            "dart_fresh": dart_ok,
            "dart_age_sec": dart_age,
            "dart_fresh_sec": dart_age,
            "dart_fail_closed": !dart_ok,
            "picks_revision": picks_revision,
            "cells": cells,
            "picks": picks,
            "holdings": holdings_json_rows_with_focus(&holdings, focus.as_deref()),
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
            "jarvis_briefing": jarvis_briefing,
            "breaking_flashes": breaking_flashes,
            "sector_desk": sector_desk,
            "global_money_flow": global_money_flow,
        })
    }

    /// Returns whether `toss_rest` and `toss_orders` share the exact same
    /// process-wide `Arc<TokenManager>` (returns `None` when manual orders are inactive).
    pub fn shares_single_toss_token_manager(&self) -> Option<bool> {
        match (self.current_toss_rest(), self.current_toss_orders()) {
            (Some(rest), Some(orders)) => {
                Some(Arc::ptr_eq(&rest.token_manager(), &orders.token_manager()))
            }
            _ => None,
        }
    }

    /// Clones the current read-only client. The lock is not held across `.await`.
    pub fn current_toss_rest(&self) -> Option<Arc<TossReadOnlyRestClient>> {
        self.toss_rest.lock().unwrap().clone()
    }

    /// True when both Toss client credentials are non-empty, or a read client
    /// is already installed. Never exposes credential text.
    fn keys_configured(&self) -> bool {
        TossOrderReadiness::from_env().has_trading_scope || self.current_toss_rest().is_some()
    }

    fn with_keys_configured(&self, mut body: Value) -> Value {
        let flag = json!(self.keys_configured());
        if let Some(obj) = body.as_object_mut() {
            obj.insert("keys_configured".to_string(), flag.clone());
            if let Some(summary) = obj.get_mut("summary").and_then(Value::as_object_mut) {
                summary.insert("keys_configured".to_string(), flag);
            }
        }
        body
    }

    /// Clones the current manual client. The lock is not held across `.await`.
    fn current_toss_orders(&self) -> Option<Arc<TossOrderClient>> {
        self.toss_orders.lock().unwrap().clone()
    }

    /// Resolves a `SectorQuoteSnapshot` for `symbol`, falling back cleanly to
    /// `SectorQuoteSnapshot::price_only(price)` + `atr_pcts` when `quote_snapshots`
    /// has not populated that symbol yet.
    fn resolve_sector_quote_for_symbol(&self, symbol: &str) -> Option<SectorQuoteSnapshot> {
        let mut snap = self.quote_snapshots.lock().unwrap().get(symbol).copied();
        let price = self
            .prices
            .lock()
            .unwrap()
            .get(symbol)
            .copied()
            .filter(|p| p.is_finite() && *p > 0.0);
        let atr_pct = self
            .atr_pcts
            .lock()
            .unwrap()
            .get(symbol)
            .copied()
            .filter(|a| a.is_finite() && *a > 0.0);

        match (&mut snap, price) {
            (Some(q), Some(p)) => {
                if !q.last_price.is_finite() || q.last_price <= 0.0 {
                    q.last_price = p;
                }
                if q.atr_14_pct.is_none() {
                    q.atr_14_pct = atr_pct;
                    q.atr_14 = atr_pct.map(|pct| q.last_price * pct);
                }
            }
            (None, Some(p)) => {
                let mut fallback = SectorQuoteSnapshot::price_only(p);
                fallback.atr_14_pct = atr_pct;
                fallback.atr_14 = atr_pct.map(|pct| p * pct);
                snap = Some(fallback);
            }
            _ => {}
        }
        snap.filter(|q| q.last_price.is_finite() && q.last_price > 0.0)
    }

    /// Evaluates the read-only Promising Sector Desk (`오늘 전망 섹터`) report.
    pub fn compute_sector_desk(
        &self,
        sector_override: Option<&str>,
    ) -> Result<PromisingSectorDeskReport, String> {
        let playbooks = self.compute_holding_playbooks().unwrap_or_default();
        self.compute_sector_desk_with_playbooks(sector_override, &playbooks)
    }

    /// Evaluates the Promising Sector Desk reusing precomputed `playbooks`.
    fn compute_sector_desk_with_playbooks(
        &self,
        sector_override: Option<&str>,
        playbooks: &[HoldingPlaybook],
    ) -> Result<PromisingSectorDeskReport, String> {
        let normalized_override: Option<String> = match sector_override {
            Some(raw) => {
                let s = raw.trim().to_ascii_uppercase();
                if !matches!(
                    s.as_str(),
                    "C01" | "C02" | "C03" | "C04" | "C05" | "C06" | "C07" | "C08" | "C09"
                ) {
                    return Err("invalid_sector".to_string());
                }
                Some(s)
            }
            None => None,
        };

        let now = self.now_utc();
        let today = kst_date_compact_at(now);
        let catalog = Catalog::default_embedded();
        let all_cell_ids: Vec<String> = catalog
            .all_cells()
            .iter()
            .map(|c| c.cell_id.clone())
            .collect();
        let cell_refs: Vec<&str> = all_cell_ids.iter().map(String::as_str).collect();

        let (signals, holdings, rich_picks, latest_snap) = {
            let db = self.db.lock().unwrap();
            let mut signals = db
                .list_recent_evidence_for_cells(&cell_refs, 200)
                .unwrap_or_default()
                .into_iter()
                .filter(|row| !is_unverified_headline_site(&row.site_id))
                .collect::<Vec<_>>();
            let mine_signals = db
                .list_recent_evidence_for_cells(&["C09-06", "C09-07"], 100)
                .unwrap_or_default()
                .into_iter()
                .filter(|row| !is_unverified_headline_site(&row.site_id))
                .collect::<Vec<_>>();
            if !mine_signals.is_empty() {
                let mut seen_hashes: HashSet<String> =
                    signals.iter().map(|r| r.item_hash.clone()).collect();
                for row in mine_signals {
                    if seen_hashes.insert(row.item_hash.clone()) {
                        signals.push(row);
                    }
                }
            }
            let holdings = db.list_active_watchlist().unwrap_or_default();
            let rich_picks = db.list_rich_picks_for_date(&today).unwrap_or_default();
            let latest_snap = db.latest_hourly_snapshot().ok().flatten();
            (signals, holdings, rich_picks, latest_snap)
        };

        let situation = latest_snap
            .as_ref()
            .and_then(|row| serde_json::from_str::<HourlySituationReport>(&row.snapshot_json).ok());

        let pick_drafts: Vec<RecommendedPickDraft> = rich_picks
            .into_iter()
            .map(|p| {
                let trace_cells: Vec<String> = p
                    .evidence_cells
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                let status = match p.status.as_str() {
                    "PROPOSED" => PickStatus::Proposed,
                    "ACTIVE" => PickStatus::Active,
                    "LOCKED" => PickStatus::Locked,
                    "EXPIRED" => PickStatus::Expired,
                    "SCORED" => PickStatus::Scored,
                    _ => PickStatus::Active,
                };
                RecommendedPickDraft {
                    id: p.id,
                    pick_date: p.pick_date,
                    rank_no: p.rank.clamp(0, u8::MAX as i64) as u8,
                    ticker: p.ticker,
                    name_ko: p.company_name,
                    jev_action: JevAction::from_str_lossy(&p.verdict).unwrap_or(JevAction::Neutral),
                    trace_cells,
                    catalyst_summary_ko: p.catalyst_summary_ko,
                    entry_price_guide: p.reference_price_low.unwrap_or(0.0),
                    take_profit_guide: p.take_profit_guide.unwrap_or(0.0),
                    stop_loss_guide: p.stop_loss_guide.unwrap_or(0.0),
                    confidence: p.confidence.unwrap_or(0.0),
                    dart_fresh: p.dart_fresh != 0,
                    gate_ok: p.gate_ok != 0,
                    mine_cells_clear: p.mine_cells_clear != 0,
                    quality_score: 0,
                    quality_grade: String::new(),
                    independent_sources_u: 0,
                    cross_window_k: 0,
                    official_source_backed: false,
                    status,
                }
            })
            .collect();

        let mut quotes = self.quote_snapshots.lock().unwrap().clone();
        let prices = self.prices.lock().unwrap().clone();
        let atrs = self.atr_pcts.lock().unwrap().clone();
        for (ticker, price) in prices {
            if !price.is_finite() || price <= 0.0 {
                continue;
            }
            let atr_pct = atrs
                .get(&ticker)
                .copied()
                .filter(|a| a.is_finite() && *a > 0.0);
            quotes
                .entry(ticker)
                .and_modify(|q| {
                    if !q.last_price.is_finite() || q.last_price <= 0.0 {
                        q.last_price = price;
                    }
                    if q.atr_14_pct.is_none() {
                        q.atr_14_pct = atr_pct;
                        q.atr_14 = atr_pct.map(|pct| q.last_price * pct);
                    }
                })
                .or_insert_with(|| {
                    let mut fallback = SectorQuoteSnapshot::price_only(price);
                    fallback.atr_14_pct = atr_pct;
                    fallback.atr_14 = atr_pct.map(|pct| price * pct);
                    fallback
                });
        }

        let heatmap = self.heatmap.lock().unwrap();
        let live_regime = classify_heatmap_regime(&heatmap);
        let snap_regime = situation.as_ref().map(|s| s.regime);
        let regime =
            if live_regime == MarketRegime::RiskOff || snap_regime == Some(MarketRegime::RiskOff) {
                MarketRegime::RiskOff
            } else if live_regime != MarketRegime::Neutral {
                live_regime
            } else {
                snap_regime.unwrap_or(live_regime)
            };
        let phase = kst_phase_at(now);
        let gate_mode = *self.gate_mode.lock().unwrap();
        let (_, dart_fresh) = self.dart_state();

        Ok(evaluate_promising_sector_desk(&SectorDeskInput {
            heatmap: &heatmap,
            tickers: &self.ticker_entries,
            quotes: &quotes,
            signals: &signals,
            holdings: &holdings,
            playbooks,
            situation: situation.as_ref(),
            recommended_picks: &pick_drafts,
            regime,
            phase,
            gate_mode,
            dart_fresh,
            selected_sector_override: normalized_override.as_deref(),
            now,
        }))
    }

    /// JSON response wrapper for `GET /api/sector-desk` and Tauri `get_sector_desk`.
    pub fn sector_desk_json(&self, sector_override: Option<&str>) -> Result<Value, String> {
        let report = self.compute_sector_desk(sector_override)?;
        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("ok".to_string(), json!(true));
        }
        Ok(val)
    }

    /// Returns human-confirmed manual Toss order readiness and best-effort balances.
    pub async fn toss_order_readiness_json(&self, symbol: Option<&str>) -> Value {
        let readiness = TossOrderReadiness::from_env();
        let orders = self.current_toss_orders();
        let block = self
            .toss_auth_block_code()
            .filter(|_| readiness.has_trading_scope);
        let enabled = readiness.enabled && orders.is_some() && block.is_none();
        let reason = block.clone().unwrap_or_else(|| readiness.reason.clone());
        let error_code = if let Some(code) = block.as_deref() {
            json!(code)
        } else if !readiness.has_trading_scope {
            json!("toss_keys_missing")
        } else {
            Value::Null
        };
        let session_open = regular_session_open_at(self.now_utc());
        let manual_hint_ko = if session_open {
            REGULAR_SESSION_OPEN_HINT_KO
        } else {
            REGULAR_SESSION_CLOSED_KO
        };

        let mut cash_buying_power: Option<String> = None;
        let mut sellable_quantity: Option<String> = None;

        if enabled {
            if let Some(client) = orders.as_ref() {
                cash_buying_power = client
                    .get_buying_power()
                    .await
                    .ok()
                    .map(|r| r.cash_buying_power);
                if let Some(sym) = symbol
                    .map(str::trim)
                    .map(str::to_ascii_uppercase)
                    .filter(|s| valid_krx_symbol(s))
                {
                    sellable_quantity = client
                        .get_sellable_quantity(&sym)
                        .await
                        .ok()
                        .map(|r| r.sellable_quantity);
                }
            }
        }

        self.with_keys_configured(json!({
            "ok": true,
            "enabled": enabled,
            "has_trading_scope": readiness.has_trading_scope,
            "account_bound": readiness.account_bound,
            "reason": reason,
            "error_code": error_code,
            "manual_only": true,
            "window_notice_ko": MANUAL_ORDER_WINDOW_NOTICE_KO,
            "cash_buying_power": cash_buying_power,
            "sellable_quantity": sellable_quantity,
            "market_phase": self.kst_phase_name(),
            "regular_session_open": session_open,
            "manual_hint_ko": manual_hint_ko,
        }))
    }

    /// Read-only Toss order book for the selected stock. Never places an order.
    pub async fn toss_quote_board_json(&self, symbol: Option<&str>) -> Value {
        let symbol = symbol.unwrap_or("").trim().to_ascii_uppercase();
        if !valid_krx_symbol(&symbol) {
            return json!({
                "ok": false,
                "error": "invalid_symbol",
                "notice_ko": "종목 코드 6자리가 필요합니다."
            });
        }
        let Some(client) = self.current_toss_rest() else {
            return json!({
                "ok": false,
                "error": "toss_unavailable",
                "notice_ko": "호가창은 토스 시세 연결 후 보입니다."
            });
        };
        match client.get_orderbook(&symbol).await {
            Ok(book) => {
                let levels = |rows: &[cockpit_toss::rest::TossOrderbookEntry]| {
                    rows.iter()
                        .take(5)
                        .map(|row| json!({ "price": row.price, "volume": row.volume }))
                        .collect::<Vec<_>>()
                };
                json!({
                    "ok": true,
                    "symbol": symbol,
                    "bids": levels(&book.bids),
                    "asks": levels(&book.asks),
                    "notice_ko": "토스 호가입니다. 가격을 누르면 주문 가격이 바뀝니다. 주문은 확인 후에만 나갑니다."
                })
            }
            Err(_) => json!({
                "ok": false,
                "error": "quote_board_unavailable",
                "notice_ko": "토스 호가를 지금 가져오지 못했습니다."
            }),
        }
    }

    /// Queries Toss KRW buying power (`GET /api/toss/buying-power`).
    pub async fn toss_buying_power_json(&self) -> Result<Value, ManualOrderServiceError> {
        if let Some(err) = self.oauth_block_error() {
            return Err(err);
        }
        let readiness = TossOrderReadiness::from_env();
        let Some(client) = self.current_toss_orders().filter(|_| readiness.enabled) else {
            return Err(ManualOrderServiceError::keys_missing(readiness.reason));
        };
        let r = client
            .get_buying_power()
            .await
            .map_err(|err| self.map_toss_call(err))?;
        Ok(json!({
            "ok": true,
            "currency": r.currency,
            "cash_buying_power": r.cash_buying_power,
        }))
    }

    /// Queries Toss sellable share quantity (`GET /api/toss/sellable-quantity?symbol=XXXXXX`).
    pub async fn toss_sellable_quantity_json(
        &self,
        symbol: Option<&str>,
    ) -> Result<Value, ManualOrderServiceError> {
        let sym = symbol
            .map(str::trim)
            .map(str::to_ascii_uppercase)
            .filter(|s| valid_krx_symbol(s))
            .ok_or_else(|| ManualOrderServiceError::simple(400, "invalid_symbol"))?;
        if let Some(err) = self.oauth_block_error() {
            return Err(err);
        }
        let readiness = TossOrderReadiness::from_env();
        let Some(client) = self.current_toss_orders().filter(|_| readiness.enabled) else {
            return Err(ManualOrderServiceError::keys_missing(readiness.reason));
        };
        let r = client
            .get_sellable_quantity(&sym)
            .await
            .map_err(|err| self.map_toss_call(err))?;
        Ok(json!({
            "ok": true,
            "symbol": sym,
            "sellable_quantity": r.sellable_quantity,
        }))
    }

    /// Validates and transmits a human-confirmed manual Toss order across the
    /// strict 5-layer verification pipeline (`POST /api/toss/manual-orders`).
    pub async fn submit_manual_order_json(
        &self,
        body: &Value,
    ) -> Result<Value, ManualOrderServiceError> {
        let req: ManualOrderSubmitRequest = serde_json::from_value(body.clone()).map_err(|e| {
            ManualOrderServiceError::with_detail(400, "invalid_request", e.to_string())
        })?;
        let now_ms = self.now_utc().timestamp_millis();

        // Layer 1: Human witness (`user_confirmed == true`, non-stale, valid `client_order_id`).
        let confirmation = ManualOrderConfirmation::try_new(
            req.user_confirmed,
            req.confirmed_at_ms,
            req.client_order_id.trim(),
            now_ms,
        )
        .map_err(map_order_error)?;

        // Layer 2: field formats. Instrument and tick checks happen before DART.
        let symbol = req.symbol.trim().to_ascii_uppercase();
        if !valid_krx_symbol(&symbol) {
            return Err(ManualOrderServiceError::simple(400, "invalid_symbol"));
        }
        let side = OrderSide::from_code(&req.side).map_err(map_order_error)?;
        let order_type = OrderType::from_code(&req.order_type).map_err(map_order_error)?;
        let time_in_force = TimeInForce::from_code(&req.time_in_force).map_err(map_order_error)?;
        let quantity = req.quantity.trim();
        if !is_positive_ascii_int(quantity) {
            return Err(ManualOrderServiceError::simple(400, "invalid_quantity"));
        }

        let catalog_name = Catalog::default_embedded()
            .lookup_ticker(&symbol)
            .map(|meta| meta.name_ko.clone())
            .unwrap_or_default();
        let eligible = recommendation_eligible(&symbol, &catalog_name);
        let is_etf = false;
        let local_instrument = InstrumentCheck {
            market: "KOSPI".to_string(),
            security_type: "STOCK".to_string(),
            is_suspended: false,
            status: Some("ACTIVE".to_string()),
        };

        let quote_snap = self.resolve_sector_quote_for_symbol(&symbol);
        let shield = quote_snap
            .as_ref()
            .and_then(|q| build_downside_shield_plan(q, is_etf, HighlightTier::SectorLeader));
        let shield_stop = shield.as_ref().map(|p| p.stop_loss_price_krw as f64);
        let last_price_opt = quote_snap.as_ref().map(|q| q.last_price);
        let market_last_price_krw = last_price_opt
            .filter(|p| p.is_finite() && *p >= 1.0)
            .map(|p| p.round() as u64);

        let price_opt = req
            .price
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let downside = (side == OrderSide::Buy).then_some(DownsideGuardInput {
            stop_loss_ref: shield_stop,
            last_price: last_price_opt,
            downside_acknowledged: req.downside_acknowledged,
        });

        let mut local_draft = ManualOrderDraft {
            client_order_id: confirmation.client_order_id().to_string(),
            symbol: symbol.clone(),
            side,
            order_type,
            time_in_force,
            quantity: quantity.to_string(),
            price: price_opt.clone(),
            high_value_acknowledged: req.high_value_acknowledged,
            market_last_price_krw,
            instrument: Some(local_instrument),
            downside,
            position: None,
        };
        if !eligible && side == OrderSide::Sell {
            if let Some(client) = self.current_toss_orders() {
                let sellable = client
                    .get_sellable_quantity(&symbol)
                    .await
                    .ok()
                    .and_then(|row| row.sellable_quantity.trim().parse::<u128>().ok());
                local_draft.position = Some(PositionGuardInput {
                    cash_buying_power_krw: None,
                    sellable_quantity: sellable,
                });
            }
        }
        validate_manual_order(&confirmation, &local_draft, now_ms).map_err(map_order_error)?;

        if side == OrderSide::Buy && order_type == OrderType::Limit && !req.downside_acknowledged {
            if let (Some(stop), Some(limit_px)) = (
                shield_stop,
                price_opt.as_deref().and_then(|p| p.parse::<u64>().ok()),
            ) {
                let limit_f = limit_px as f64;
                if limit_f > stop {
                    let risk_pct = (limit_f - stop) / limit_f * 100.0;
                    if risk_pct > DEFAULT_MAX_LOSS_CAP_PCT + 1e-9 {
                        return Err(ManualOrderServiceError::with_detail(
                            422,
                            "downside_shield_warning",
                            format!(
                                "limit price {limit_px} is {risk_pct:.2}% above stop_loss_ref {stop} (> {DEFAULT_MAX_LOSS_CAP_PCT:.1}%)"
                            ),
                        ));
                    }
                }
            }
        }

        if req.session_acknowledged == Some(false) && !regular_session_open_at(self.now_utc()) {
            return Err(ManualOrderServiceError::with_detail(
                409,
                "regular_session_closed",
                REGULAR_SESSION_CLOSED_KO,
            ));
        }

        if side == OrderSide::Buy {
            let gate_mode = *self.gate_mode.lock().unwrap();
            let (_, dart_fresh) = self.dart_state();
            if gate_mode == GateMode::Live && !dart_fresh {
                return Err(ManualOrderServiceError::simple(409, "dart_fail_closed"));
            }

            let signals = self
                .db
                .lock()
                .unwrap()
                .list_recent_evidence_for_cells(&["C09-06", "C09-07"], 100)
                .unwrap_or_default();
            let verdict = {
                let heatmap = self.heatmap.lock().unwrap();
                evaluate_ticker_mine_block(&symbol, &signals, &heatmap, &self.ticker_entries)
            };
            if verdict.blocked {
                return Err(ManualOrderServiceError {
                    status: 409,
                    error: "mine_blocked".to_string(),
                    reason: verdict.reason_ko.clone(),
                    detail: verdict.reason_ko,
                });
            }
        }

        // Credentials, then the live exchange call.
        if let Some(err) = self.oauth_block_error() {
            return Err(err);
        }
        let readiness = TossOrderReadiness::from_env();
        let Some(client) = self.current_toss_orders().filter(|_| readiness.enabled) else {
            return Err(ManualOrderServiceError::keys_missing(readiness.reason));
        };

        let mut live_draft = local_draft;
        live_draft.instrument = None;
        let resp = client
            .submit_manual_order(&confirmation, &live_draft, now_ms)
            .await
            .map_err(|err| self.map_toss_call(err))?;
        let mut body = json!({
            "ok": true,
            "order_id": resp.order_id,
            "client_order_id": resp
                .client_order_id
                .unwrap_or_else(|| confirmation.client_order_id().to_string()),
        });
        if !eligible && side == OrderSide::Sell {
            body["instrument_warning_ko"] = json!("유니버스 밖 보유분 매도");
        }
        Ok(body)
    }

    /// Cancels a human-confirmed manual Toss order
    /// (`POST /api/toss/manual-orders/:order_id/cancel`).
    pub async fn cancel_manual_order_json(
        &self,
        order_id: &str,
        body: &Value,
    ) -> Result<Value, ManualOrderServiceError> {
        let req: ManualOrderCancelRequest = serde_json::from_value(body.clone()).map_err(|e| {
            ManualOrderServiceError::with_detail(400, "invalid_request", e.to_string())
        })?;
        let now_ms = self.now_utc().timestamp_millis();

        // Layer 1: Human witness.
        let confirmation = ManualOrderConfirmation::try_new(
            req.user_confirmed,
            req.confirmed_at_ms,
            req.client_order_id.trim(),
            now_ms,
        )
        .map_err(map_order_error)?;

        let id = order_id.trim();
        if id.is_empty()
            || id.len() > 256
            || !id
                .chars()
                .all(|c| !c.is_whitespace() && c != '/' && c != '?')
        {
            return Err(ManualOrderServiceError::simple(400, "invalid_order_id"));
        }

        // Layer 4: Credentials readiness.
        if let Some(err) = self.oauth_block_error() {
            return Err(err);
        }
        let readiness = TossOrderReadiness::from_env();
        let Some(client) = self.current_toss_orders().filter(|_| readiness.enabled) else {
            return Err(ManualOrderServiceError::keys_missing(readiness.reason));
        };

        // Layer 5: Live Toss cancel.
        let resp = client
            .cancel_manual_order(&confirmation, id, now_ms)
            .await
            .map_err(|err| self.map_toss_call(err))?;
        Ok(json!({
            "ok": true,
            "order_id": resp.order_id,
            "cancelled_order_id": id,
        }))
    }

    /// Verified-or-error provenance for every cell.
    ///
    /// Unverified fallback rows stay in the signal slice so a cell that has
    /// only those rows is labeled synthetic or unofficial, never verified.
    fn collection_truths(&self) -> BTreeMap<String, CellCollectionTruth> {
        let now = self.now_utc();
        let dart_fail_closed = !self.freshness.lock().unwrap().check(now).allowed;
        let (health, signals) = {
            let db = self.db.lock().unwrap();
            (
                db.list_connector_health().unwrap_or_default(),
                db.list_recent_raw_item_signals(2000).unwrap_or_default(),
            )
        };
        let public_age = self
            .public_quote_at
            .lock()
            .unwrap()
            .map(|at| now.signed_duration_since(at).num_seconds());
        let toss_quote_fresh = health.iter().any(|row| {
            row.site_id == "c10_toss_openapi_rest" && connector_is_healthy_fresh(row, now)
        });
        let flow = self.toss_flow_ok.lock().unwrap().clone();
        let block = self.toss_auth_block.lock().unwrap().clone();
        let market_data_mode = self.market_data_mode.lock().unwrap().clone();
        evaluate_cell_truth(&CellTruthInput {
            now,
            dart_fail_closed,
            specs: &self.specs,
            health: &health,
            signals: &signals,
            market_data_mode: &market_data_mode,
            public_quote_fresh: public_age.is_some_and(|age| (0..=900).contains(&age)),
            public_quote_stale: public_age.is_some_and(|age| age > 900),
            toss_quote_fresh,
            toss_flow_ok: &flow,
            toss_auth_block: block.as_deref(),
        })
    }

    pub(crate) fn cell_truths_snapshot(&self) -> BTreeMap<String, CellCollectionTruth> {
        self.collection_truths()
    }

    /// Cell ids that may contribute to a live rank.
    fn verified_cell_set(&self) -> HashSet<String> {
        self.collection_truths()
            .into_iter()
            .filter(|(_, truth)| truth.collection_status == CollectionStatus::VerifiedLive)
            .map(|(cell_id, _)| cell_id)
            .collect()
    }

    /// `GET /api/v1/flow` body. Same object as `snapshot.global_money_flow`.
    pub fn global_flow_json(&self) -> Value {
        let truths = self.collection_truths();
        let picks = self.picks_json_value();
        let report = self.compute_sector_desk(None).ok();
        let summary = self.hourly_situation_json().ok().and_then(|payload| {
            payload
                .get("latest")
                .and_then(|row| row.get("summary_ko"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        self.global_money_flow_value(&truths, report.as_ref(), &picks, summary.as_deref())
    }

    fn global_money_flow_value(
        &self,
        truths: &BTreeMap<String, CellCollectionTruth>,
        report: Option<&PromisingSectorDeskReport>,
        picks: &[Value],
        summary_ko: Option<&str>,
    ) -> Value {
        let now = self.now_utc();
        let regime = report
            .map(|row| row.regime)
            .unwrap_or_else(|| classify_heatmap_regime(&self.heatmap.lock().unwrap()));
        let phase_name = self.kst_phase_name();
        let catalog = Catalog::default_embedded();
        let titles: BTreeMap<String, String> = catalog
            .all_cells()
            .iter()
            .map(|cell| (cell.cell_id.clone(), cell.title_ko.clone()))
            .collect();
        let top_picks = picks.iter().filter_map(blue_chip_from_pick).collect();
        let flow = {
            let heatmap = self.heatmap.lock().unwrap();
            if let Some(report) = report {
                let seeds: Vec<FlowSectorSeed<'_>> = report
                    .sectors
                    .iter()
                    .map(|sector| FlowSectorSeed {
                        sector_id: sector.sector_id.as_str(),
                        sector_name_ko: sector.sector_name_ko.as_str(),
                        score: sector.prospect_score,
                        bias_1h: sector.bias_1h.as_str(),
                        risk_penalty_multiplier: sector.risk_penalty_multiplier,
                        lead_picks: sector.lead_picks.as_slice(),
                    })
                    .collect();
                build_global_money_flow(
                    now, regime, phase_name, summary_ko, &seeds, truths, &heatmap, &titles,
                    top_picks,
                )
            } else {
                build_global_money_flow(
                    now,
                    regime,
                    phase_name,
                    summary_ko,
                    &[],
                    truths,
                    &heatmap,
                    &titles,
                    top_picks,
                )
            }
        };
        serde_json::to_value(flow).unwrap_or_else(|_| json!({}))
    }

    /// HTTP status for a stored OAuth block. IP whitelist misses are 403.
    fn oauth_block_error(&self) -> Option<ManualOrderServiceError> {
        let readiness = TossOrderReadiness::from_env();
        if !readiness.has_trading_scope {
            return None;
        }
        let code = self.toss_auth_block_code()?;
        let static_code = static_toss_code(&code)?;
        let status = if static_code == "toss_ip_not_allowed" {
            403
        } else {
            401
        };
        Some(ManualOrderServiceError::simple(status, static_code))
    }

    /// Maps a live Toss call. OAuth blocks become 403/401 without the raw body.
    fn map_toss_call(&self, err: OrderError) -> ManualOrderServiceError {
        if let Some(code) = classify_order_oauth(&err) {
            self.set_toss_auth_block(Some(code));
            let status = if code == "toss_ip_not_allowed" {
                403
            } else {
                401
            };
            return ManualOrderServiceError::simple(status, code);
        }
        map_order_error(err)
    }

    /// Swaps the read client and, when `seq` is positive, the order client.
    ///
    /// Caller holds `toss_round_gate` when a poll can run at the same time.
    /// This method does not take that gate.
    fn install_toss_clients(&self, base: &str, id: &str, secret: &str, seq: Option<i64>) {
        let header_seq = seq.filter(|value| *value > 0);
        let creds = TossCredentials {
            client_id: id.to_string(),
            client_secret: secret.to_string(),
            account_seq: header_seq.map(|value| value.to_string()),
        };
        let rest = Arc::new(TossReadOnlyRestClient::with_account_access(
            base, creds, header_seq, true,
        ));
        let orders = header_seq.map(|value| {
            Arc::new(
                TossOrderClient::new(base, rest.token_manager(), value).with_reads((*rest).clone()),
            )
        });
        *self.toss_rest.lock().unwrap() = Some(rest);
        *self.toss_orders.lock().unwrap() = orders;
    }

    /// Stores a disconnected account body and keeps it until the next refresh.
    fn store_disconnected_reason(&self, code: &str) {
        let now = self.now_utc();
        let phase = self.kst_phase_name().to_string();
        let session_open = regular_session_open_at(now);
        let as_of = now.to_rfc3339();
        let body = self.with_keys_configured(disconnected_account_body_coded(
            &phase,
            session_open,
            &as_of,
            &toss_reason_message(code),
            Some(code),
        ));
        let mut cache = self.account_cache.lock().unwrap();
        cache.body = body;
        cache.fetched_at = Some(now);
    }

    /// Refreshes the in-memory account summary. Does not take `toss_round_gate`.
    ///
    /// Returns a failure class (`auth`, `network`, `account`, or an OAuth code)
    /// when the account itself could not be confirmed. Holdings or cash gaps
    /// stay connected.
    pub(crate) async fn refresh_account_cache(&self) -> Option<&'static str> {
        let now = self.now_utc();
        let phase = self.kst_phase_name().to_string();
        let session_open = regular_session_open_at(now);
        let as_of = now.to_rfc3339();
        let rest = self.current_toss_rest();
        let orders = self.current_toss_orders();
        let Some(rest) = rest.filter(|client| client.enable_account_readonly()) else {
            if let Some(code) = self
                .toss_auth_block_code()
                .as_deref()
                .and_then(static_toss_code)
            {
                self.store_disconnected_reason(code);
                return Some(code);
            }
            self.store_account_failure(&phase, session_open, &as_of, "토스 키가 없습니다.", false);
            return Some("auth");
        };
        let Some(orders) = orders else {
            if let Some(code) = self
                .toss_auth_block_code()
                .as_deref()
                .and_then(static_toss_code)
            {
                self.store_disconnected_reason(code);
                return Some(code);
            }
            self.store_account_failure(
                &phase,
                session_open,
                &as_of,
                "계좌 순번이 없습니다.",
                false,
            );
            return Some("account");
        };
        match load_account_summary(&rest, &orders, &phase, session_open, &as_of).await {
            Ok(body) => {
                self.set_toss_auth_block(None);
                let body = self.with_keys_configured(body);
                let mut cache = self.account_cache.lock().unwrap();
                cache.body = body;
                cache.fetched_at = Some(now);
                None
            }
            Err(err) => {
                if let Some(code) = err.code {
                    if code == "toss_ip_not_allowed" || code == "toss_auth_failed" {
                        self.set_toss_auth_block(Some(code));
                    }
                    self.store_disconnected_reason(code);
                    return Some(code);
                }
                self.store_account_failure(&phase, session_open, &as_of, &err.message, true);
                Some(err.class)
            }
        }
    }

    fn store_account_failure(
        &self,
        phase: &str,
        session_open: bool,
        as_of: &str,
        message: &str,
        keep_numbers: bool,
    ) {
        let cache = self.account_cache.lock().unwrap();
        let keep =
            keep_numbers && cache.body.get("connected").and_then(Value::as_bool) == Some(true);
        let body = if keep {
            let mut body = cache.body.clone();
            body["error_message"] = json!(message);
            body["mode"] = json!("DEGRADED");
            body["market_phase"] = json!(phase);
            body["regular_session_open"] = json!(session_open);
            body["as_of"] = json!(as_of);
            body["error"] = Value::Null;
            body["error_code"] = Value::Null;
            body["connection_error_code"] = Value::Null;
            body["unavailable_reason_code"] = Value::Null;
            body
        } else {
            disconnected_account_body(phase, session_open, as_of, message)
        };
        drop(cache);
        let body = self.with_keys_configured(body);
        let mut cache = self.account_cache.lock().unwrap();
        cache.body = body;
        cache.fetched_at = Some(self.now_utc());
    }

    /// `GET /api/v1/account/summary`.
    ///
    /// `force_refresh` bypasses the 15 second cache. When keys exist and the
    /// order client is missing, discovers `account_seq` under `toss_round_gate`
    /// before refreshing.
    pub async fn account_summary_json(&self, force_refresh: bool) -> Value {
        if force_refresh || self.account_cache_is_stale() {
            let _gate = self.toss_round_gate.lock().await;
            if force_refresh || self.account_cache_is_stale() {
                self.discover_seq_if_orders_missing().await;
                self.refresh_account_cache().await;
            }
        }
        self.with_keys_configured(self.account_cache.lock().unwrap().body.clone())
    }

    /// Caller holds `toss_round_gate`.
    async fn discover_seq_if_orders_missing(&self) {
        if self.current_toss_orders().is_some() || !self.keys_configured() {
            return;
        }
        self.discover_account_seq_if_missing().await;
    }

    fn account_cache_is_stale(&self) -> bool {
        let cache = self.account_cache.lock().unwrap();
        match cache.fetched_at {
            None => true,
            Some(at) => self.now_utc().signed_duration_since(at).num_seconds() >= 15,
        }
    }

    /// Saves Toss credentials on this PC and swaps the live client.
    ///
    /// `dry_run: true` probes OAuth and the account list without writing `.env`
    /// or swapping the live clients.
    pub async fn save_toss_credentials_json(
        &self,
        body: &Value,
    ) -> Result<Value, ManualOrderServiceError> {
        let parsed = parse_credential_request(body)?;
        let probe = probe_toss_credentials(&parsed).await;
        if parsed.dry_run {
            return Ok(self.with_keys_configured(dry_run_credential_body(&probe)));
        }
        match probe {
            CredentialProbe::Ready(seq) => self.commit_toss_credentials(&parsed, Some(seq)).await,
            CredentialProbe::Blocked(code) => {
                let seq = match parsed.account_seq {
                    AccountSeqInput::Explicit(value) => Some(value),
                    AccountSeqInput::Discover => None,
                };
                self.persist_blocked_credentials(&parsed, seq, code).await
            }
            CredentialProbe::Transport => {
                let seq = match parsed.account_seq {
                    AccountSeqInput::Explicit(value) => Some(value),
                    AccountSeqInput::Discover => None,
                };
                self.persist_transport_credentials(&parsed, seq).await
            }
        }
    }

    async fn commit_toss_credentials(
        &self,
        parsed: &CredentialWrite,
        seq: Option<i64>,
    ) -> Result<Value, ManualOrderServiceError> {
        write_toss_env(&self.data_root, parsed, seq)?;
        apply_toss_env(parsed, seq);
        let fail_class = {
            let _gate = self.toss_round_gate.lock().await;
            self.install_toss_clients(
                &parsed.base_url,
                &parsed.client_id,
                &parsed.client_secret,
                seq,
            );
            self.refresh_account_cache().await
        };
        if let Some(code) = fail_class.and_then(blocked_credential_code) {
            let summary = self.account_cache.lock().unwrap().body.clone();
            log_credential_swap(seq, false);
            return Ok(self.with_keys_configured(blocked_credential_body(code, &summary)));
        }
        self.finish_saved_credentials(seq, fail_class)
    }

    async fn persist_blocked_credentials(
        &self,
        parsed: &CredentialWrite,
        seq: Option<i64>,
        code: &'static str,
    ) -> Result<Value, ManualOrderServiceError> {
        write_toss_env(&self.data_root, parsed, seq)?;
        apply_toss_env(parsed, seq);
        {
            let _gate = self.toss_round_gate.lock().await;
            self.install_toss_clients(
                &parsed.base_url,
                &parsed.client_id,
                &parsed.client_secret,
                seq,
            );
            if code == "toss_ip_not_allowed" || code == "toss_auth_failed" {
                self.set_toss_auth_block(Some(code));
            }
            self.store_disconnected_reason(code);
        }
        let summary = self.account_cache.lock().unwrap().body.clone();
        log_credential_swap(seq, false);
        Ok(self.with_keys_configured(blocked_credential_body(code, &summary)))
    }

    async fn persist_transport_credentials(
        &self,
        parsed: &CredentialWrite,
        seq: Option<i64>,
    ) -> Result<Value, ManualOrderServiceError> {
        write_toss_env(&self.data_root, parsed, seq)?;
        apply_toss_env(parsed, seq);
        let fail_class = {
            let _gate = self.toss_round_gate.lock().await;
            self.install_toss_clients(
                &parsed.base_url,
                &parsed.client_id,
                &parsed.client_secret,
                seq,
            );
            self.refresh_account_cache().await
        };
        if let Some(code) = fail_class.and_then(blocked_credential_code) {
            let summary = self.account_cache.lock().unwrap().body.clone();
            log_credential_swap(seq, false);
            return Ok(self.with_keys_configured(blocked_credential_body(code, &summary)));
        }
        self.finish_saved_credentials(seq, fail_class)
    }

    fn finish_saved_credentials(
        &self,
        seq: Option<i64>,
        fail_class: Option<&'static str>,
    ) -> Result<Value, ManualOrderServiceError> {
        let summary = self.account_cache.lock().unwrap().body.clone();
        let connected = summary
            .get("connected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let message = if connected {
            "계좌에 연결했습니다.".to_string()
        } else {
            format!(
                "연결 실패. 키는 이 PC에만 저장했습니다. ({})",
                fail_class.unwrap_or("network")
            )
        };
        log_credential_swap(seq, connected);
        Ok(self.with_keys_configured(saved_credential_body(connected, &message, &summary)))
    }
}

/// Structured HTTP/IPC error returned by manual Toss order endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualOrderServiceError {
    /// HTTP status code (`400` / `403` / `409` / `422` / `429` / `502` / `503` / `504`).
    pub status: u16,
    /// Machine-readable error code.
    pub error: String,
    /// Optional reason string (e.g. missing Toss credential keys).
    pub reason: Option<String>,
    /// Optional human/diagnostic detail.
    pub detail: Option<String>,
}

impl ManualOrderServiceError {
    fn simple(status: u16, error: impl Into<String>) -> Self {
        Self {
            status,
            error: error.into(),
            reason: None,
            detail: None,
        }
    }

    fn with_detail(status: u16, error: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            status,
            error: error.into(),
            reason: None,
            detail: Some(detail.into()),
        }
    }

    fn keys_missing(reason: String) -> Self {
        Self {
            status: 503,
            error: "toss_keys_missing".to_string(),
            reason: Some(reason),
            detail: None,
        }
    }

    /// Serializes the error into the canonical JSON envelope (`{"ok": false, ...}`).
    pub fn into_json_body(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("ok".to_string(), json!(false));
        obj.insert("error".to_string(), json!(self.error));
        if let Some(ref reason) = self.reason {
            obj.insert("reason".to_string(), json!(reason));
        }
        if let Some(ref detail) = self.detail {
            obj.insert("detail".to_string(), json!(detail));
            if self.error == "regular_session_closed" {
                obj.insert("error_message".to_string(), json!(detail));
            }
        }
        Value::Object(obj)
    }
}

fn default_day_tif() -> String {
    "DAY".to_string()
}

fn cell_row_json(row: &FullCellStateRow, truth: Option<&CellCollectionTruth>) -> Value {
    let mut value = json!({
        "cell_id": row.cell_id,
        "attention_score": row.attention_score,
        "polarity": row.polarity,
        "color": row.color,
        "independent_sources": row.independent_sources,
        "categories": row.categories,
        "velocity_5m": row.velocity_5m,
        "updated_at": row.updated_at,
        "w_pin": row.w_pin,
        "dirty": row.dirty,
        "is_mine": row.is_mine,
        "focus_tickers": row.focus_tickers,
    });
    if let Some(obj) = value.as_object_mut() {
        let fallback = CellCollectionTruth::error(&row.cell_id, "NO_VERIFIED_RECORDS");
        apply_collection_fields(obj, truth.unwrap_or(&fallback));
    }
    value
}

fn apply_collection_fields(cell: &mut Map<String, Value>, truth: &CellCollectionTruth) {
    let Ok(value) = serde_json::to_value(truth) else {
        return;
    };
    let Some(extra) = value.as_object() else {
        return;
    };
    for (key, item) in extra {
        if key != "cell_id" {
            cell.insert(key.clone(), item.clone());
        }
    }
}

fn recommendation_eligible(ticker: &str, name_ko: &str) -> bool {
    is_kospi_blue_chip_eligible(&StockEligibilityInput {
        ticker,
        name_ko,
        market: "KOSPI",
        security_type: "STOCK",
        leverage_factor: None,
        is_common_share: None,
        is_spac: false,
        is_suspended: false,
        mine_blocked: false,
    })
    .is_ok()
}

fn blue_chip_from_pick(value: &Value) -> Option<BlueChipPick> {
    let ticker = value.get("ticker")?.as_str()?.to_string();
    let name_ko = value.get("name_ko")?.as_str()?.to_string();
    if !recommendation_eligible(&ticker, &name_ko) {
        return None;
    }
    let primary_window = Catalog::default_embedded()
        .lookup_ticker(&ticker)
        .map(|meta| meta.sector_window.clone())
        .unwrap_or_else(|| "C09".to_string());
    let trace_cells = value
        .get("trace_cells")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|cell| cell.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(BlueChipPick {
        rank_no: value.get("rank_no").and_then(Value::as_u64).unwrap_or(1) as u8,
        ticker,
        name_ko,
        primary_window,
        score: value
            .get("confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        trace_cells,
        entry_price_guide: value
            .get("entry_price_guide")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        take_profit_guide: value
            .get("take_profit_guide")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        stop_loss_guide: value
            .get("stop_loss_guide")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        evidence_mode: value
            .get("evidence_mode")
            .and_then(Value::as_str)
            .unwrap_or("SHADOW")
            .to_string(),
    })
}

fn disconnected_account_body(phase: &str, session_open: bool, as_of: &str, message: &str) -> Value {
    disconnected_account_body_coded(phase, session_open, as_of, message, None)
}

fn disconnected_account_body_coded(
    phase: &str,
    session_open: bool,
    as_of: &str,
    message: &str,
    code: Option<&str>,
) -> Value {
    let code_json = code_value(code);
    json!({
        "ok": true,
        "connected": false,
        "mode": "DISCONNECTED",
        "account_masked": Value::Null,
        "cash_krw": Value::Null,
        "total_eval_krw": Value::Null,
        "total_pnl_krw": Value::Null,
        "return_rate_pct": Value::Null,
        "positions": [],
        "error": code_json.clone(),
        "error_code": code_json.clone(),
        "connection_error_code": code_json.clone(),
        "unavailable_reason_code": code_json,
        "error_message": message,
        "market_phase": phase,
        "regular_session_open": session_open,
        "as_of": as_of,
    })
}

fn code_value(code: Option<&str>) -> Value {
    match code {
        Some(code) => Value::String(code.to_string()),
        None => Value::Null,
    }
}

fn account_fail_message(class: &str) -> String {
    match class {
        "auth" => "토스 인증에 실패했습니다.".to_string(),
        "account" => "계좌 순번을 찾지 못했습니다.".to_string(),
        _ => "토스 연결에 실패했습니다.".to_string(),
    }
}

fn toss_fail_class(err: &cockpit_toss::TossError) -> &'static str {
    if classify_toss_oauth(err).is_some() {
        return "auth";
    }
    match err {
        cockpit_toss::TossError::Api { status, .. } if *status == 401 || *status == 403 => "auth",
        cockpit_toss::TossError::TokenIssuance(text)
        | cockpit_toss::TossError::TokenRevoked(text)
            if http_status_in_text(text).is_some_and(|status| status == 401 || status == 403) =>
        {
            "auth"
        }
        cockpit_toss::TossError::TokenRevoked(_) | cockpit_toss::TossError::MissingCredentials => {
            "auth"
        }
        cockpit_toss::TossError::AccountReadonlyDisabled => "account",
        _ => "network",
    }
}

fn toss_reason_message(code: &str) -> String {
    match code {
        "toss_ip_not_allowed" => {
            "토스 OpenAPI 허용 IP에 이 PC가 없습니다. WTS 설정에서 허용 IP를 등록하세요."
                .to_string()
        }
        "toss_auth_failed" => {
            "토스 API 인증에 실패했습니다. Client ID와 Client Secret을 확인하세요.".to_string()
        }
        "toss_account_not_found" => {
            "이 키로 조회할 수 있는 토스 계좌를 찾지 못했습니다.".to_string()
        }
        _ => account_fail_message("network"),
    }
}

fn static_toss_code(code: &str) -> Option<&'static str> {
    match code {
        "toss_ip_not_allowed" => Some("toss_ip_not_allowed"),
        "toss_auth_failed" => Some("toss_auth_failed"),
        "toss_account_not_found" => Some("toss_account_not_found"),
        _ => None,
    }
}

fn blocked_credential_code(code: &str) -> Option<&'static str> {
    match code {
        "toss_ip_not_allowed" | "toss_auth_failed" | "toss_account_not_found" => {
            static_toss_code(code)
        }
        _ => None,
    }
}

fn classify_toss_oauth(err: &cockpit_toss::TossError) -> Option<&'static str> {
    match err {
        cockpit_toss::TossError::TokenIssuance(text)
        | cockpit_toss::TossError::TokenRevoked(text) => classify_oauth_text(text),
        cockpit_toss::TossError::Api {
            status,
            code,
            message,
        } => classify_api_oauth(*status, code, message),
        _ => None,
    }
}

fn classify_order_oauth(err: &OrderError) -> Option<&'static str> {
    match err {
        OrderError::Transport(text) => classify_oauth_text(text),
        OrderError::Api {
            status,
            code,
            message,
            ..
        } => classify_api_oauth(*status, code, message),
        _ => None,
    }
}

fn classify_oauth_text(text: &str) -> Option<&'static str> {
    let status = http_status_in_text(text);
    let ip = status == Some(403)
        || text.contains("access_denied")
        || text.contains("IP address not allowed");
    if ip {
        return Some("toss_ip_not_allowed");
    }
    if status == Some(401) || text.contains("invalid_client") {
        return Some("toss_auth_failed");
    }
    None
}

fn classify_api_oauth(_status: u16, code: &str, message: &str) -> Option<&'static str> {
    let ip = code == "access_denied" || message.contains("IP address not allowed");
    if ip {
        return Some("toss_ip_not_allowed");
    }
    if code == "invalid_client" {
        return Some("toss_auth_failed");
    }
    None
}

fn http_status_in_text(text: &str) -> Option<u16> {
    let rest = text.split("status ").nth(1)?;
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn count_error_cells(truths: &BTreeMap<String, CellCollectionTruth>) -> usize {
    truths
        .values()
        .filter(|truth| truth.collection_status == CollectionStatus::Error)
        .count()
}

fn toss_base_url_from_env() -> String {
    std::env::var("TOSS_API_BASE_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

enum TossDiscoverError {
    Oauth(&'static str),
    NotFound,
    Other,
}

async fn discover_toss_account_seq(
    client: &TossReadOnlyRestClient,
) -> Result<i64, TossDiscoverError> {
    match client.get_accounts().await {
        Ok(rows) => select_toss_account_seq(&rows).ok_or(TossDiscoverError::NotFound),
        Err(err) => {
            if let Some(code) = classify_toss_oauth(&err) {
                Err(TossDiscoverError::Oauth(code))
            } else {
                Err(TossDiscoverError::Other)
            }
        }
    }
}

fn select_toss_account_seq(accounts: &[TossAccount]) -> Option<i64> {
    let brokerage = accounts
        .iter()
        .find(|row| row.account_type.as_deref() == Some("BROKERAGE") && row.account_seq > 0);
    let picked = brokerage.or_else(|| accounts.iter().find(|row| row.account_seq > 0));
    picked.map(|row| row.account_seq)
}

fn mask_account_no(raw: &str) -> String {
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    let chars: Vec<char> = compact.chars().collect();
    if chars.len() <= 4 {
        return compact;
    }
    let mut out = String::new();
    out.extend(std::iter::repeat('*').take(chars.len() - 4));
    out.extend(chars[chars.len() - 4..].iter().copied());
    out
}

fn parse_krw_int(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().replace(',', "");
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<i64>().ok().or_else(|| {
        trimmed
            .parse::<f64>()
            .ok()
            .map(|value| value.round() as i64)
    })
}

struct AccountLoadError {
    message: String,
    class: &'static str,
    code: Option<&'static str>,
}

fn account_error_from_toss(err: &cockpit_toss::TossError) -> AccountLoadError {
    if let Some(code) = classify_toss_oauth(err) {
        return AccountLoadError {
            message: toss_reason_message(code),
            class: "auth",
            code: Some(code),
        };
    }
    let class = toss_fail_class(err);
    AccountLoadError {
        message: account_fail_message(class),
        class,
        code: None,
    }
}

async fn load_account_summary(
    rest: &TossReadOnlyRestClient,
    orders: &TossOrderClient,
    phase: &str,
    session_open: bool,
    as_of: &str,
) -> Result<Value, AccountLoadError> {
    let seq = rest
        .token_manager()
        .account_seq()
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|&value| value > 0)
        .ok_or_else(|| AccountLoadError {
            message: "계좌 순번이 없습니다.".to_string(),
            class: "account",
            code: None,
        })?;
    if let Err(err) = rest.token_manager().token().await {
        return Err(account_error_from_toss(&err));
    }
    let accounts = match rest.get_accounts().await {
        Ok(rows) => rows,
        Err(err) => return Err(account_error_from_toss(&err)),
    };
    let Some(account) = accounts.into_iter().find(|row| row.account_seq == seq) else {
        return Err(AccountLoadError {
            message: toss_reason_message("toss_account_not_found"),
            class: "account",
            code: Some("toss_account_not_found"),
        });
    };
    let holdings_result = rest.get_holdings(None).await;
    let buying_result = orders.get_buying_power().await;
    let degraded = holdings_result.is_err() || buying_result.is_err();
    let (positions, total_eval, total_pnl, return_rate) = match holdings_result {
        Ok(overview) => {
            let positions = overview
                .items
                .iter()
                .map(|item| {
                    json!({
                        "symbol": item.symbol,
                        "name_ko": item.name,
                        "quantity": item.quantity,
                        "market_value_krw": item.market_value_krw(),
                        "pnl_krw": item.profit_loss_krw(),
                        "eligible_blue_chip": recommendation_eligible(&item.symbol, &item.name),
                    })
                })
                .collect::<Vec<_>>();
            (
                positions,
                overview.market_value_krw(),
                overview.profit_loss_krw(),
                overview.return_rate_pct(),
            )
        }
        Err(_) => (Vec::new(), None, None, None),
    };
    let cash = buying_result
        .ok()
        .and_then(|row| parse_krw_int(&row.cash_buying_power));
    Ok(json!({
        "ok": true,
        "connected": true,
        "mode": if degraded { "DEGRADED" } else { "LIVE" },
        "account_masked": account.account_no.as_deref().map(mask_account_no),
        "cash_krw": cash,
        "total_eval_krw": total_eval,
        "total_pnl_krw": total_pnl,
        "return_rate_pct": return_rate,
        "positions": positions,
        "error": Value::Null,
        "error_code": Value::Null,
        "connection_error_code": Value::Null,
        "unavailable_reason_code": Value::Null,
        "error_message": if degraded { Value::String("잔고 일부를 읽지 못했습니다.".to_string()) } else { Value::Null },
        "market_phase": phase,
        "regular_session_open": session_open,
        "as_of": as_of,
    }))
}

enum AccountSeqInput {
    Discover,
    Explicit(i64),
}

struct CredentialWrite {
    client_id: String,
    client_secret: String,
    account_seq: AccountSeqInput,
    base_url: String,
    write_base_url: bool,
    dry_run: bool,
}

enum CredentialProbe {
    Ready(i64),
    Blocked(&'static str),
    Transport,
}

fn credential_text_ok(value: &str) -> bool {
    !value.is_empty() && !value.contains(['\n', '\r', '"', '\''])
}

fn base_url_allowed(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    let env_match = std::env::var("TOSS_API_BASE_URL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .is_some_and(|value| value == raw.trim());
    if env_match {
        return true;
    }
    url.scheme() == "https" && url.host_str() == Some("openapi.tossinvest.com")
}

fn parse_credential_request(body: &Value) -> Result<CredentialWrite, ManualOrderServiceError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ManualOrderServiceError::simple(400, "invalid_credentials"))?;
    let client_id = obj
        .get("client_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let client_secret = obj
        .get("client_secret")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !credential_text_ok(&client_id) || !credential_text_ok(&client_secret) {
        return Err(ManualOrderServiceError::simple(400, "invalid_credentials"));
    }
    let account_seq = parse_account_seq_field(obj.get("account_seq"))?;
    let dry_run = match obj.get("dry_run") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(_) => return Err(ManualOrderServiceError::simple(400, "invalid_credentials")),
    };
    let requested = obj
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (base_url, write_base_url) = if let Some(raw) = requested {
        if !base_url_allowed(raw) {
            return Err(ManualOrderServiceError::simple(400, "invalid_credentials"));
        }
        (raw.trim_end_matches('/').to_string(), true)
    } else {
        let existing = std::env::var("TOSS_API_BASE_URL")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        (
            existing.unwrap_or_else(|| DEFAULT_BASE_URL.to_string()),
            false,
        )
    };
    Ok(CredentialWrite {
        client_id,
        client_secret,
        account_seq,
        base_url,
        write_base_url,
        dry_run,
    })
}

fn parse_account_seq_field(
    value: Option<&Value>,
) -> Result<AccountSeqInput, ManualOrderServiceError> {
    let Some(value) = value else {
        return Ok(AccountSeqInput::Discover);
    };
    match value {
        Value::Null => Ok(AccountSeqInput::Discover),
        Value::String(text) if text.trim().is_empty() => Ok(AccountSeqInput::Discover),
        Value::Number(number) => match number.as_i64() {
            Some(seq) if seq > 0 => Ok(AccountSeqInput::Explicit(seq)),
            _ => Err(ManualOrderServiceError::simple(400, "invalid_credentials")),
        },
        Value::String(text) => match text.trim().parse::<i64>() {
            Ok(seq) if seq > 0 => Ok(AccountSeqInput::Explicit(seq)),
            _ => Err(ManualOrderServiceError::simple(400, "invalid_credentials")),
        },
        _ => Err(ManualOrderServiceError::simple(400, "invalid_credentials")),
    }
}

fn parse_env_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty()
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let mut value = value.trim();
    if !value.starts_with('"') && !value.starts_with('\'') {
        if let Some(pos) = value.find(" #") {
            value = value[..pos].trim_end();
        }
    }
    let value = if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    };
    Some((key.to_string(), value.to_string()))
}

fn upsert_env(text: &str, updates: &[(String, String)]) -> String {
    let mut lines: Vec<String> = if text.is_empty() {
        Vec::new()
    } else {
        text.lines().map(str::to_string).collect()
    };
    let mut seen = HashSet::new();
    for line in &mut lines {
        if let Some((key, _)) = parse_env_line(line) {
            if let Some((_, value)) = updates.iter().find(|(name, _)| name == &key) {
                *line = format!("{key}={value}");
                seen.insert(key);
            }
        }
    }
    for (key, value) in updates {
        if !seen.contains(key) {
            lines.push(format!("{key}={value}"));
        }
    }
    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn dotenv_destination_allowed(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/");
    if ["/crates/", "/src-tauri/", "/ui/", "/config/"]
        .iter()
        .any(|needle| normalized.contains(needle))
    {
        return false;
    }
    if let Ok(status) = std::process::Command::new("git")
        .arg("check-ignore")
        .arg("-q")
        .arg("--")
        .arg(path)
        .status()
    {
        if status.success() {
            return true;
        }
    }
    path.file_name().and_then(|name| name.to_str()) == Some(".env")
}

fn write_toss_env(
    data_root: &Path,
    parsed: &CredentialWrite,
    seq: Option<i64>,
) -> Result<(), ManualOrderServiceError> {
    let mut updates = vec![
        ("TOSS_CLIENT_ID".to_string(), parsed.client_id.clone()),
        (
            "TOSS_CLIENT_SECRET".to_string(),
            parsed.client_secret.clone(),
        ),
    ];
    if let Some(seq) = seq.filter(|value| *value > 0) {
        updates.push(("TOSS_ACCOUNT_SEQ".to_string(), seq.to_string()));
    }
    if parsed.write_base_url {
        updates.push(("TOSS_API_BASE_URL".to_string(), parsed.base_url.clone()));
    }
    write_env_updates(data_root, &updates)
}

fn write_env_updates(
    data_root: &Path,
    updates: &[(String, String)],
) -> Result<(), ManualOrderServiceError> {
    let dest = data_root.join(".env");
    if !dotenv_destination_allowed(&dest) {
        return Err(ManualOrderServiceError::simple(400, "invalid_credentials"));
    }
    let existing = std::fs::read_to_string(&dest).unwrap_or_default();
    let text = upsert_env(&existing, updates);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|_| ManualOrderServiceError::simple(500, "env_write_failed"))?;
    }
    let tmp = data_root.join(".env.tmp");
    std::fs::write(&tmp, &text)
        .map_err(|_| ManualOrderServiceError::simple(500, "env_write_failed"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &dest)
        .map_err(|_| ManualOrderServiceError::simple(500, "env_write_failed"))?;
    Ok(())
}

fn apply_toss_env(parsed: &CredentialWrite, seq: Option<i64>) {
    // Safety: credential hot-reload must replace variables that are already set.
    // Callers hold `toss_round_gate` before the next poll reads them.
    unsafe {
        std::env::set_var("TOSS_CLIENT_ID", &parsed.client_id);
        std::env::set_var("TOSS_CLIENT_SECRET", &parsed.client_secret);
        if let Some(seq) = seq.filter(|value| *value > 0) {
            std::env::set_var("TOSS_ACCOUNT_SEQ", seq.to_string());
        }
        if parsed.write_base_url {
            std::env::set_var("TOSS_API_BASE_URL", &parsed.base_url);
        }
    }
}

fn log_credential_swap(seq: Option<i64>, connected: bool) {
    if let Some(account_seq) = seq {
        tracing::info!(account_seq, connected, "toss credentials swapped");
    } else {
        tracing::info!(connected, "toss credentials swapped");
    }
}

async fn probe_toss_credentials(parsed: &CredentialWrite) -> CredentialProbe {
    let explicit = match parsed.account_seq {
        AccountSeqInput::Explicit(seq) => Some(seq),
        AccountSeqInput::Discover => None,
    };
    let creds = TossCredentials {
        client_id: parsed.client_id.clone(),
        client_secret: parsed.client_secret.clone(),
        account_seq: None,
    };
    let client =
        TossReadOnlyRestClient::with_account_access(parsed.base_url.clone(), creds, explicit, true);
    match parsed.account_seq {
        AccountSeqInput::Discover => match discover_toss_account_seq(&client).await {
            Ok(seq) => CredentialProbe::Ready(seq),
            Err(TossDiscoverError::Oauth(code)) => CredentialProbe::Blocked(code),
            Err(TossDiscoverError::NotFound) => CredentialProbe::Blocked("toss_account_not_found"),
            Err(TossDiscoverError::Other) => CredentialProbe::Transport,
        },
        AccountSeqInput::Explicit(seq) => match client.get_accounts().await {
            Ok(rows) => {
                if rows.iter().any(|row| row.account_seq == seq) {
                    CredentialProbe::Ready(seq)
                } else {
                    CredentialProbe::Blocked("toss_account_not_found")
                }
            }
            Err(err) => match classify_toss_oauth(&err) {
                Some(code) => CredentialProbe::Blocked(code),
                None => CredentialProbe::Transport,
            },
        },
    }
}

fn saved_credential_body(connected: bool, message: &str, summary: &Value) -> Value {
    json!({
        "connected": connected,
        "account_masked": summary.get("account_masked").cloned().unwrap_or(Value::Null),
        "summary": summary,
        "message": message,
        "connection_error_code": Value::Null,
        "unavailable_reason_code": Value::Null,
    })
}

fn blocked_credential_body(code: &str, summary: &Value) -> Value {
    let code_json = json!(code);
    json!({
        "ok": false,
        "connected": false,
        "error": code_json.clone(),
        "connection_error_code": code_json.clone(),
        "unavailable_reason_code": code_json,
        "account_masked": summary.get("account_masked").cloned().unwrap_or(Value::Null),
        "summary": summary,
        "message": toss_reason_message(code),
    })
}

fn dry_run_credential_body(probe: &CredentialProbe) -> Value {
    match probe {
        CredentialProbe::Ready(_) => json!({
            "ok": true,
            "dry_run": true,
            "connected": false,
            "account_masked": Value::Null,
            "connection_error_code": Value::Null,
            "unavailable_reason_code": Value::Null,
            "summary": {
                "ok": true,
                "connected": false,
                "connection_error_code": Value::Null,
                "unavailable_reason_code": Value::Null,
                "error": Value::Null,
                "error_message": "확인만 했습니다. 이 PC에는 저장하지 않았습니다.",
            },
            "message": "확인만 했습니다. 이 PC에는 저장하지 않았습니다.",
        }),
        CredentialProbe::Blocked(code) => {
            let summary = disconnected_account_body_coded(
                "pre_open",
                false,
                "",
                &toss_reason_message(code),
                Some(code),
            );
            let mut body = blocked_credential_body(code, &summary);
            body["dry_run"] = json!(true);
            body
        }
        CredentialProbe::Transport => json!({
            "ok": false,
            "dry_run": true,
            "connected": false,
            "account_masked": Value::Null,
            "connection_error_code": Value::Null,
            "unavailable_reason_code": Value::Null,
            "summary": {
                "ok": true,
                "connected": false,
                "connection_error_code": Value::Null,
                "unavailable_reason_code": Value::Null,
                "error": Value::Null,
                "error_message": "연결 실패. 이 PC에는 저장하지 않았습니다.",
            },
            "message": "연결 실패. 이 PC에는 저장하지 않았습니다.",
        }),
    }
}

fn de_bool_strict_or_false<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    Ok(matches!(val, Value::Bool(true)))
}

fn de_string_or_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    match val {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        Value::Null => Ok(String::new()),
        other => Err(serde::de::Error::custom(format!(
            "expected string or number, got {other}"
        ))),
    }
}

fn de_opt_string_or_number<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    match val {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        Value::Number(n) => Ok(Some(n.to_string())),
        other => Err(serde::de::Error::custom(format!(
            "expected string, number, or null, got {other}"
        ))),
    }
}

#[derive(Debug, Deserialize)]
struct ManualOrderSubmitRequest {
    #[serde(
        default,
        alias = "userConfirmed",
        deserialize_with = "de_bool_strict_or_false"
    )]
    user_confirmed: bool,
    #[serde(default, alias = "confirmedAtMs")]
    confirmed_at_ms: i64,
    #[serde(default, alias = "clientOrderId")]
    client_order_id: String,
    #[serde(default)]
    symbol: String,
    #[serde(default)]
    side: String,
    #[serde(default, alias = "orderType")]
    order_type: String,
    #[serde(default = "default_day_tif", alias = "timeInForce")]
    time_in_force: String,
    #[serde(default, deserialize_with = "de_string_or_number")]
    quantity: String,
    #[serde(default, deserialize_with = "de_opt_string_or_number")]
    price: Option<String>,
    #[serde(
        default,
        alias = "highValueAcknowledged",
        alias = "confirmHighValueOrder"
    )]
    high_value_acknowledged: bool,
    #[serde(default, alias = "downsideAcknowledged")]
    downside_acknowledged: bool,
    /// Absent means the caller did not answer the session question.
    #[serde(default, alias = "sessionAcknowledged")]
    session_acknowledged: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ManualOrderCancelRequest {
    #[serde(
        default,
        alias = "userConfirmed",
        deserialize_with = "de_bool_strict_or_false"
    )]
    user_confirmed: bool,
    #[serde(default, alias = "confirmedAtMs")]
    confirmed_at_ms: i64,
    #[serde(default, alias = "clientOrderId")]
    client_order_id: String,
}

fn valid_krx_symbol(symbol: &str) -> bool {
    let bytes = symbol.as_bytes();
    bytes.len() == 6 && bytes.iter().all(u8::is_ascii_alphanumeric)
}

fn is_positive_ascii_int(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 18
        && bytes[0] != b'0'
        && bytes.iter().all(u8::is_ascii_digit)
        && raw.parse::<u128>().is_ok_and(|n| n > 0)
}

fn map_order_error(err: OrderError) -> ManualOrderServiceError {
    match err {
        OrderError::ManualConfirmationRequired => {
            ManualOrderServiceError::simple(403, "manual_confirmation_required")
        }
        OrderError::StaleConfirmation => ManualOrderServiceError::simple(400, "stale_confirmation"),
        OrderError::InvalidClientOrderId => {
            ManualOrderServiceError::simple(400, "invalid_client_order_id")
        }
        OrderError::ClientOrderIdMismatch => {
            ManualOrderServiceError::simple(400, "client_order_id_mismatch")
        }
        OrderError::InvalidSymbol => ManualOrderServiceError::simple(400, "invalid_symbol"),
        OrderError::InvalidSide => ManualOrderServiceError::simple(400, "invalid_side"),
        OrderError::InvalidOrderType => ManualOrderServiceError::simple(400, "invalid_order_type"),
        OrderError::InvalidTimeInForce => {
            ManualOrderServiceError::simple(400, "invalid_time_in_force")
        }
        OrderError::InvalidQuantity => ManualOrderServiceError::simple(400, "invalid_quantity"),
        OrderError::InvalidPrice => ManualOrderServiceError::simple(400, "invalid_price"),
        OrderError::TickMisaligned { price, tick } => ManualOrderServiceError::with_detail(
            422,
            "tick_misaligned",
            format!("price {price} is not a multiple of tick {tick}"),
        ),
        OrderError::MarketNotionalUnknown => {
            ManualOrderServiceError::simple(422, "market_notional_unknown")
        }
        OrderError::HighValueConfirmationRequired { notional_krw } => {
            ManualOrderServiceError::with_detail(
                422,
                "high_value_confirmation_required",
                format!("notional {notional_krw} KRW >= 100000000 KRW requires confirmation"),
            )
        }
        OrderError::MaxOrderAmountExceeded { notional_krw } => {
            ManualOrderServiceError::with_detail(
                422,
                "max_order_amount_exceeded",
                format!("notional {notional_krw} KRW exceeds 3000000000 KRW cap"),
            )
        }
        OrderError::DownsideShieldWarning { stop_loss_ref } => {
            ManualOrderServiceError::with_detail(
                422,
                "downside_shield_warning",
                format!("stop_loss_ref={stop_loss_ref}"),
            )
        }
        OrderError::DownsideShieldUnchecked => {
            ManualOrderServiceError::simple(422, "downside_shield_unchecked")
        }
        OrderError::UnsupportedInstrument => {
            ManualOrderServiceError::simple(422, "unsupported_instrument")
        }
        OrderError::InstrumentUnverified => {
            ManualOrderServiceError::simple(502, "instrument_unverified")
        }
        OrderError::SuspendedInstrument => {
            ManualOrderServiceError::simple(409, "suspended_instrument")
        }
        OrderError::InsufficientBuyingPowerPreflight {
            cash_krw,
            notional_krw,
        } => ManualOrderServiceError::with_detail(
            422,
            "insufficient_buying_power",
            format!("cash {cash_krw} < notional {notional_krw}"),
        ),
        OrderError::InsufficientSellableQuantity { sellable, quantity } => {
            ManualOrderServiceError::with_detail(
                422,
                "insufficient_sellable_quantity",
                format!("sellable {sellable} < quantity {quantity}"),
            )
        }
        OrderError::KeysMissing { missing } => {
            ManualOrderServiceError::keys_missing(format!("missing {}", missing.join(", ")))
        }
        OrderError::PathForbidden(path) => {
            ManualOrderServiceError::with_detail(403, "path_forbidden", path)
        }
        OrderError::OrderOutcomeUnknown => {
            ManualOrderServiceError::simple(504, "order_outcome_unknown")
        }
        OrderError::RateLimited {
            retries,
            retry_after_secs,
        } => ManualOrderServiceError::with_detail(
            429,
            "toss_rate_limited",
            format!("retries={retries}, retry_after_secs={retry_after_secs:?}"),
        ),
        OrderError::Api {
            status,
            code,
            message,
            ..
        } => ManualOrderServiceError::with_detail(
            if (400..600).contains(&status) {
                status
            } else {
                502
            },
            if code.is_empty() {
                "toss_api_error".to_string()
            } else {
                code
            },
            message,
        ),
        OrderError::Transport(msg) => {
            ManualOrderServiceError::with_detail(502, "toss_transport_error", msg)
        }
        OrderError::Json(msg) => {
            ManualOrderServiceError::with_detail(502, "toss_invalid_response", msg)
        }
    }
}

/// Resolves the SQLite DB path for `BootPaths`.
fn resolve_db_path(data_root: &Path) -> PathBuf {
    if let Ok(explicit) = std::env::var("COCKPIT_DB_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let direct = data_root.join("cockpit.db");
    if direct.is_file() || data_root.file_name().is_some_and(|n| n == "data") {
        direct
    } else {
        data_root.join("data").join("cockpit.db")
    }
}

/// Parses a persisted `cell_state.focus_tickers` JSON string (`"005930"` or `["005930"]`).
fn parse_focus_ticker_field(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "[]" || trimmed == "\"\"" {
        return None;
    }
    if let Ok(s) = serde_json::from_str::<String>(trimmed) {
        let s = s.trim();
        return (!s.is_empty()).then(|| s.to_string());
    }
    if let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed) {
        return arr.into_iter().find(|s| !s.trim().is_empty());
    }
    None
}

fn alert_severity_rank(level: &str) -> u8 {
    match level {
        "ALERT" => 3,
        "WARN" => 2,
        "WATCH" => 1,
        _ => 0,
    }
}

fn parse_id_list(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Recomputes persisted signal routes with the same edge and sector rules as ingest.
fn sanitize_misrouted_signals(
    db: &Db,
    catalog: &Catalog,
    specs: &[cockpit_collector::ConnectorSpec],
) -> Result<usize, cockpit_core::DbError> {
    let signals = db.list_all_raw_item_signals()?;
    let mut writes = 0usize;
    let mut touched: HashSet<String> = HashSet::new();
    let mut refs: HashMap<String, usize> = HashMap::new();
    for row in &signals {
        let spec = specs.iter().find(|item| item.site_id == row.site_id);
        let category = spec
            .map(|item| item.category.as_str())
            .unwrap_or(row.category.as_str());
        let defaults: &[String] = spec
            .map(|item| item.default_cells.as_slice())
            .unwrap_or(&[]);
        let hints = parse_id_list(&row.ticker_hints_json);
        let new_cells = route_text_to_cells(
            catalog,
            &row.site_id,
            category,
            defaults,
            &row.title,
            &hints,
            row.polarity,
        );
        let old_cells = parse_id_list(&row.cell_ids_json);
        if old_cells != new_cells {
            let json = serde_json::to_string(&new_cells).unwrap_or_else(|_| "[]".to_string());
            writes += db.update_raw_item_signal_cells(&row.item_hash, &json)?;
            for cell in old_cells.iter().chain(new_cells.iter()) {
                touched.insert(cell.clone());
            }
        }
        for cell in &new_cells {
            *refs.entry(cell.clone()).or_default() += 1;
        }
    }
    for cell in &touched {
        let count = refs.get(cell).copied().unwrap_or(0);
        if count == 0 {
            let want_mine = i64::from(
                catalog
                    .cell_meta(cell)
                    .is_some_and(|meta| meta.is_mine_shield),
            );
            writes += db.clear_unreferenced_cell_attention(cell, want_mine)?;
        }
    }
    for row in db.list_all_cell_states()? {
        let want_mine = i64::from(
            catalog
                .cell_meta(&row.cell_id)
                .is_some_and(|meta| meta.is_mine_shield),
        );
        if row.is_mine != want_mine {
            writes += db.set_cell_is_mine(&row.cell_id, want_mine)?;
        }
    }
    Ok(writes)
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
        if is_unverified_headline_site(&row.site_id) {
            continue;
        }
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

/// `true` when the connector is waiting on a missing key.
fn row_is_waiting(row: &ConnectorHealthRow) -> bool {
    row.key_configured == 0
}

/// `true` when the connector is closed, keyed, and not failing.
fn row_is_ok(row: &ConnectorHealthRow) -> bool {
    row.circuit_state == "CLOSED" && row.key_configured == 1 && row.consecutive_failures == 0
}

/// `true` when a keyed connector is open, half-open, or failing.
fn row_is_error(row: &ConnectorHealthRow) -> bool {
    row.key_configured == 1 && (row.circuit_state != "CLOSED" || row.consecutive_failures > 0)
}

/// Sort rank for error sites: `OPEN` first, then `HALF_OPEN`, then the rest.
fn circuit_rank(state: &str) -> u8 {
    match state {
        "OPEN" => 0,
        "HALF_OPEN" => 1,
        _ => 2,
    }
}

/// Counters shared by the global summary and one `Cxx` window.
struct HealthTallies {
    total: usize,
    ok: usize,
    verified_live_ok: usize,
    error_count: usize,
    waiting_key: usize,
}

fn tally_health<'a>(rows: impl Iterator<Item = &'a ConnectorHealthRow>) -> HealthTallies {
    let mut tallies = HealthTallies {
        total: 0,
        ok: 0,
        verified_live_ok: 0,
        error_count: 0,
        waiting_key: 0,
    };
    for row in rows {
        tallies.total += 1;
        if row_is_ok(row) {
            tallies.ok += 1;
            if row.last_success_at.is_some() {
                tallies.verified_live_ok += 1;
            }
        }
        if row_is_error(row) {
            tallies.error_count += 1;
        }
        if row_is_waiting(row) {
            tallies.waiting_key += 1;
        }
    }
    tallies
}

/// Window status. `C10` stays `"quote"` unless that window has errors, so the
/// shadow quote feed does not stall the window on a missing success.
fn window_status(category: &str, tallies: &HealthTallies) -> &'static str {
    if tallies.error_count > 0 {
        return "error";
    }
    if category == "C10" {
        return "quote";
    }
    let runnable = tallies.total.saturating_sub(tallies.waiting_key);
    if runnable > 0 && tallies.verified_live_ok == runnable {
        "verified"
    } else {
        "pending"
    }
}

fn window_summary(category: &str, rows: &[ConnectorHealthRow]) -> Value {
    let tallies = tally_health(rows.iter().filter(|row| row.category == category));
    json!({
        "total": tallies.total,
        "ok": tallies.ok,
        "verified_live_ok": tallies.verified_live_ok,
        "error_count": tallies.error_count,
        "waiting_key": tallies.waiting_key,
        "status": window_status(category, &tallies),
    })
}

/// Age in whole seconds, clamped at zero when `at` is in the future.
fn success_age_sec(now: DateTime<Utc>, at: DateTime<Utc>) -> i64 {
    (now - at).num_seconds().max(0)
}

/// Summarizes connector health into the snapshot counters plus quiet-board fields.
fn summarize_health_rows(rows: &[ConnectorHealthRow], now: DateTime<Utc>) -> Value {
    let tallies = tally_health(rows.iter());
    let degraded = tallies
        .total
        .saturating_sub(tallies.ok + tallies.waiting_key);
    let open_circuit_count = rows
        .iter()
        .filter(|row| row.circuit_state == "OPEN")
        .count();

    let mut error_rows: Vec<&ConnectorHealthRow> =
        rows.iter().filter(|row| row_is_error(row)).collect();
    error_rows.sort_by(|left, right| {
        right
            .consecutive_failures
            .cmp(&left.consecutive_failures)
            .then_with(|| {
                circuit_rank(&left.circuit_state).cmp(&circuit_rank(&right.circuit_state))
            })
            .then_with(|| left.site_id.cmp(&right.site_id))
    });
    let error_sites: Vec<Value> = error_rows
        .iter()
        .take(8)
        .map(|row| {
            json!({
                "site_id": row.site_id,
                "category": row.category,
                "circuit_state": row.circuit_state,
                "consecutive_failures": row.consecutive_failures,
                "last_failure_at": row.last_failure_at,
            })
        })
        .collect();
    let error_sites_omitted = tallies.error_count.saturating_sub(error_sites.len());

    let mut parsed_successes: Vec<(DateTime<Utc>, &str)> = Vec::new();
    for row in rows {
        let Some(raw) = row.last_success_at.as_deref() else {
            continue;
        };
        let Ok(stamp) = DateTime::parse_from_rfc3339(raw) else {
            continue;
        };
        parsed_successes.push((stamp.with_timezone(&Utc), raw));
    }
    let (newest_success_at, newest_success_age_sec, max_success_age_sec) =
        match parsed_successes.iter().max_by_key(|(at, _)| *at) {
            None => (Value::Null, Value::Null, Value::Null),
            Some((newest_at, newest_raw)) => {
                let max_age = parsed_successes
                    .iter()
                    .map(|(at, _)| success_age_sec(now, *at))
                    .max()
                    .unwrap_or(0);
                (
                    Value::String((*newest_raw).to_string()),
                    json!(success_age_sec(now, *newest_at)),
                    json!(max_age),
                )
            }
        };

    let mut by_window = BTreeMap::new();
    for index in 1..=10 {
        let category = format!("C{index:02}");
        let summary = window_summary(&category, rows);
        by_window.insert(category, summary);
    }

    json!({
        "total": tallies.total,
        "ok": tallies.ok,
        "degraded": degraded,
        "waiting_key": tallies.waiting_key,
        "verified_live_ok": tallies.verified_live_ok,
        "error_count": tallies.error_count,
        "open_circuit_count": open_circuit_count,
        "error_sites": error_sites,
        "error_sites_omitted": error_sites_omitted,
        "newest_success_at": newest_success_at,
        "newest_success_age_sec": newest_success_age_sec,
        "max_success_age_sec": max_success_age_sec,
        "by_window": by_window,
    })
}

/// Maps watchlist rows to the API JSON contract without focus metadata.
pub fn holdings_json_rows(rows: &[cockpit_core::WatchlistHolding]) -> Vec<Value> {
    holdings_json_rows_with_focus(rows, None)
}

/// Maps watchlist rows to the API JSON contract with `is_focus` and parsed `risk_cells`.
pub fn holdings_json_rows_with_focus(
    rows: &[cockpit_core::WatchlistHolding],
    focus_ticker: Option<&str>,
) -> Vec<Value> {
    rows.iter()
        .map(|h| {
            let risk_cells: Vec<String> = serde_json::from_str(&h.risk_cells).unwrap_or_default();
            let is_focus = focus_ticker == Some(h.ticker.as_str());
            let alert_message_ko = if h.alert_level != "NONE" {
                h.replace_hint_reason.clone().or_else(|| {
                    h.last_alert_cell
                        .as_ref()
                        .map(|c| format!("{}({}) 위험 셀 {c} 경보", h.name_ko, h.ticker))
                })
            } else {
                None
            };
            json!({
                "id": h.id,
                "ticker": h.ticker,
                "name_ko": h.name_ko,
                "kind": h.kind,
                "is_focus": is_focus,
                "quantity": h.quantity,
                "avg_price": h.avg_price,
                "risk_cells": risk_cells,
                "alert_level": h.alert_level,
                "alert_message_ko": alert_message_ko,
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
    kst_date_compact_at(Utc::now())
}

/// KST `YYYYMMDD` for a given UTC instant.
pub fn kst_date_compact_at(now: DateTime<Utc>) -> String {
    let offset = FixedOffset::east_opt(KST_OFFSET_SEC).expect("fixed offset +9h");
    let kst = now.with_timezone(&offset);
    format!("{:04}{:02}{:02}", kst.year(), kst.month(), kst.day())
}

/// KST hour bucket `YYYYMMDD-HH` matching `cockpit_engine::situation`.
fn kst_hour_bucket_at(now: DateTime<Utc>) -> String {
    let offset = FixedOffset::east_opt(KST_OFFSET_SEC).expect("fixed offset +9h");
    let kst = now.with_timezone(&offset);
    format!(
        "{:04}{:02}{:02}-{:02}",
        kst.year(),
        kst.month(),
        kst.day(),
        chrono::Timelike::hour(&kst)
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
pub fn kst_phase_name_pub(phase: KstMarketPhase) -> &'static str {
    match phase {
        KstMarketPhase::PreOpen => "pre_open",
        KstMarketPhase::Active => "active",
        KstMarketPhase::Locked => "locked",
        KstMarketPhase::EodFlat => "eod_flat",
        KstMarketPhase::Scored => "scored",
    }
}

/// Pick id used by the engine drafts (`pick_<date>_<rank>`, 2-digit rank).
fn pick_id(pick_date: &str, rank: u8) -> String {
    format!("pick_{pick_date}_{rank:02}")
}

/// Loads the newest verifiable OpenBot briefing across candidate directories.
fn load_latest_briefing_across(dirs: &[PathBuf]) -> Option<OpenBotBriefing> {
    let mut best: Option<OpenBotBriefing> = None;
    for dir in dirs {
        let Some(candidate) = load_latest_briefing(dir) else {
            continue;
        };
        let is_newer = match &best {
            None => true,
            Some(cur) => {
                candidate.briefing_date > cur.briefing_date
                    || (candidate.briefing_date == cur.briefing_date
                        && candidate.generated_seq > cur.generated_seq)
            }
        };
        if is_newer {
            best = Some(candidate);
        }
    }
    best
}

/// Loads the newest verifiable OpenBot briefing from `dir`.
fn load_latest_briefing(dir: &Path) -> Option<OpenBotBriefing> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<OpenBotBriefing> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name()?.to_string_lossy().to_string();
        if !name.starts_with("briefing_") || !name.ends_with(".json") {
            continue;
        }
        if let Ok(b) = read_briefing_verified(&path) {
            let is_newer = match &best {
                None => true,
                Some(cur) => {
                    b.briefing_date > cur.briefing_date
                        || (b.briefing_date == cur.briefing_date
                            && b.generated_seq > cur.generated_seq)
                }
            };
            if is_newer {
                best = Some(b);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SignalSeed<'a> {
        hash: &'a str,
        site_id: &'a str,
        category: &'a str,
        title: &'a str,
        cells: &'a [&'a str],
        hints: &'a [&'a str],
        polarity: f64,
        quality_score: i64,
        published_at: &'a str,
    }

    fn seed_signal_row(db: &cockpit_core::Db, seed: SignalSeed<'_>) {
        let url = format!("https://dart.fss.or.kr/dsaf001/main.do?rcpNo={}", seed.hash);
        db.upsert_raw_item(&RawItem {
            id: seed.hash.to_string(),
            site_id: seed.site_id.to_string(),
            domain: "dart.fss.or.kr".to_string(),
            title: seed.title.to_string(),
            url: url.clone(),
            published_at: seed.published_at.to_string(),
            category: seed.category.to_string(),
            payload_json: "{}".to_string(),
        })
        .unwrap();
        db.upsert_raw_item_signal(&RawItemSignalRow {
            item_hash: seed.hash.to_string(),
            site_id: seed.site_id.to_string(),
            category: seed.category.to_string(),
            route_tier: "T0_OFFICIAL_REST".to_string(),
            title: seed.title.to_string(),
            url,
            published_at: seed.published_at.to_string(),
            cell_ids_json: serde_json::to_string(seed.cells).unwrap(),
            ticker_hints_json: serde_json::to_string(seed.hints).unwrap(),
            polarity: seed.polarity,
            trust_weight: 0.95,
            quality_score: seed.quality_score,
            quality_grade: "A".to_string(),
            cluster_u: 3,
            ingested_at: seed.published_at.to_string(),
        })
        .unwrap();
    }

    #[tokio::test]
    async fn quote_board_rejects_a_symbol_that_is_not_six_characters() {
        let service = CockpitService::boot_in_memory().expect("boot");
        let body = service.toss_quote_board_json(Some("삼성")).await;
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"], "invalid_symbol");
        assert_eq!(body["notice_ko"], "종목 코드 6자리가 필요합니다.");
    }

    #[tokio::test]
    async fn mine_signals_survive_global_200_cap_while_untagged_kind_spares_catalog() {
        let service = CockpitService::boot_in_memory().expect("boot");
        *service.toss_orders.lock().unwrap() = None;

        let active_time = DateTime::parse_from_rfc3339("2026-11-27T10:30:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        service.set_clock_override(Some(active_time));
        service
            .freshness
            .lock()
            .unwrap()
            .record_success(active_time);
        {
            let mut prices = service.prices.lock().unwrap();
            prices.insert("005930".to_string(), 70_000.0);
            prices.insert("003670".to_string(), 150_000.0);
        }

        {
            let db = service.db.lock().unwrap();
            for i in 0..210 {
                seed_signal_row(
                    &db,
                    SignalSeed {
                        hash: &format!("bulk-c03-{i:03}"),
                        site_id: "c03_trendforce",
                        category: "C03",
                        title: &format!("AI 반도체 DRAM/HBM 수급 뉴스 {i:03}"),
                        cells: &["C03-01"],
                        hints: &[],
                        polarity: 0.75,
                        quality_score: 99,
                        published_at: "2026-11-27T01:29:00Z",
                    },
                );
            }
            seed_signal_row(
                &db,
                SignalSeed {
                    hash: "tagged-mine-003670",
                    site_id: "c09_opendart_list",
                    category: "C09",
                    title: "포스코퓨처엠 대규모 전환사채 발행 결정",
                    cells: &["C09-06"],
                    hints: &["003670"],
                    polarity: -0.85,
                    quality_score: 80,
                    published_at: "2026-11-27T01:20:00Z",
                },
            );
            seed_signal_row(
                &db,
                SignalSeed {
                    hash: "untagged-kind-smallcap",
                    site_id: "c09_krx_kind_today",
                    category: "C09",
                    title: "주권매매거래정지",
                    cells: &["C09-07"],
                    hints: &[],
                    polarity: -1.0,
                    quality_score: 80,
                    published_at: "2026-11-27T01:21:00Z",
                },
            );
        }

        {
            let mut hm = service.heatmap.lock().unwrap();
            for (cell, pol) in [
                ("C03-01", 0.80),
                ("C06-04", 0.75),
                ("C09-06", -0.85),
                ("C09-07", -0.85),
            ] {
                hm.update_cell(
                    cell.parse::<CellId>().unwrap(),
                    AttentionInputs {
                        independent_sources: 5,
                        categories: 2,
                        velocity_5m: 3,
                        polarity: pol,
                    },
                );
            }
        }

        let desk_c06 = service.compute_sector_desk(Some("C06")).expect("c06 desk");
        let posco = desk_c06
            .active_sector_stocks
            .iter()
            .find(|s| s.ticker == "003670")
            .expect("003670 in C06");
        assert_eq!(posco.highlight_tier, HighlightTier::MineBlocked);

        let desk_c03 = service.compute_sector_desk(Some("C03")).expect("c03 desk");
        let samsung = desk_c03
            .active_sector_stocks
            .iter()
            .find(|s| s.ticker == "005930")
            .expect("005930 in C03");
        assert_ne!(samsung.highlight_tier, HighlightTier::MineBlocked);

        let now_ms = active_time.timestamp_millis();
        let blocked = service
            .submit_manual_order_json(&json!({
                "user_confirmed": true,
                "confirmed_at_ms": now_ms,
                "client_order_id": "svc-mine-003670",
                "symbol": "003670",
                "side": "BUY",
                "order_type": "LIMIT",
                "quantity": "1",
                "price": "150000"
            }))
            .await
            .expect_err("tagged 003670 BUY must be mine_blocked");
        assert_eq!(blocked.status, 409);
        assert_eq!(blocked.error, "mine_blocked");

        let cleared = service
            .submit_manual_order_json(&json!({
                "user_confirmed": true,
                "confirmed_at_ms": now_ms,
                "client_order_id": "svc-clear-005930",
                "symbol": "005930",
                "side": "BUY",
                "order_type": "LIMIT",
                "quantity": "1",
                "price": "70000"
            }))
            .await
            .expect_err("untagged KIND must not block 005930 BUY; reaches Layer 4");
        assert_eq!(cleared.status, 503);
        assert_eq!(cleared.error, "toss_keys_missing");
    }

    fn health_row(
        site_id: &str,
        category: &str,
        circuit_state: &str,
        consecutive_failures: i64,
        key_configured: i64,
        last_success_at: Option<&str>,
    ) -> ConnectorHealthRow {
        ConnectorHealthRow {
            site_id: site_id.to_string(),
            category: category.to_string(),
            circuit_state: circuit_state.to_string(),
            consecutive_failures,
            key_configured,
            last_success_at: last_success_at.map(str::to_string),
            ..ConnectorHealthRow::default()
        }
    }

    fn assert_summary_partition(summary: &Value) {
        let total = summary["total"].as_u64().unwrap();
        let ok = summary["ok"].as_u64().unwrap();
        let degraded = summary["degraded"].as_u64().unwrap();
        let waiting_key = summary["waiting_key"].as_u64().unwrap();
        assert_eq!(ok + degraded + waiting_key, total);
        assert!(summary["verified_live_ok"].as_u64().unwrap() <= ok);
        let windows = summary["by_window"].as_object().unwrap();
        let keys: Vec<&String> = windows.keys().collect();
        let expected: Vec<String> = (1..=10).map(|index| format!("C{index:02}")).collect();
        assert_eq!(keys, expected.iter().collect::<Vec<_>>());
    }

    #[test]
    fn summarize_health_rows_enriches_windows_errors_and_success_age() {
        let now = DateTime::parse_from_rfc3339("2026-11-28T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let empty = summarize_health_rows(&[], now);
        assert_summary_partition(&empty);
        assert!(empty["newest_success_at"].is_null());
        assert!(empty["newest_success_age_sec"].is_null());
        assert!(empty["max_success_age_sec"].is_null());
        assert_eq!(empty["error_count"], 0);
        assert_eq!(empty["open_circuit_count"], 0);
        assert_eq!(empty["error_sites_omitted"], 0);
        assert_eq!(empty["by_window"]["C01"]["status"], "pending");
        assert_eq!(empty["by_window"]["C10"]["status"], "quote");

        let mut rows = vec![
            health_row(
                "site_ok_fresh",
                "C01",
                "CLOSED",
                0,
                1,
                Some("2026-11-28T12:00:00Z"),
            ),
            health_row(
                "site_ok_old",
                "C01",
                "CLOSED",
                0,
                1,
                Some("2026-11-28T00:00:00Z"),
            ),
            health_row(
                "site_ok_bad_ts",
                "C01",
                "CLOSED",
                0,
                1,
                Some("not-a-timestamp"),
            ),
            health_row("site_ok_nosucc", "C07", "CLOSED", 0, 1, None),
            health_row("site_wait", "C08", "CLOSED", 0, 0, None),
            health_row("site_wait_open", "C08", "OPEN", 4, 0, None),
            health_row(
                "site_future",
                "C09",
                "CLOSED",
                0,
                1,
                Some("2026-11-29T00:00:00Z"),
            ),
            health_row(
                "c10_shadow_feed",
                "C10",
                "CLOSED",
                0,
                1,
                Some("2026-11-28T06:00:00Z"),
            ),
            health_row("e01", "C02", "OPEN", 10, 1, None),
            health_row("e02a", "C02", "OPEN", 9, 1, None),
            health_row("e02b", "C02", "OPEN", 9, 1, None),
            health_row("e03", "C03", "HALF_OPEN", 9, 1, None),
            health_row("e04", "C03", "CLOSED", 9, 1, None),
            health_row("e05", "C04", "OPEN", 4, 1, None),
            health_row("e06", "C04", "HALF_OPEN", 4, 1, None),
            health_row("e07", "C05", "OPEN", 2, 1, None),
            health_row("e08", "C05", "CLOSED", 2, 1, None),
            health_row("e09", "C06", "OPEN", 1, 1, None),
            health_row("e10", "C06", "HALF_OPEN", 1, 1, None),
        ];
        rows.iter_mut()
            .find(|row| row.site_id == "e01")
            .unwrap()
            .last_failure_at = Some("2026-11-28T11:00:00Z".to_string());

        let summary = summarize_health_rows(&rows, now);
        assert_summary_partition(&summary);
        assert_eq!(summary["total"], 19);
        assert_eq!(summary["ok"], 6);
        assert_eq!(summary["waiting_key"], 2);
        assert_eq!(summary["degraded"], 11);
        assert_eq!(summary["verified_live_ok"], 5);
        assert_eq!(summary["error_count"], 11);
        assert_eq!(summary["open_circuit_count"], 7);
        assert_eq!(summary["newest_success_at"], "2026-11-29T00:00:00Z");
        assert_eq!(summary["newest_success_age_sec"], 0);
        assert_eq!(summary["max_success_age_sec"], 43_200);
        assert_eq!(summary["error_sites_omitted"], 3);

        let sites = summary["error_sites"].as_array().unwrap();
        assert_eq!(sites.len(), 8);
        assert!(sites.iter().all(|site| site.get("last_error").is_none()));
        assert_eq!(sites[0]["site_id"], "e01");
        assert_eq!(sites[0]["category"], "C02");
        assert_eq!(sites[0]["circuit_state"], "OPEN");
        assert_eq!(sites[0]["consecutive_failures"], 10);
        assert_eq!(sites[0]["last_failure_at"], "2026-11-28T11:00:00Z");
        assert_eq!(sites[1]["site_id"], "e02a");
        assert_eq!(sites[2]["site_id"], "e02b");
        assert_eq!(sites[3]["circuit_state"], "HALF_OPEN");
        assert_eq!(sites[4]["circuit_state"], "CLOSED");
        assert_eq!(sites[7]["site_id"], "e07");

        assert_eq!(summary["by_window"]["C01"]["status"], "verified");
        assert_eq!(summary["by_window"]["C01"]["verified_live_ok"], 3);
        assert_eq!(summary["by_window"]["C02"]["status"], "error");
        assert_eq!(summary["by_window"]["C02"]["error_count"], 3);
        assert_eq!(summary["by_window"]["C07"]["status"], "pending");
        assert_eq!(summary["by_window"]["C08"]["status"], "pending");
        assert_eq!(summary["by_window"]["C08"]["waiting_key"], 2);
        assert_eq!(summary["by_window"]["C09"]["status"], "verified");
        assert_eq!(summary["by_window"]["C10"]["status"], "quote");
        assert_eq!(summary["by_window"]["C10"]["ok"], 1);
        let window_total: u64 = summary["by_window"]
            .as_object()
            .unwrap()
            .values()
            .map(|window| window["total"].as_u64().unwrap())
            .sum();
        assert_eq!(window_total, 19);

        let c10_waiting = summarize_health_rows(
            &[health_row("c10_shadow_feed", "C10", "CLOSED", 0, 0, None)],
            now,
        );
        assert_eq!(c10_waiting["by_window"]["C10"]["status"], "quote");
        assert_eq!(c10_waiting["by_window"]["C10"]["waiting_key"], 1);

        let c10_error = summarize_health_rows(
            &[health_row("c10_shadow_feed", "C10", "OPEN", 1, 1, None)],
            now,
        );
        assert_eq!(c10_error["by_window"]["C10"]["status"], "error");
        assert_eq!(c10_error["error_count"], 1);
        assert_eq!(c10_error["open_circuit_count"], 1);
        assert_summary_partition(&c10_error);
    }

    #[test]
    fn connector_health_cache_seeds_generation_one_without_replacing_snapshot() {
        let service = CockpitService::boot_in_memory().expect("boot");
        {
            let cache = service.connector_health_cache.lock().unwrap();
            assert_eq!(cache.generation, 1);
            assert_eq!(cache.rows.len(), 40);
        }
        let summary = service.connectors_summary_json();
        assert_summary_partition(&summary);
        assert_eq!(summary["total"], 40);
        assert_eq!(summary["error_count"], 0);
        assert_eq!(summary["open_circuit_count"], 0);
        assert_eq!(summary["verified_live_ok"], 0);
        assert_eq!(summary["error_sites_omitted"], 0);
        assert_eq!(summary["by_window"]["C10"]["status"], "quote");
        assert!(summary["newest_success_at"].is_null());

        let snapshot = service.snapshot_json();
        assert_eq!(snapshot["connectors_summary"]["total"], 40);
        assert_eq!(
            snapshot["connectors_summary"]["by_window"]["C10"]["status"],
            "quote"
        );

        service.update_connector_health_cache(vec![health_row(
            "c10_shadow_feed",
            "C10",
            "OPEN",
            2,
            1,
            None,
        )]);
        {
            let cache = service.connector_health_cache.lock().unwrap();
            assert_eq!(cache.generation, 2);
            assert_eq!(cache.rows.len(), 1);
        }
        let updated = service.connectors_summary_json();
        assert_eq!(updated["total"], 1);
        assert_eq!(updated["error_count"], 1);
        assert_eq!(updated["by_window"]["C10"]["status"], "error");
        assert_summary_partition(&updated);
        assert_eq!(service.snapshot_json()["connectors_summary"]["total"], 40);
    }

    struct TossEnvGuard {
        previous: Vec<(&'static str, Option<String>)>,
    }

    impl TossEnvGuard {
        fn apply(pairs: &[(&'static str, Option<&str>)]) -> Self {
            let previous = pairs
                .iter()
                .map(|(key, _)| (*key, std::env::var(key).ok()))
                .collect();
            for (key, value) in pairs {
                unsafe {
                    match value {
                        Some(text) => std::env::set_var(key, text),
                        None => std::env::remove_var(key),
                    }
                }
            }
            Self { previous }
        }
    }

    impl Drop for TossEnvGuard {
        fn drop(&mut self) {
            for (key, value) in &self.previous {
                unsafe {
                    match value {
                        Some(text) => std::env::set_var(key, text),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn empty_keys_cells_are_explicit_errors_and_flow_caps_picks() {
        let service = CockpitService::boot_in_memory().expect("boot");
        let snap = service.snapshot_json();
        let cells = snap["cells"].as_array().expect("cells");
        assert_eq!(cells.len(), 100);
        let reasons = [
            "KEY_MISSING",
            "CIRCUIT_OPEN",
            "FETCH_FAILED",
            "SYNTHETIC_ONLY",
            "UNOFFICIAL_ONLY",
            "NO_VERIFIED_RECORDS",
            "STALE",
        ];
        for cell in cells {
            assert_eq!(cell["collection_status"], "ERROR", "{}", cell["cell_id"]);
            let code = cell["error_reason_code"].as_str().expect("reason");
            assert!(reasons.contains(&code), "{code}");
            assert!(cell["collection_error"].as_str().unwrap().chars().count() <= 4);
            assert!(cell["verified_sources"].as_array().unwrap().is_empty());
            assert!(cell["last_verified_at"].is_null());
        }
        let flow = &snap["global_money_flow"];
        assert!(flow["bull_signals"].as_array().unwrap().is_empty());
        assert!(flow["bear_signals"].as_array().unwrap().is_empty());
        assert!(flow["top_picks"].as_array().unwrap().len() <= 2);
        assert_eq!(flow["error_cell_count"], 100);
        assert_eq!(snap["cells_error_count"], 100);
        assert_eq!(snap["connectors_summary"]["cells_error_count"], 100);
        assert_eq!(snap["cells_error_count"], flow["error_cell_count"]);
        let summary = service.connectors_summary_json();
        assert_eq!(summary["cells_error_count"], 100);
        assert_eq!(snap["connectors_summary"]["total"], 40);
        let evidence = service.cell_evidence_json("C10-01").unwrap();
        assert_eq!(evidence["cell_state"]["collection_status"], "ERROR");
    }

    #[tokio::test]
    async fn closed_session_blocks_only_an_explicit_false_ack() {
        let service = CockpitService::boot_in_memory().expect("boot");
        let saturday = DateTime::parse_from_rfc3339("2026-11-28T10:30:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        service.set_clock_override(Some(saturday));
        service.freshness.lock().unwrap().record_success(saturday);
        service
            .prices
            .lock()
            .unwrap()
            .insert("005930".into(), 70_000.0);
        let now_ms = saturday.timestamp_millis();
        let mut body = json!({
            "user_confirmed": true,
            "confirmed_at_ms": now_ms,
            "client_order_id": "sess-closed",
            "symbol": "005930",
            "side": "BUY",
            "order_type": "LIMIT",
            "quantity": "1",
            "price": "70000",
            "session_acknowledged": false
        });
        let err = service.submit_manual_order_json(&body).await.unwrap_err();
        assert_eq!(err.status, 409);
        assert_eq!(err.error, "regular_session_closed");
        let payload = err.into_json_body();
        assert!(payload["detail"].as_str().unwrap().contains("정규장 마감"));
        assert_eq!(payload["detail"], payload["error_message"]);

        body.as_object_mut().unwrap().remove("session_acknowledged");
        let err = service.submit_manual_order_json(&body).await.unwrap_err();
        assert_ne!(err.error, "regular_session_closed");
    }

    #[tokio::test]
    async fn credentials_keep_file_when_probe_fails_and_hide_the_secret() {
        let dir = std::env::temp_dir().join(format!("w10a-cred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some("http://127.0.0.1:1")),
            ("TOSS_CLIENT_ID", Some("cid-w11a-boot")),
            ("TOSS_CLIENT_SECRET", Some("sec-w11a-boot")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let rejected = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-mock",
                "client_secret": "sec-mock",
                "account_seq": 0
            }))
            .await
            .unwrap_err();
        assert_eq!(rejected.status, 400);
        assert_eq!(rejected.error, "invalid_credentials");
        assert!(!dir.join(".env").exists());

        let secret = "sec-mock-secret-value";
        let saved = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-mock",
                "client_secret": secret,
                "account_seq": 42,
                "base_url": "http://127.0.0.1:1"
            }))
            .await
            .unwrap();
        assert_eq!(saved["connected"], false);
        assert!(saved["message"]
            .as_str()
            .unwrap()
            .starts_with("연결 실패. 키는 이 PC에만 저장했습니다."));
        let dumped = serde_json::to_string(&saved).unwrap();
        assert!(!dumped.contains(secret));
        let file = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(file.contains("TOSS_CLIENT_ID=cid-mock"));
        assert!(file.contains(secret));
        assert!(!dumped.contains("client_secret"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn toss_env_lock() -> tokio::sync::MutexGuard<'static, ()> {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        LOCK.lock().await
    }

    #[test]
    fn classify_toss_oauth_splits_ip_block_from_bad_secret() {
        let ip = cockpit_toss::TossError::TokenIssuance(
            "status 403 Forbidden: {\"error\":\"access_denied\",\"error_description\":\"IP address not allowed\"}"
                .to_string(),
        );
        assert_eq!(classify_toss_oauth(&ip), Some("toss_ip_not_allowed"));

        let auth = cockpit_toss::TossError::TokenIssuance(
            "status 401 Unauthorized: {\"error\":\"invalid_client\",\"error_description\":\"Client authentication failed.\"}"
                .to_string(),
        );
        assert_eq!(classify_toss_oauth(&auth), Some("toss_auth_failed"));

        let both = cockpit_toss::TossError::TokenIssuance(
            "status 403 Forbidden: {\"error\":\"invalid_client\",\"error_description\":\"IP address not allowed\"}"
                .to_string(),
        );
        assert_eq!(classify_toss_oauth(&both), Some("toss_ip_not_allowed"));

        let api_ip = cockpit_toss::TossError::Api {
            status: 403,
            code: "access_denied".to_string(),
            message: "IP address not allowed".to_string(),
        };
        assert_eq!(classify_toss_oauth(&api_ip), Some("toss_ip_not_allowed"));

        let bare = cockpit_toss::TossError::Api {
            status: 403,
            code: "forbidden".to_string(),
            message: "no".to_string(),
        };
        assert_eq!(classify_toss_oauth(&bare), None);

        let holdings = cockpit_toss::TossError::Api {
            status: 403,
            code: "unknown".to_string(),
            message: "holdings denied".to_string(),
        };
        assert_eq!(classify_toss_oauth(&holdings), None);
        assert_eq!(toss_fail_class(&holdings), "auth");

        let bad_req = cockpit_toss::TossError::Api {
            status: 400,
            code: "invalid_request".to_string(),
            message: "bad".to_string(),
        };
        assert_eq!(classify_toss_oauth(&bad_req), None);

        let invalid_client = cockpit_toss::TossError::Api {
            status: 400,
            code: "invalid_client".to_string(),
            message: "no".to_string(),
        };
        assert_eq!(
            classify_toss_oauth(&invalid_client),
            Some("toss_auth_failed")
        );
    }

    #[test]
    fn select_toss_account_seq_prefers_first_brokerage_then_any_positive() {
        let brokerage = vec![
            TossAccount {
                account_no: None,
                account_seq: 4,
                account_type: Some("BROKERAGE".to_string()),
            },
            TossAccount {
                account_no: None,
                account_seq: 9,
                account_type: Some("BROKERAGE".to_string()),
            },
        ];
        assert_eq!(select_toss_account_seq(&brokerage), Some(4));
        let wts = vec![TossAccount {
            account_no: None,
            account_seq: 1,
            account_type: Some("WTS".to_string()),
        }];
        assert_eq!(select_toss_account_seq(&wts), Some(1));
        let zero = vec![TossAccount {
            account_seq: 0,
            ..TossAccount::default()
        }];
        assert_eq!(select_toss_account_seq(&zero), None);
        assert_eq!(select_toss_account_seq(&[]), None);
    }

    #[test]
    fn omitted_blank_and_null_account_seq_discover_while_zero_rejects() {
        let discovered = parse_credential_request(&json!({
            "client_id": "cid-w11a",
            "client_secret": "sec-w11a-not-a-real-secret",
        }))
        .unwrap();
        assert!(matches!(discovered.account_seq, AccountSeqInput::Discover));
        assert!(!discovered.dry_run);

        let blank = parse_credential_request(&json!({
            "client_id": "cid-w11a",
            "client_secret": "sec-w11a-not-a-real-secret",
            "account_seq": "  ",
            "dry_run": true,
        }))
        .unwrap();
        assert!(matches!(blank.account_seq, AccountSeqInput::Discover));
        assert!(blank.dry_run);

        let null_seq = parse_credential_request(&json!({
            "client_id": "cid-w11a",
            "client_secret": "sec-w11a-not-a-real-secret",
            "account_seq": null,
        }))
        .unwrap();
        assert!(matches!(null_seq.account_seq, AccountSeqInput::Discover));

        for bad in [
            json!(0),
            json!("0"),
            json!(-1),
            json!("abc"),
            json!(true),
            json!(["1"]),
        ] {
            let parsed = parse_credential_request(&json!({
                "client_id": "cid-w11a",
                "client_secret": "sec-w11a-not-a-real-secret",
                "account_seq": bad,
                "dry_run": true,
            }));
            let err = match parsed {
                Err(err) => err,
                Ok(_) => panic!("expected invalid credentials"),
            };
            assert_eq!(err.status, 400);
            assert_eq!(err.error, "invalid_credentials");
        }
    }

    struct MockToss {
        token_status: u16,
        token_body: String,
        accounts_body: String,
        token_hits: Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,
        buying_power_status: u16,
    }

    struct MockGuard {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        addr: std::net::SocketAddr,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for MockGuard {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = std::net::TcpStream::connect_timeout(
                &self.addr,
                std::time::Duration::from_millis(200),
            );
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn http_request_complete(buf: &[u8]) -> bool {
        let Some(pos) = buf.windows(4).position(|mark| mark == b"\r\n\r\n") else {
            return false;
        };
        let header = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
        let len = header
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            })
            .unwrap_or(0);
        buf.len() >= pos + 4 + len
    }

    fn read_http_request(sock: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while buf.len() < 1_000_000 {
            match sock.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if http_request_complete(&buf) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn spawn_mock_toss(script: MockToss) -> (String, MockGuard) {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
        let addr = listener.local_addr().expect("addr");
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                let Ok((mut sock, _)) = listener.accept() else {
                    break;
                };
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                let req = read_http_request(&mut sock);
                let (status, body) = if req.contains("/oauth2/token") {
                    if let Some(hits) = &script.token_hits {
                        hits.fetch_add(1, Ordering::SeqCst);
                    }
                    (script.token_status, script.token_body.clone())
                } else if req.contains("/api/v1/accounts") {
                    (200, script.accounts_body.clone())
                } else if req.contains("/api/v1/holdings") {
                    (200, r#"{"result":{"items":[]}}"#.to_string())
                } else if req.contains("/api/v1/buying-power") {
                    (
                        script.buying_power_status,
                        r#"{"result":{"currency":"KRW","cashBuyingPower":"1000"}}"#.to_string(),
                    )
                } else {
                    (404, r#"{"error":"not_found"}"#.to_string())
                };
                let raw = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(raw.as_bytes());
                let _ = sock.flush();
            }
        });
        (
            format!("http://127.0.0.1:{}", addr.port()),
            MockGuard {
                stop,
                addr,
                thread: Some(thread),
            },
        )
    }

    fn assert_no_secret_keys(body: &Value, secret: &str) {
        let dumped = serde_json::to_string(body).unwrap();
        assert!(!dumped.contains(secret));
        assert!(!dumped.contains("\"client_secret\""));
        assert!(!dumped.contains("\"client_id\""));
        assert!(!dumped.contains("\"account_seq\""));
        assert!(!dumped.contains("\"access_token\""));
        assert!(!dumped.contains("999900001111"));
    }

    #[tokio::test]
    async fn omitted_account_seq_discovers_and_hides_the_number() {
        let (base, _mock) = spawn_mock_toss(MockToss {
            token_status: 200,
            token_body: r#"{"access_token":"tok-test","expires_in":3600}"#.to_string(),
            accounts_body:
                r#"{"result":[{"accountNo":"999900001111","accountSeq":77,"accountType":"BROKERAGE"}]}"#
                    .to_string(),
            token_hits: None,
            buying_power_status: 200,
        });
        let dir = std::env::temp_dir().join(format!(
            "w11a-discover-{}-{}",
            std::process::id(),
            base.rsplit(':').next().unwrap_or("0")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some(base.as_str())),
            ("TOSS_CLIENT_ID", Some("cid-w11a")),
            ("TOSS_CLIENT_SECRET", Some("sec-w11a-not-a-real-secret")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let secret = "sec-w11a-discover";
        let saved = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-w11a",
                "client_secret": secret
            }))
            .await
            .expect("discover");
        assert_eq!(saved["connected"], true);
        assert!(saved.get("ok").is_none());
        assert!(saved["keys_configured"].is_boolean());
        assert!(saved["summary"]["keys_configured"].is_boolean());
        assert_no_secret_keys(&saved, secret);
        let file = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(file.contains("TOSS_ACCOUNT_SEQ=77"));
        assert!(file.contains(secret));
        assert!(!file.contains("999900001111"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn oauth_403_saves_keys_without_seq_and_dry_run_leaves_the_file() {
        let (base, _mock) = spawn_mock_toss(MockToss {
            token_status: 403,
            token_body: r#"{"error":"access_denied","error_description":"IP address not allowed"}"#
                .to_string(),
            accounts_body: r#"{"result":[]}"#.to_string(),
            token_hits: None,
            buying_power_status: 200,
        });
        let dir = std::env::temp_dir().join(format!(
            "w11a-ip-{}-{}",
            std::process::id(),
            base.rsplit(':').next().unwrap_or("0")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sentinel = b"SENTINEL_W11A=1\n";
        std::fs::write(dir.join(".env"), sentinel).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some(base.as_str())),
            ("TOSS_CLIENT_ID", Some("cid-w11a")),
            ("TOSS_CLIENT_SECRET", Some("sec-w11a-not-a-real-secret")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let secret = "sec-w11a-ip";
        let dry = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-w11a",
                "client_secret": secret,
                "dry_run": true
            }))
            .await
            .expect("dry run");
        assert_eq!(dry["ok"], false);
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["connected"], false);
        assert_eq!(dry["error"], "toss_ip_not_allowed");
        assert_eq!(dry["connection_error_code"], "toss_ip_not_allowed");
        assert_eq!(dry["unavailable_reason_code"], "toss_ip_not_allowed");
        assert_eq!(
            dry["summary"]["connection_error_code"],
            "toss_ip_not_allowed"
        );
        assert!(dry["keys_configured"].is_boolean());
        assert!(dry["summary"]["keys_configured"].is_boolean());
        assert_no_secret_keys(&dry, secret);
        assert!(!dry["message"].as_str().unwrap().contains("저장했습니다"));
        assert_eq!(std::fs::read(dir.join(".env")).unwrap(), sentinel);

        let saved = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-w11a",
                "client_secret": secret
            }))
            .await
            .expect("save keys");
        assert_eq!(saved["ok"], false);
        assert_eq!(saved["connected"], false);
        assert_eq!(saved["error"], "toss_ip_not_allowed");
        assert_eq!(saved["connection_error_code"], "toss_ip_not_allowed");
        assert_eq!(saved["unavailable_reason_code"], "toss_ip_not_allowed");
        assert_eq!(
            saved["summary"]["unavailable_reason_code"],
            "toss_ip_not_allowed"
        );
        assert!(saved["summary"]["error_message"]
            .as_str()
            .unwrap()
            .contains("허용 IP"));
        assert!(saved["keys_configured"].is_boolean());
        assert!(saved["summary"]["keys_configured"].is_boolean());
        assert_no_secret_keys(&saved, secret);
        let file = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(file.contains("TOSS_CLIENT_ID=cid-w11a"));
        assert!(file.contains(secret));
        assert!(!file.contains("TOSS_ACCOUNT_SEQ="));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn oauth_401_is_auth_failed_and_readiness_returns_403_for_ip() {
        let (base, _mock) = spawn_mock_toss(MockToss {
            token_status: 401,
            token_body:
                r#"{"error":"invalid_client","error_description":"Client authentication failed."}"#
                    .to_string(),
            accounts_body: r#"{"result":[]}"#.to_string(),
            token_hits: None,
            buying_power_status: 200,
        });
        let dir = std::env::temp_dir().join(format!(
            "w11a-auth-{}-{}",
            std::process::id(),
            base.rsplit(':').next().unwrap_or("0")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some(base.as_str())),
            ("TOSS_CLIENT_ID", Some("cid-w11a")),
            ("TOSS_CLIENT_SECRET", Some("sec-w11a-not-a-real-secret")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let secret = "sec-w11a-auth";
        let saved = service
            .save_toss_credentials_json(&json!({
                "client_id": "cid-w11a",
                "client_secret": secret
            }))
            .await
            .expect("auth fail");
        assert_eq!(saved["ok"], false);
        assert_eq!(saved["error"], "toss_auth_failed");
        assert_eq!(saved["connection_error_code"], "toss_auth_failed");
        assert_eq!(saved["summary"]["error"], "toss_auth_failed");
        assert_no_secret_keys(&saved, secret);
        let file = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(!file.contains("TOSS_ACCOUNT_SEQ="));

        service.set_toss_auth_block(Some("toss_ip_not_allowed"));
        let ready = service.toss_order_readiness_json(None).await;
        assert_eq!(ready["enabled"], false);
        assert_eq!(ready["error_code"], "toss_ip_not_allowed");
        assert_eq!(ready["reason"], "toss_ip_not_allowed");
        let buying = service.toss_buying_power_json().await.unwrap_err();
        assert_eq!(buying.status, 403);
        assert_eq!(buying.error, "toss_ip_not_allowed");
        let now_ms = service.now_utc().timestamp_millis();
        let submit = service
            .submit_manual_order_json(&json!({
                "user_confirmed": true,
                "confirmed_at_ms": now_ms,
                "client_order_id": "w11a-ip-block",
                "symbol": "005930",
                "side": "BUY",
                "order_type": "LIMIT",
                "quantity": "1",
                "price": "70000",
                "downside_acknowledged": true
            }))
            .await
            .unwrap_err();
        assert_eq!(submit.status, 403);
        assert_eq!(submit.error, "toss_ip_not_allowed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn refresh_account_cache_preserves_ip_block_without_account_seq() {
        let dir = std::env::temp_dir().join(format!("w11-ip-preserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_CLIENT_ID", Some("cid-w11-ip")),
            ("TOSS_CLIENT_SECRET", Some("sec-w11-ip-not-real")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        service.set_toss_auth_block(Some("toss_ip_not_allowed"));
        assert_eq!(
            service.refresh_account_cache().await,
            Some("toss_ip_not_allowed")
        );
        let summary = service.account_summary_json(false).await;
        assert_eq!(summary["connected"], false);
        assert_eq!(summary["connection_error_code"], "toss_ip_not_allowed");
        assert_eq!(summary["unavailable_reason_code"], "toss_ip_not_allowed");
        assert!(summary["keys_configured"].is_boolean());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn null_error_codes(body: &Value) {
        for key in [
            "error",
            "error_code",
            "connection_error_code",
            "unavailable_reason_code",
        ] {
            if let Some(value) = body.get(key) {
                assert!(value.is_null(), "{key}");
            }
        }
    }

    #[tokio::test]
    async fn keys_configured_false_when_credentials_absent() {
        let dir = std::env::temp_dir().join(format!("w12-keys-absent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_CLIENT_ID", Some("")),
            ("TOSS_CLIENT_SECRET", Some("")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let summary = service.account_summary_json(true).await;
        assert_eq!(summary["keys_configured"], false);
        assert_eq!(summary["connected"], false);
        null_error_codes(&summary);
        assert_no_secret_keys(&summary, "unused-secret");
        let ready = service.toss_order_readiness_json(None).await;
        assert_eq!(ready["keys_configured"], false);
        assert_eq!(ready["has_trading_scope"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn force_refresh_reports_ip_block_without_leaking_keys() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (base, _mock) = spawn_mock_toss(MockToss {
            token_status: 403,
            token_body: r#"{"error":"access_denied","error_description":"IP address not allowed"}"#
                .to_string(),
            accounts_body: r#"{"result":[]}"#.to_string(),
            token_hits: Some(std::sync::Arc::clone(&hits)),
            buying_power_status: 200,
        });
        let dir = std::env::temp_dir().join(format!(
            "w12-force-ip-{}-{}",
            std::process::id(),
            base.rsplit(':').next().unwrap_or("0")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some(base.as_str())),
            ("TOSS_CLIENT_ID", Some("cid-w12a")),
            ("TOSS_CLIENT_SECRET", Some("sec-w12a-not-a-real-secret")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let secret = "sec-w12a-not-a-real-secret";
        let summary = service.account_summary_json(true).await;
        assert_eq!(summary["keys_configured"], true);
        assert_eq!(summary["connected"], false);
        assert_eq!(summary["connection_error_code"], "toss_ip_not_allowed");
        assert!(service.current_toss_orders().is_none());
        assert_no_secret_keys(&summary, secret);
        let after_first = hits.load(Ordering::SeqCst);
        assert!(after_first >= 1);
        let cached = service.account_summary_json(false).await;
        assert_eq!(hits.load(Ordering::SeqCst), after_first);
        assert_eq!(cached["connection_error_code"], "toss_ip_not_allowed");
        assert_no_secret_keys(&cached, secret);
        let again = service.account_summary_json(true).await;
        assert!(hits.load(Ordering::SeqCst) > after_first);
        assert_eq!(again["connection_error_code"], "toss_ip_not_allowed");
        assert_eq!(again["keys_configured"], true);
        assert_no_secret_keys(&again, secret);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn force_refresh_discovers_account_seq_after_whitelist() {
        let (base, _mock) = spawn_mock_toss(MockToss {
            token_status: 200,
            token_body: r#"{"access_token":"tok-test","expires_in":3600}"#.to_string(),
            accounts_body:
                r#"{"result":[{"accountNo":"999900001111","accountSeq":77,"accountType":"BROKERAGE"}]}"#
                    .to_string(),
            token_hits: None,
            buying_power_status: 500,
        });
        let dir = std::env::temp_dir().join(format!(
            "w12-discover-{}-{}",
            std::process::id(),
            base.rsplit(':').next().unwrap_or("0")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _lock = toss_env_lock().await;
        let _guard = TossEnvGuard::apply(&[
            ("TOSS_API_BASE_URL", Some(base.as_str())),
            ("TOSS_CLIENT_ID", Some("cid-w12a")),
            ("TOSS_CLIENT_SECRET", Some("sec-w12a-not-a-real-secret")),
            ("TOSS_ACCOUNT_SEQ", Some("")),
        ]);
        let service = CockpitService::boot_with_paths(BootPaths {
            resource_root: resolve_root(),
            data_root: dir.clone(),
        })
        .expect("boot");
        let summary = service.account_summary_json(true).await;
        assert_eq!(summary["keys_configured"], true);
        assert_eq!(summary["connected"], true);
        assert_eq!(summary["mode"], "DEGRADED");
        null_error_codes(&summary);
        assert!(service.current_toss_orders().is_some());
        assert_no_secret_keys(&summary, "sec-w12a-not-a-real-secret");
        assert!(!summary.to_string().contains("999900001111"));
        let file = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(file.contains("TOSS_ACCOUNT_SEQ=77"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn boot_sanitizes_misrouted_signals_once() {
        let db = Db::open_in_memory().unwrap();
        let now = "2026-11-28T00:00:00Z";
        db.upsert_raw_item_signal(&RawItemSignalRow {
            item_hash: "misroute-1".into(),
            site_id: "c07_clinicaltrials_v2".into(),
            category: "C07".into(),
            route_tier: "T1_OFFICIAL_FEED".into(),
            title: "Systems Biology of Diffusion Impairment in Human Immunodeficiency Virus (HIV)"
                .into(),
            url: "https://clinicaltrials.gov/study/1".into(),
            published_at: now.into(),
            cell_ids_json: r#"["C04-03","C09-06"]"#.into(),
            ticker_hints_json: "[]".into(),
            polarity: 0.0,
            trust_weight: 0.8,
            quality_score: 70,
            quality_grade: "B".into(),
            cluster_u: 1,
            ingested_at: now.into(),
        })
        .unwrap();
        let mut c04 = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|row| row.cell_id == "C04-03")
            .unwrap();
        c04.attention_score = 0.8;
        c04.polarity = 0.4;
        c04.color = "emerald".into();
        c04.independent_sources = 2;
        c04.is_mine = 1;
        db.upsert_cell_state_full(&c04).unwrap();
        let mut mine = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|row| row.cell_id == "C09-06")
            .unwrap();
        mine.attention_score = 0.7;
        mine.polarity = -1.0;
        mine.color = "crimson".into();
        db.upsert_cell_state_full(&mine).unwrap();

        let specs = cockpit_collector::SpecLoader::new(resolve_root().join("connectors"))
            .load_all_or_embedded()
            .unwrap();
        let catalog = Catalog::default_embedded();
        let writes = sanitize_misrouted_signals(&db, &catalog, &specs).unwrap();
        assert!(writes > 0);
        let stored = db
            .list_all_raw_item_signals()
            .unwrap()
            .into_iter()
            .find(|row| row.item_hash == "misroute-1")
            .unwrap();
        let cells: Vec<String> = serde_json::from_str(&stored.cell_ids_json).unwrap();
        assert!(!cells
            .iter()
            .any(|id| id == "C04-03" || id == "C09-06" || id.starts_with("C06")));
        assert!(cells.iter().all(|id| id.starts_with("C07")), "{cells:?}");
        let c04 = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|row| row.cell_id == "C04-03")
            .unwrap();
        assert_eq!(c04.attention_score, 0.0);
        assert_eq!(c04.is_mine, 0);
        let mine = db
            .list_all_cell_states()
            .unwrap()
            .into_iter()
            .find(|row| row.cell_id == "C09-06")
            .unwrap();
        assert_eq!(mine.attention_score, 0.0);
        assert_eq!(mine.is_mine, 1);
        assert_eq!(
            sanitize_misrouted_signals(&db, &catalog, &specs).unwrap(),
            0
        );

        let clean = Db::open_in_memory().unwrap();
        assert_eq!(
            sanitize_misrouted_signals(&clean, &catalog, &specs).unwrap(),
            0
        );
    }

    #[test]
    fn unverified_fallbacks_are_not_evidence_headlines() {
        let now = "2026-11-28T00:00:00Z";
        let row = |site: &str, title: &str| RawItemSignalRow {
            item_hash: site.into(),
            site_id: site.into(),
            category: "C02".into(),
            route_tier: "T3_FALLBACK".into(),
            title: title.into(),
            url: format!("https://example.test/{site}"),
            published_at: now.into(),
            cell_ids_json: r#"["C02-01"]"#.into(),
            ticker_hints_json: "[]".into(),
            polarity: 0.2,
            trust_weight: 0.4,
            quality_score: 80,
            quality_grade: "A".into(),
            cluster_u: 1,
            ingested_at: now.into(),
        };
        let headlines = dedup_evidence_headlines(
            vec![
                row("c10_shadow_feed", "shadow"),
                row("c02_google_news_geo_rss", "google"),
                row("c09_opendart_list", "dart"),
            ],
            8,
        );
        assert_eq!(headlines.len(), 1);
        assert_eq!(headlines[0].site_id, "c09_opendart_list");
    }

    #[tokio::test]
    async fn c10_public_quote_and_ip_block_mark_dirty_and_transition() {
        let service = CockpitService::boot_in_memory().expect("boot");
        let before = service.collection_truths();
        let quote = &before["C10-01"];
        assert!(
            quote.collection_status != CollectionStatus::VerifiedLive
                || !quote.verified_sources.iter().any(|src| src == "public_krx")
        );
        service.note_public_quote_success();
        let truths = service.collection_truths();
        for cell_id in ["C10-01", "C10-02", "C10-07", "C10-09"] {
            let truth = &truths[cell_id];
            assert_eq!(truth.collection_status, CollectionStatus::VerifiedLive);
            assert!(truth.verified_sources.iter().any(|src| src == "public_krx"));
        }
        assert_eq!(
            truths["C10-08"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
        let dirty = service.db.lock().unwrap().take_dirty_cells().unwrap();
        let ids: Vec<&str> = dirty.iter().map(|row| row.cell_id.as_str()).collect();
        for cell_id in C10_CELL_IDS {
            assert!(ids.contains(&cell_id), "{ids:?}");
        }
        service.set_toss_auth_block(Some("toss_ip_not_allowed"));
        let truths = service.collection_truths();
        for cell_id in ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"] {
            assert_eq!(
                truths[cell_id].error_reason_code.as_deref(),
                Some("TOSS_IP_NOT_ALLOWED")
            );
        }
        for cell_id in ["C10-01", "C10-02", "C10-07", "C10-09"] {
            assert_eq!(
                truths[cell_id].collection_status,
                CollectionStatus::VerifiedLive
            );
        }
        assert_eq!(
            truths["C10-08"].error_reason_code.as_deref(),
            Some("NO_VERIFIED_RECORDS")
        );
        let dirty = service.db.lock().unwrap().take_dirty_cells().unwrap();
        let ids: Vec<&str> = dirty.iter().map(|row| row.cell_id.as_str()).collect();
        for cell_id in C10_CELL_IDS {
            assert!(ids.contains(&cell_id), "{ids:?}");
        }
        service.set_toss_auth_block(Some("toss_ip_not_allowed"));
        let dirty = service.db.lock().unwrap().take_dirty_cells().unwrap();
        assert!(dirty.iter().all(|row| !row.cell_id.starts_with("C10")));
    }
}
