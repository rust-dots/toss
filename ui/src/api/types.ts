/**
 * 백엔드 JSON/Tauri IPC 계약 (작업 지시 "정확한 백엔드 JSON / Tauri IPC 계약" 1:1).
 * Tauri 명령어와 REST 경로·응답 필드를 모두 이 타입으로 고정한다.
 */

import type { MarketPhase } from "../data/cells";

export type MarketDataMode = "LIVE_TOSS" | "PUBLIC_DELAYED" | "PUBLIC_KRX" | "SHADOW";
export type JevAction = "BUY" | "ROTATE" | "HOLD" | "NEUTRAL" | "RISK_OFF" | "SELL";
export const WATCHLIST_ALERT_LEVELS = ["NONE", "WATCH", "WARN", "ALERT", "ROTATE"] as const;
export type WatchlistAlertLevel = (typeof WATCHLIST_ALERT_LEVELS)[number];
export type HoldingKind = "HOLDING" | "WATCH";

/** GET /api/snapshot | get_initial_snapshot */
export interface SnapshotResponse {
  ok: boolean;
  ts_ms: number;
  phase: MarketPhase;
  kst_phase: string;
  dart_fresh_sec: number | null;
  dart_fail_closed: boolean;
  dart_fresh?: boolean;
  market_data_mode?: MarketDataMode;
  picks_revision?: number | string;
  cells: CellView[];
  picks: RecommendedPickView[];
  holdings: WatchlistHoldingView[];
  connectors_summary: ConnectorsSummary;
  // ── Wave 4 optional payload (SnapshotPayload 계약과 동일 필드) ──
  live_items_ingested?: number;
  quality_summary?: { total: number; grade_a: number; grade_b: number; avg_score: number };
  playbooks?: HoldingPlaybook[];
  jarvis_briefing?: JarvisCommandBriefing;
  breaking_flashes?: BreakingFlashVerdict[];
  sector_desk?: PromisingSectorDeskReport;
  global_money_flow?: GlobalMoneyFlowView;
  kospi_prime_picks?: SectorStockDeskItem[];
  hourly_situation?: HourlySituationResponse;
  regular_session_open?: boolean;
}

export type AccountStatus = "unconfigured" | "checking" | "connected" | "limited" | "offline" | "error";

export type TossConnectionIssue =
  | "toss_ip_not_allowed"
  | "toss_auth_failed"
  | "toss_account_not_found"
  | "toss_account_selection_required"
  | "service_restart_required"
  | "credential_connect_failed";

export interface AccountSummaryView {
  keysConfigured?: boolean;
  status: AccountStatus;
  asOf: string | null;
  cashBalanceKrw: string | null;
  totalValuationKrw: string | null;
  unrealizedPnlKrw: string | null;
  returnPct: string | null;
  currencyScope: "KRW_POSITIONS" | "KRW_CONVERTED_POSITIONS" | null;
  unavailableReason?: string;
  connectionIssue?: TossConnectionIssue;
  cashUnavailableReason?: string;
  missingNames?: string[];
  regularSessionOpen?: boolean;
  canConfigureInApp?: boolean;
}

export interface TossSessionCredentials {
  client_id: string;
  client_secret: string;
  account_seq?: string;
}

export interface RotationRow {
  sectorKey: string;
  labelKo: string;
  metric?: number;
  unit?: string;
  marketScope?: string;
  investorScope?: string;
  observedAt?: string;
  sourceIds?: string[];
  windowIds?: string[];
}

export interface VerifiedBlueChipView {
  ticker: string;
  traceCells: string[];
}

export interface GlobalMoneyFlowView {
  sessionDateKst: string;
  asOf: string | null;
  regime: MarketRegime | null;
  headlineKo: string | null;
  basis: "net-flow" | "signal" | "unavailable";
  coveredWindows: string[];
  inflow: RotationRow[];
  outflow: RotationRow[];
  verifiedTopPicks?: VerifiedBlueChipView[];
}

