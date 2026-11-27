/**
 * 백엔드 JSON/Tauri IPC 계약 (작업 지시 "정확한 백엔드 JSON / Tauri IPC 계약" 1:1).
 * Tauri 명령어와 REST 경로·응답 필드를 모두 이 타입으로 고정한다.
 */

import type { MarketPhase } from "../data/cells";

/** GET /api/snapshot | get_initial_snapshot */
export interface SnapshotResponse {
  ok: boolean;
  ts_ms: number;
  phase: MarketPhase;
  kst_phase: string;
  dart_fresh_sec: number | null;
  dart_fail_closed: boolean;
  cells: CellView[];
  picks: RecommendedPickView[];
  holdings: WatchlistHoldingView[];
  connectors_summary: ConnectorsSummary;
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
  jev_verdict: "BUY" | "ROTATE" | "HOLD" | "NEUTRAL" | "RISK_OFF";
  cause_cells: string[]; // 원인 셀 (TRACE FLOW 점등 대상)
  risk_cells: string[]; // 위험 셀 (붉은 점선 경계)
  ref_entry: number | null; // 참고 진입가 (주문 아님)
  ref_target: number | null; // 참고 목표가
  ref_stop: number | null; // 참고 손절가
  score: number;
  reasoning_ko?: string | null; // 추천 근거 요약 (선택)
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
  alert_level: "NONE" | "WATCH" | "ALERT" | "ROTATE";
  alert_message_ko: string | null;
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
}

export interface JevHitMiss {
  buy: number;
  rotate: number;
  risk_off: number;
}

export interface DailyScoreRecord {
  date: string; // YYYYMMDD
  picks_count: number;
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
}

/** WS /ws | cockpit:tick — dirty_cells는 문자열 id 또는 서버 DirtyCellDto 듀얼 포맷. */
export interface TickMessage {
  type: "cockpit:tick";
  tick_seq: number;
  ts_ms: number;
  kst_phase: string;
  dart_fail_closed: boolean;
  dirty_cells: (string | Record<string, unknown>)[];
  watchlist_alert: {
    ticker: string;
    level: "NONE" | "WATCH" | "ALERT" | "ROTATE" | string;
    message_ko: string | null;
  } | null;
  picks_ref: string;
}

/** 커넥터 요약 (스냅샷 헤더용). */
export interface ConnectorsSummary {
  total: number;
  ok: number;
  degraded: number;
  waiting_key: number;
}
