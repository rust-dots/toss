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
}

/** GET /api/picks?date=YYYYMMDD | get_recommended_picks */
export interface PicksResponse {
  ok: boolean;
  pick_date: string; // YYYYMMDD
  picks: RecommendedPickView[];
}

export interface RecommendedPickView {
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
  dart_fail_closed: boolean;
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
  jarvis_briefing?: JarvisCommandBriefing;
  breaking_flashes?: BreakingFlashVerdict[];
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