export type CellCollectionStatus = "VERIFIED_LIVE" | "ERROR";

export type HighlightTier = "PRIME_VALUE_VOLUME" | "SECTOR_LEADER" | "WAIT_PULLBACK" | "MINE_BLOCKED";
export type SectorMembership = "PRIMARY" | "CATALYST_LINKED";

export interface ShieldBudgetPreview {
  budget_krw: number;
  max_shares: number;
  invested_krw: number;
  max_loss_krw: number;
  expected_target_profit_krw: number;
  budget_loss_pct: number;
}

export interface DownsideShieldPlan {
  safe_entry_price_krw: number;
  support_price_krw: number;
  stop_loss_price_krw: number;
  target_price_krw: number;
  secondary_target_price_krw: number;
  max_loss_per_share_krw: number;
  reward_per_share_krw: number;
  max_loss_pct: number;
  upside_pct: number;
  secondary_upside_pct: number;
  risk_reward_ratio: number;
  tick_size_krw: number;
  is_etf: boolean;
  is_chase_capped: boolean;
  entry_blocked: boolean;
  suggested_qty_for_100k_risk: number;
  sample_100k: ShieldBudgetPreview;
  sample_500k: ShieldBudgetPreview;
  sample_1m: ShieldBudgetPreview;
  shield_strategy_ko: string;
}

export interface SectorStockDeskItem {
  ticker: string;
  name_ko: string;
  kind: string;
  market?: string;
  is_kospi200?: boolean;
  is_common_stock?: boolean;
  is_preferred?: boolean;
  quote_is_live?: boolean;
  is_etf: boolean;
  primary_sector_window: string;
  membership: SectorMembership;
  is_primary_member: boolean;
  is_held: boolean;
  highlight_tier: HighlightTier;
  last_price: number;
  change_pct: number;
  volume: number;
  avg_volume_20d: number;
  volume_ratio_20d: number;
  sma_20: number;
  sma20_gap_pct: number;
  fifty_two_week_high: number;
  fifty_two_week_low: number;
  swing_low_20d: number;
  swing_low_60d: number;
  fifty_two_week_discount_pct: number;
  range_pos_20d: number;
  atr_14_pct: number;
  volume_score: number;
  undervaluation_score: number;
  value_volume_score: number;
  bullish_heat: number;
  lit_bullish_cells: string[];
  alerting_risk_cells: string[];
  mine_block_reason_ko: string | null;
  highlight_reason_ko: string;
  downside_shield: DownsideShieldPlan | null;
}

export interface SectorProspectSummary {
  sector_id: string;
  sector_name_ko: string;
  rank: number;
  prospect_score: number;
  is_top_sector: boolean;
  is_active_sector: boolean;
  heat_component: number;
  source_u_component: number;
  shift_1h_component: number;
  value_volume_component: number;
  risk_penalty_multiplier: number;
  independent_sources_u: number;
  delta_score_1h: number;
  bias_1h: string;
  lit_bullish_cells: string[];
  alerting_risk_cells: string[];
  prime_value_volume_count: number;
  primary_constituent_count: number;
  catalyst_linked_count: number;
  constituent_count: number;
  thesis_ko: string;
}

export interface DeskSellAlertItem {
  ticker: string;
  name_ko: string;
  action: string;
  urgency: string;
  pnl_pct: number | null;
  stop_loss_ref: number | null;
  take_profit_1_ref: number | null;
  alert_level: string;
  reason_ko: string;
}

export interface PromisingSectorDeskReport {
  generated_at: string;
  kst_phase: string;
  regime: MarketRegime;
  dart_fresh: boolean;
  entry_allowed: boolean;
  entry_block_reason_ko: string | null;
  top_sector_id: string;
  active_sector_id: string;
  sectors: SectorProspectSummary[];
  active_sector_stocks: SectorStockDeskItem[];
  prime_value_volume_picks: SectorStockDeskItem[];
  kospi_prime_picks?: SectorStockDeskItem[];
  sell_desk_alerts: DeskSellAlertItem[];
  read_only_notice_ko: string;
}

