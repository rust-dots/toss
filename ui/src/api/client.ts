/**
 * 통합 API 클라이언트.
 * - Tauri: window.__TAURI_INTERNALS__ 감지 → invoke + listen("cockpit:tick")
 * - REST/WS 폴백: http://127.0.0.1:8787 + ws://127.0.0.1:8787/ws
 * - 둘 다 실패: 읽기 전용 오프라인 데모 폴백 (오프라인 배지 표시)
 */

import type {
  CockpitTick,
  MarketPhase,
} from "../data/cells";
import type {
  CellView,
  ConnectorHealthResponse,
  ConnectorsSummary,
  FocusHoldingResponse,
  PicksResponse,
  PinResponse,
  RemoveHoldingResponse,
  ScorecardResponse,
  ShadowCycleResponse,
  SnapshotResponse,
  TickMessage,
  TraceResponse,
  UpsertHoldingResponse,
  WatchlistHoldingView,
  WatchlistResponse,
} from "./types";

const REST_BASE = "http://127.0.0.1:8787";
const WS_URL = "ws://127.0.0.1:8787/ws";
const TAURI_TICK_EVENT = "cockpit:tick";

export type TransportKind = "tauri" | "rest" | "offline";

export interface TransportStatus {
  kind: TransportKind;
  /** 서버/IPC 미연결로 내장 데모 데이터로 동작 중인지. */
  offline: boolean;
  detail: string;
}

export interface DemotedCell {
  cellId: string;
  weight: number;
  picksCount: number;
}

interface ApiDeps {
  fetchFn: typeof fetch;
  now: () => number;
  hasTauri: () => boolean;
  tauriInvoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  tauriListen: (event: string, handler: (ev: { payload: unknown }) => void) => Promise<() => void>;
  wsFactory: (url: string) => WebSocketLike;
}

export interface WebSocketLike {
  close(): void;
  readyState: number;
  onopen: ((ev?: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onerror: ((ev?: unknown) => void) | null;
  onclose: ((ev?: unknown) => void) | null;
}

const defaultDeps: ApiDeps = {
  fetchFn: (...a) => fetch(...a),
  now: () => Date.now(),
  hasTauri: () =>
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>),
  tauriInvoke: async (cmd, args) => {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke(cmd, args) as Promise<never>;
  },
  tauriListen: async (event, handler) => {
    const { listen } = await import("@tauri-apps/api/event");
    return listen(event, handler);
  },
  wsFactory: (url) => new WebSocket(url) as unknown as WebSocketLike,
};

export class ApiClient {
  private readonly d: ApiDeps;
  private ws: WebSocketLike | null = null;
  private wsRetryTimer: ReturnType<typeof setTimeout> | null = null;
  private wsRetryDelayMs = 3000;
  private closed = false;

  constructor(deps: Partial<ApiDeps> = {}) {
    this.d = { ...defaultDeps, ...deps };
  }

  get transport(): TransportKind {
    if (this.d.hasTauri()) return "tauri";
    return "rest";
  }

  private isTauri(): boolean {
    return this.d.hasTauri();
  }

  // ---- 저수준 ----

  private async invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    return this.d.tauriInvoke<T>(cmd, args);
  }

  private async rest<T>(path: string, init?: RequestInit): Promise<T> {
    const res = await this.d.fetchFn(`${REST_BASE}${path}`, {
      headers: { Accept: "application/json" },
      ...init,
    });
    if (!res.ok) throw new Error(`REST ${path} → HTTP ${res.status}`);
    return (await res.json()) as T;
  }

  private async both<T>(cmd: string, path: string, init?: RequestInit): Promise<T> {
    if (this.isTauri()) {
      return this.invoke<T>(cmd, argsFor(init?.body as string | undefined));
    }
    return this.rest<T>(path, init);
  }

  // ---- 계약 메서드 (Tauri cmd | REST) ----

  async getInitialSnapshot(): Promise<SnapshotResponse> {
    return this.both<SnapshotResponse>("get_initial_snapshot", "/api/snapshot");
  }