export interface TossOrderReadiness {
  keys_configured?: boolean;
  connection_error_code?: TossConnectionIssue;
  enabled: boolean;
  has_trading_scope: boolean;
  account_bound: boolean;
  reason: string;
  missing_env_keys: string[];
  regular_session_open?: boolean;
  account_summary?: AccountSummaryView;
  cash_buying_power?: string;
  sellable_quantity?: string;
}

export type OrderSide = "BUY" | "SELL";
export type OrderType = "LIMIT" | "MARKET";

export interface ManualOrderConfirmation {
  user_confirmed: true;
  confirmed_at_ms: number;
  client_order_id: string;
}

export interface ManualOrderRequest extends ManualOrderConfirmation {
  symbol: string;
  side: OrderSide;
  order_type: OrderType;
  time_in_force: "DAY";
  quantity: string;
  price?: string;
  high_value_acknowledged: boolean;
  downside_acknowledged: boolean;
}

export interface ManualOrderReceipt {
  order_id: string;
  client_order_id?: string;
}

export interface SessionOrder extends ManualOrderReceipt {
  symbol: string;
  side: OrderSide;
  quantity: string;
  cancelled?: boolean;
}

export interface CellView {
  cell_id: string; // "C01-01" .. "C10-10"
  u: number; // 독립 출처 수
  k: number; // 교차 창 수
  v5m: number; // 5분 신규 합류 속보률
  polarity: number; // [-1.0, +1.0]
  attention_score: number; // [0, 1]
  w_pin: number; // 0.0 | 1.0 | 2.0
  active: boolean;
  collection_status?: CellCollectionStatus;
  error_reason_code?: string | null;
  collection_error?: string | null;
  error_reason_ko?: string | null;
  error_detail_ko?: string | null;
  verified_sources?: string[];
  last_verified_at?: string | null;
}

export type CellPresentation =
  | { kind: "live-active"; view: CellView; meterPct: number }
  | { kind: "live-quiet"; view: CellView }
  | { kind: "error"; keyword: "IP" | "키" | "끊김" | "지연" | "수집"; detailKo: string }
  | { kind: "unavailable"; label: "확인 중" | "연결 대기" | "출처 대기" | "검증 대기" | "키 대기"; detailKo: string };

export interface CellCounts {
  normal: number;
  error: number;
  unavailable: number;
}

/** GET /api/picks?date=YYYYMMDD | get_recommended_picks */
export interface PicksResponse {
  ok: boolean;
  pick_date: string; // YYYYMMDD
  picks: RecommendedPickView[];
}

export interface RecommendedPickView {
  mine_cells_clear?: boolean;
  dart_fresh?: boolean;
  evidence_mode?: string;
  rank: number; // 1..3
  ticker: string;
  name_ko: string;
  jev_verdict: JevAction;
  cause_cells: string[]; // 원인 셀 (TRACE FLOW 점등 대상)
  risk_cells: string[]; // 위험 셀 (붉은 점선 경계)
  ref_entry: number | null; // 참고 진입가 (주문 아님)
  ref_target: number | null; // 참고 목표가
  ref_stop: number | null; // 참고 손절가
  score: number;
  reasoning_ko?: string | null; // 추천 근거 요약 (선택)
  // ── Wave 4: 정보 품질 메타 (선택) ──
  quality_score?: number; // 0..100 정보 품질 점수
  quality_grade?: string; // "A" | "B" | "C" …
  independent_sources_u?: number; // 독립 출처 수 (U)
  cross_window_k?: number; // 교차 창 수 (K)
  official_source_backed?: boolean; // T0 공식 출처 근거 여부
}

/** GET /api/trace/:code | trace_ticker */
export interface TraceResponse {
  ok: boolean;
  ticker: string;
  name_ko: string;
  cause_cells: string[];
  risk_cells: string[];
  flows: TraceFlowView[];
}

export interface TraceFlowView {
  from_cell: string;
  weight: number; // 굵기 ∝ U
  speed_ms: number; // 속도 ∝ V5m
  polarity: number;
  collection_status?: string;
  collectionStatus?: string;
  verified?: boolean;
}

/** POST /api/pin | set_cell_pin */
export interface PinResponse {
  ok: boolean;
  cell_id: string;
  w_pin: number;
  recalculated_picks_count: number;
  cells?: CellView[];
  picks?: RecommendedPickView[];
}

/** POST /api/focus-holding | set_focus_holding */
export interface FocusHoldingResponse {
  ok: boolean;
  ticker: string;
  risk_cells: string[];
}

/** GET /api/watchlist | get_watchlist */
export interface WatchlistResponse {
  ok: boolean;
  holdings: WatchlistHoldingView[];
}

export interface WatchlistHoldingView {
  id: string;
  ticker: string;
  name_ko: string;
  is_focus: boolean;
  active: boolean;
  risk_cells: string[];
  alert_level: WatchlistAlertLevel;
  alert_message_ko: string | null;
  kind?: HoldingKind;
  avg_price?: number | null;
  quantity?: number | null;
  notes?: string | null;
}

export interface HoldingInput {
  ticker: string;
  name_ko: string;
  kind: HoldingKind;
  avg_price?: number;
  quantity?: number;
  notes?: string;
}

/** POST /api/watchlist | upsert_watchlist_holding */
export interface UpsertHoldingResponse {
  ok: boolean;
  id: string;
  ticker: string;
  risk_cells: string[];
  alert_level: WatchlistHoldingView["alert_level"];
  name_ko?: string;
}

/** DELETE /api/watchlist/:id | remove_watchlist_holding */
export interface RemoveHoldingResponse {
  ok: boolean;
  id: string;
  active: boolean;
}

/** GET /api/health/connectors | get_connector_health */
export interface ConnectorHealthResponse {
  ok: boolean;
  dart_last_ok_at: string | null;
  dart_fail_closed: boolean;
  connectors: ConnectorHealthEntry[];
}

export interface ConnectorHealthEntry {
  site_id: string;
  category: string; // C01..C10
  domain: string;
  protocol: string;
  tier: string; // T0_OFFICIAL_WS 등
  circuit_state: "CLOSED" | "OPEN" | "HALF_OPEN";
  latency_ms: number | null;
  token_bucket: { capacity: number; remaining: number; refill_per_min: number };
  env_keys_ok: boolean; // .env 키 존재 여부
  missing_env_keys: string[];
}

/** GET /api/scorecard | get_forward_scorecard */
export interface ScorecardResponse {
  ok: boolean;
  summary: {
    total_scored: number;
    hits: JevHitMiss;
    misses: JevHitMiss;
    hit_rate_pct: number;
    avg_return_pct: number;
    cumulative_return_pct: number;
  };
  daily_records: DailyScoreRecord[];
  scored_rows?: ScoredPickRow[];
}

export interface ScoredPickRow {
  date: string;
  ticker: string;
  jev_action: JevAction;
  hit: boolean | null;
}

export interface JevHitMiss {
  buy: number;
  rotate: number;
  risk_off: number;
  sell?: number;
  hold?: number;
  neutral?: number;
}

export interface DailyScoreRecord {
  date: string; // YYYYMMDD
  picks_count: number;
  scored_count?: number;
  hits: number;
  misses: number;
  hit_rate_pct: number;
  avg_return_pct: number;
  cumulative_return_pct: number;
}

/** POST /api/replay/trigger | trigger_shadow_cycle */
export interface ShadowCycleResponse {
  ok: boolean;
  ingested_items: number;
  dirty_count: number;
  picks_count: number;
  snapshot?: SnapshotResponse;
}