  async getRecommendedPicks(date: string): Promise<PicksResponse> {
    if (this.isTauri()) return this.invoke<PicksResponse>("get_recommended_picks", { date });
    return this.rest<PicksResponse>(`/api/picks?date=${encodeURIComponent(date)}`);
  }

  async traceTicker(code: string): Promise<TraceResponse> {
    if (this.isTauri()) return this.invoke<TraceResponse>("trace_ticker", { code });
    return this.rest<TraceResponse>(`/api/trace/${encodeURIComponent(code)}`);
  }

  async setCellPin(cellId: string, weight: number): Promise<PinResponse> {
    return this.both<PinResponse>("set_cell_pin", "/api/pin", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ cell_id: cellId, weight }),
    });
  }

  async setFocusHolding(code: string): Promise<FocusHoldingResponse> {
    return this.both<FocusHoldingResponse>("set_focus_holding", "/api/focus-holding", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code }),
    });
  }

  async getWatchlist(): Promise<WatchlistResponse> {
    return this.both<WatchlistResponse>("get_watchlist", "/api/watchlist");
  }

  async upsertWatchlistHolding(
    holding: Pick<WatchlistHoldingView, "ticker" | "name_ko">,
  ): Promise<UpsertHoldingResponse> {
    return this.both<UpsertHoldingResponse>("upsert_watchlist_holding", "/api/watchlist", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ticker: holding.ticker, name_ko: holding.name_ko }),
    });
  }

  async removeWatchlistHolding(id: string): Promise<RemoveHoldingResponse> {
    if (this.isTauri()) return this.invoke<RemoveHoldingResponse>("remove_watchlist_holding", { id });
    return this.rest<RemoveHoldingResponse>(`/api/watchlist/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
  }

  async getConnectorHealth(): Promise<ConnectorHealthResponse> {
    return this.both<ConnectorHealthResponse>("get_connector_health", "/api/health/connectors");
  }

  async getForwardScorecard(): Promise<ScorecardResponse> {
    return this.both<ScorecardResponse>("get_forward_scorecard", "/api/scorecard");
  }

  async triggerShadowCycle(scenario?: string): Promise<ShadowCycleResponse> {
    return this.both<ShadowCycleResponse>("trigger_shadow_cycle", "/api/replay/trigger", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(scenario ? { scenario } : {}),
    });
  }

  // ---- 실시간 틱 ----

  /**
   * cockpit:tick 구독. Tauri 이벤트 또는 WS 폴백. 성공 시 unsubscribe 함수 반환.
   * WS 실패/끊김 시 지수 백오프 재시도하며, 계속 실패해도 throw하지 않는다(오프라인 폴백).
   */
  subscribeTick(onTick: (tick: TickMessage) => void, onOffline: () => void): () => void {
    if (this.isTauri()) {
      let unsub: (() => void) | null = null;
      let cancelled = false;
      this.d
        .tauriListen(TAURI_TICK_EVENT, (ev) => {
          const t = normalizeTick(ev.payload);
          if (t) onTick(t);
        })
        .then((u) => {
          if (cancelled) u();
          else unsub = u;
        })
        .catch(() => onOffline());
      return () => {
        cancelled = true;
        unsub?.();
      };
    }

    // REST 모드: WS 폴백
    const connect = (): void => {
      if (this.closed) return;
      let ws: WebSocketLike;
      try {
        ws = this.d.wsFactory(WS_URL);
      } catch {
        onOffline();
        this.scheduleWsRetry(connect);
        return;
      }
      this.ws = ws;
      ws.onopen = () => {
        this.wsRetryDelayMs = 3000;
      };
      ws.onmessage = (ev) => {
        try {
          const parsed: unknown = typeof ev.data === "string" ? JSON.parse(ev.data) : ev.data;
          const t = normalizeTick(parsed);
          if (t) onTick(t);
        } catch {
          // malformed frame 무시
        }
      };
      ws.onerror = () => onOffline();
      ws.onclose = () => {
        this.ws = null;
        onOffline();
        this.scheduleWsRetry(connect);
      };
    };
    connect();
    return () => {
      this.closed = true;
      if (this.wsRetryTimer) clearTimeout(this.wsRetryTimer);
      this.ws?.close();
      this.ws = null;
    };
  }

  private scheduleWsRetry(connect: () => void): void {
    if (this.closed || this.wsRetryTimer) return;
    this.wsRetryTimer = setTimeout(() => {
      this.wsRetryTimer = null;
      connect();
    }, this.wsRetryDelayMs);
    this.wsRetryDelayMs = Math.min(this.wsRetryDelayMs * 2, 30000);
  }

  /** 틱의 dirty_cells를 현재 셀 상태에 병합한다(4Hz 미만 diff, 설계서 §5.6-5). */
  mergeDirtyCells(current: Map<string, CellView>, tick: TickMessage): Map<string, CellView> {
    const merged = new Map(current);
    for (const cellId of tick.dirty_cells) {
      const prev = merged.get(cellId);
      merged.set(cellId, {
        cell_id: cellId,
        u: prev?.u ?? 0,
        k: prev?.k ?? 0,
        v5m: prev?.v5m ?? 0,
        polarity: prev?.polarity ?? 0,
        attention_score: prev ? Math.min(1, prev.attention_score + 0.1) : 0.1,
        w_pin: prev?.w_pin ?? 1.0,
        active: true,
      });
    }
    return merged;
  }
}

function argsFor(body?: string): Record<string, unknown> {
  if (body == null) return {};
  try {
    return JSON.parse(body) as Record<string, unknown>;
  } catch {
    return {};
  }
}

export function normalizeTick(raw: unknown): TickMessage | null {
  if (raw == null || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (r.type !== "cockpit:tick") return null;
  const tick = r as unknown as CockpitTick;
  return {
    type: "cockpit:tick",
    tick_seq: num(tick.tick_seq) ?? 0,
    ts_ms: num(tick.ts_ms) ?? Date.now(),
    kst_phase: str(tick.kst_phase) ?? "PRE_OPEN",
    dart_fail_closed: Boolean(tick.dart_fail_closed),
    dirty_cells: Array.isArray(tick.dirty_cells) ? tick.dirty_cells.map(String) : [],
    watchlist_alert: tick.watchlist_alert ?? null,
    picks_ref: str(tick.picks_ref) ?? "",
  };
}

function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}
function str(v: unknown): string | null {
  return typeof v === "string" ? v : null;
}

/** YYYYMMDD (KST 기준, 오프라인 데모 폴백용). */
export function kstDateToday(now: () => number = () => Date.now()): string {
  const kst = new Date(now() + 9 * 3600 * 1000);
  const y = kst.getUTCFullYear();
  const m = String(kst.getUTCMonth() + 1).padStart(2, "0");
  const d = String(kst.getUTCDate()).padStart(2, "0");
  return `${y}${m}${d}`;
}

/** KST HH:MM:SS 표시용. */
export function kstClock(tsMs: number): string {
  const kst = new Date(tsMs + 9 * 3600 * 1000);
  const p = (n: number): string => String(n).padStart(2, "0");
  return `${p(kst.getUTCHours())}:${p(kst.getUTCMinutes())}:${p(kst.getUTCSeconds())}`;
}

/** 현재 KST 시각 → 시장 페이즈 추정 (오프라인 폴백용). */
export function phaseFromKstClock(clock: string): MarketPhase {
  const [h, m] = clock.split(":").map((x) => parseInt(x, 10));
  const mins = h * 60 + (m || 0);
  if (mins < 8 * 60 + 45) return "PRE_OPEN";
  if (mins < 15 * 60 + 10) return "ACTIVE";
  if (mins < 15 * 60 + 20) return "LOCKED";
  if (mins < 15 * 60 + 35) return "EOD_FLAT";
  return "SCORED";
}

/** 오프라인 데모 배지 문구. */
export function offlineBadgeText(status: TransportStatus): string {
  return status.kind === "offline" ? "OFFLINE DEMO (읽기 전용)" : status.kind.toUpperCase();
}

export type { ConnectorsSummary, WatchlistHoldingView };