/** WS /ws | cockpit:tick — dirty_cells는 문자열 id 또는 서버 DirtyCellDto 듀얼 포맷. */
export interface TickMessage {
  type: "cockpit:tick";
  tick_seq: number;
  ts_ms: number;
  kst_phase: string;
  dart_fail_closed?: boolean;
  market_data_mode?: MarketDataMode;
  dart_fresh?: boolean;
  dart_age_sec?: number | null;
  picks_revision?: number | string;
  ingested_count?: number;
  dirty_cells: (string | Record<string, unknown>)[];
  watchlist_alert: {
    ticker: string;
    level: string;
    message_ko: string | null;
  } | null;
  picks_ref: string;
  picks_count?: number;
  connectors_summary?: ConnectorsSummary;
  jarvis_briefing?: JarvisCommandBriefing;
  breaking_flashes?: BreakingFlashVerdict[];
  global_money_flow?: GlobalMoneyFlowView;
  regular_session_open?: boolean;
}

export interface JarvisCommandBriefing {
  generated_at: string;
  kst_phase: string;
  market_data_mode: string;
  regime: string;
  world_headline_ko: string;
  buy_directive_ko: string;
  sell_directive_ko: string;
  top_buy_ticker: string | null;
  urgent_sell_tickers: string[];
  active_flash_count: number;
  read_only_notice_ko: string;
}

export interface FlashStockSelection {
  ticker: string;
  name_ko: string;
  action: "BUY_CANDIDATE" | "SELL_HELD" | "AVOID_ENTRY";
  is_direct_mention: boolean;
  is_held: boolean;
  is_mine: boolean;
  current_price: number | null;
  entry_guide: number | null;
  take_profit_guide: number | null;
  stop_loss_guide: number | null;
  reason_ko: string;
  matched_cells: string[];
}

export interface BreakingFlashVerdict {
  flash_id: string;
  published_at: string;
  site_id: string;
  source_domain: string;
  category: string;
  title: string;
  url: string;
  polarity: number;
  quality_grade: string;
  quality_score: number;
  matched_cells: string[];
  urgency: string;
  jarvis_verdict_ko: string;
  buy_candidates: FlashStockSelection[];
  sell_avoid_candidates: FlashStockSelection[];
}

/** GET /api/breaking */
export interface BreakingFlashesResponse {
  ok: boolean;
  breaking_flashes: BreakingFlashVerdict[];
  jarvis_briefing?: JarvisCommandBriefing;
}

/** 커넥터 요약 (스냅샷 헤더용). */
export interface ConnectorsSummary {
  total: number;
  ok: number;
  degraded: number;
  waiting_key: number;
  verified_live_ok?: number;
  cells_error_count?: number;
  error_count?: number;
  open_circuit_count?: number;
  error_sites?: ConnectorErrorSite[];
  error_sites_omitted?: number;
  newest_success_at?: string | null;
  newest_success_age_sec?: number | null;
  max_success_age_sec?: number | null;
  by_window?: Record<string, WindowHealthSummary>;
}

export interface WindowHealthSummary {
  total: number;
  ok: number;
  verified_live_ok: number;
  error_count: number;
  waiting_key: number;
  status: "verified" | "pending" | "error" | "quote";
}

export interface ConnectorErrorSite {
  site_id: string;
  category: string;
  circuit_state: string;
  consecutive_failures: number;
  last_failure_at: string | null;
}

// ── Wave 4: 종합상황실 (정세 변화 1H · 보유종목 대응책 · 셀 원천 근거) ──

/** MarketRegime — 1H 정세 국면. */
export type MarketRegime = "RISK_ON" | "NEUTRAL" | "CAUTION" | "RISK_OFF";

/** 셀 원천 근거 헤드라인 (GET /api/cells/:id/evidence). */
export interface EvidenceHeadline {
  site_id: string;
  title: string;
  url: string;
  published_at: string | null;
  route_tier: string; // T0_OFFICIAL_REST 등
  quality_score: number; // 0..100
  polarity: number; // [-1.0, +1.0]
}

/** 1H 정세 셀 변화 항목. */
export interface CellDeltaItem {
  cell_id: string;
  title_ko: string;
  prev_score: number;
  curr_score: number;
  prev_polarity: number;
  curr_polarity: number;
  reason_ko: string;
}

/** 섹터(카테고리 창) 모멘텀 이동. */
export interface SectorShift {
  category: string; // C01..C10
  avg_score: number;
  delta_score: number;
  bias: "UP" | "DOWN" | "FLAT";
}

/** GET /api/situation/hourly | get_hourly_situation 단일 스냅샷. */
export interface HourlySituationSnapshot {
  checked_at: string; // ISO 8601
  kst_hour_bucket: string; // "HH:00"
  regime: MarketRegime;
  prev_regime: MarketRegime | null;
  regime_changed: boolean;
  lit_cells_count: number;
  avg_quality_score: number; // 0..100
  newly_lit: CellDeltaItem[];
  cooled_cells: CellDeltaItem[];
  polarity_flipped: CellDeltaItem[];
  sector_shifts: SectorShift[];
  holding_alerts_ko: string[];
  top_evidence: EvidenceHeadline[];
  summary_ko: string;
}

/** GET /api/situation/hourly | get_hourly_situation 응답. */
export interface HourlySituationResponse {
  ok: boolean;
  latest: HourlySituationSnapshot | null;
  history: Array<
    Pick<
      HourlySituationSnapshot,
      "checked_at" | "kst_hour_bucket" | "regime" | "regime_changed" | "summary_ko"
    > & { lit_cells_count?: number; avg_quality_score?: number }
  >;
}

/** POST /api/situation/check | trigger_hourly_check 응답. */
export interface HourlyCheckResponse {
  ok: boolean;
  situation: HourlySituationSnapshot | null;
  history?: HourlySituationResponse["history"];
}

/** 보유종목 대응책 액션 등급. */
export type PlaybookAction =
  | "HOLD_TREND" // 추세 유지
  | "TAKE_PROFIT_PART" // 분할 익절
  | "RISK_CAUTION" // 리스크 경계
  | "STOP_LOSS_WARN" // 손절 경고
  | "REPLACE_REVIEW"; // 교체 검토

/** GET /api/holdings/playbooks | get_holding_playbooks 항목. */
export interface HoldingPlaybook {
  holding_id: string;
  ticker: string;
  name_ko: string;
  kind: "HOLDING" | "WATCH" | string;
  avg_entry_price: number | null;
  current_price_ref: number | null;
  quantity: number | null;
  pnl_pct: number | null;
  action: PlaybookAction | string;
  urgency: "LOW" | "MEDIUM" | "HIGH" | string;
  stop_loss_ref: number | null;
  take_profit_1_ref: number | null;
  take_profit_2_ref: number | null;
  alert_level: "NONE" | "WATCH" | "ALERT" | "ROTATE" | string;
  risk_cells_alerting: string[];
  bullish_cells_lit: string[];
  hourly_situation_impact_ko: string;
  invalidation_triggers_ko: string[];
  action_steps_ko: string[];
  evidence_headlines: EvidenceHeadline[];
  replace_candidate: { ticker: string; name_ko: string; reason_ko: string; confidence?: number } | null;
  read_only_notice_ko: string;
}

/** SnapshotPayload(Wave 4 확장) — 스냅샷에 실려올 수 있는 optional 메타. */
export interface SnapshotPayload {
  live_items_ingested?: number;
  quality_summary?: {
    total: number;
    grade_a: number;
    grade_b: number;
    avg_score: number;
  };
  playbooks?: HoldingPlaybook[];
}
