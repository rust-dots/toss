/**
 * 통합 API 클라이언트.
 * - Tauri: window.__TAURI_INTERNALS__ 감지 → invoke + listen("cockpit:tick")
 * - REST/WS 폴백: same-origin /api (Tauri webview·포트 5173 이외) 또는
 *   Vite 개발 서버/비브라우저 환경에서 http://127.0.0.1:8787
 * - 둘 다 실패: 읽기 전용 오프라인 데모 폴백 (오프라인 배지 표시)
 *
 * 백엔드 응답(Canonical JSON)과 UI 뷰 모델 사이의 필드 정규화 어댑터가
 * 여기서 한 곳에만 산다(normalize*). 컴포넌트는 정규화된 타입만 본다.
 */

import type { MarketPhase } from "../data/cells";
import { WATCHLIST_ALERT_LEVELS } from "./types";
import type {
  BreakingFlashesResponse,
  BreakingFlashVerdict,
  CellDeltaItem,
  CellView,
  ConnectorHealthResponse,
  ConnectorsSummary,
  EvidenceHeadline,
  FlashStockSelection,
  FocusHoldingResponse,
  HoldingInput,
  HoldingPlaybook,
  HourlyCheckResponse,
  HourlySituationResponse,
  HourlySituationSnapshot,
  JarvisCommandBriefing,
  MarketRegime,
  MarketDataMode,
  ManualOrderConfirmation,
  ManualOrderReceipt,
  ManualOrderRequest,
  PicksResponse,
  PinResponse,
  PlaybookAction,
  PromisingSectorDeskReport,
  RemoveHoldingResponse,
  ScorecardResponse,
  SectorShift,
  SectorStockDeskItem,
  DownsideShieldPlan,
  ShadowCycleResponse,
  SnapshotResponse,
  TickMessage,
  TossOrderReadiness,
  AccountSummaryView,
  GlobalMoneyFlowView,
  RotationRow,
  TossSessionCredentials,
  TossConnectionIssue,
  TraceResponse,
  UpsertHoldingResponse,
  WatchlistHoldingView,
  WatchlistResponse,
} from "./types";

/** same-origin(/api/...) 사용 가능 여부: Tauri webview 또는 5173 이외 http 포트. */
function detectSameOrigin(): boolean {
  return (
    typeof window !== "undefined" &&
    window.location.protocol.startsWith("http") &&
    window.location.port !== "5173"
  );
}

const SAME_ORIGIN = detectSameOrigin();
const REST_BASE = SAME_ORIGIN ? "" : "http://127.0.0.1:8787";
const WS_URL = SAME_ORIGIN
  ? `${window.location.protocol === "https:" ? "wss://" : "ws://"}${window.location.host}/ws`
  : "ws://127.0.0.1:8787/ws";
const TAURI_TICK_EVENT = "cockpit:tick";
const TICK_RETRY_MIN_MS = 1500;
const TICK_RETRY_MAX_MS = 12000;
// Tauri has no listener-close event, and dirty-cell ticks can pause between updates.
const TAURI_TICK_SILENCE_MS = 120_000;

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

// Failed reads carry only the public connection state. A caller never receives the error body.
class AccountReadFailure extends Error {
  constructor(readonly account: AccountSummaryView) {
    super(account.connectionIssue ?? "account_read_failed");
  }
}

function failedAccount(raw: unknown): AccountSummaryView {
  const root = isRecord(raw) ? raw : {};
  const record = isRecord(root.readiness) ? { ...root, ...root.readiness } : root;
  const account = normalizeAccountSummary(record);
  const missing = record.error === "toss_keys_missing" || record.reason === "toss_keys_missing" || raw === "toss_keys_missing";
  return { ...EMPTY_ACCOUNT, status: missing ? "unconfigured" : "error", keysConfigured: account.keysConfigured ?? (missing ? false : undefined),
    missingNames: account.missingNames, connectionIssue: account.connectionIssue ?? normalizeTossConnectionIssue(raw) };
}

export class ApiClient {
  private readonly d: ApiDeps;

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
    if (!res.ok) {
      const body: unknown = await res.json().catch(() => null);
      const pathname = path.split("?")[0];
      if (pathname === "/api/v1/account/summary" || pathname === "/api/toss/order-readiness") {
        const account = failedAccount(body);
        if (account.keysConfigured !== undefined || account.connectionIssue || account.missingNames?.length)
          throw new AccountReadFailure(account);
        throw new Error("REST " + pathname + " → HTTP " + res.status);
      }
      if (path === "/api/v1/toss/credentials") {
        const issue = normalizeTossConnectionIssue(body);
        if (issue) throw new Error(issue);
      }
      if (isRecord(body) && typeof body.error === "string") throw new Error(body.error);
      throw new Error(`REST ${path} → HTTP ${res.status}`);
    }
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
    const raw = await this.both<unknown>("get_initial_snapshot", "/api/snapshot");
    return normalizeSnapshot(raw);
  }

  /** Tauri writes can fall back only when IPC proves the command was never dispatched. */
  private async sectorTransport(cmd: string, args: Record<string, unknown>, path: string, init?: RequestInit): Promise<unknown> {
    if (this.isTauri()) {
      try {
        return await this.invoke<unknown>(cmd, args);
      } catch (error) {
        if (!/^command [\w]+ not found\.?$/i.test(String(error))) throw error;
      }
    }
    return this.rest<unknown>(path, init);
  }

  async getSectorDesk(sector?: string): Promise<PromisingSectorDeskReport> {
    const path = sector ? `/api/sector-desk?sector=${encodeURIComponent(sector)}` : "/api/sector-desk";
    const raw = await this.sectorTransport("get_sector_desk", { sector }, path);
    assertResponseOk(raw, "sector_desk_failed");
    const desk = normalizeSectorDesk(raw);
    if (!desk) throw new Error("invalid_sector_desk");
    return desk;
  }

  get canConfigureTossSession(): boolean {
    return this.isTauri() || (typeof location !== "undefined" &&
      ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname));
  }

  async getAccountSummary(refresh = false): Promise<AccountSummaryView> {
    try {
      const path = refresh ? "/api/v1/account/summary?refresh=1" : "/api/v1/account/summary";
      const raw = await this.sectorTransport("get_account_summary", refresh ? { refresh: true } : {}, path, { cache: "no-store" });
      return isRecord(raw) && raw.ok === false ? failedAccount(raw) : normalizeAccountSummary(raw);
    } catch (error) {
      if (error instanceof AccountReadFailure) return error.account;
      if (isRecord(error) && !(error instanceof Error)) return failedAccount(error);
      if (String(error).endsWith("toss_keys_missing")) return normalizeAccountSummary({ error: "toss_keys_missing" });
      const issue = normalizeTossConnectionIssue(error);
      if (issue) return normalizeAccountSummary({ connection_error_code: issue });
      if (!/HTTP (?:404|405|501)$/.test(String(error))) throw error;
      const readiness = await this.getTossOrderReadiness();
      return readiness.account_summary ?? normalizeAccountSummary({
        status: readiness.connection_error_code ? "error" : readiness.missing_env_keys.length ? "unconfigured" : "limited",
        keys_configured: readiness.keys_configured,
        connection_error_code: readiness.connection_error_code,
        missing_env_keys: readiness.missing_env_keys,
        regular_session_open: readiness.regular_session_open,
      });
    }
  }

  async saveTossCredentials({ client_id, client_secret, account_seq }: TossSessionCredentials): Promise<AccountSummaryView | undefined> {
    if (!this.canConfigureTossSession) throw new Error("local_session_required");
    const seq = account_seq?.trim();
    if (seq && !isPositiveAccountSeq(seq)) throw new Error("invalid_credentials");
    const credentials = { client_id, client_secret, ...(seq ? { account_seq: seq } : {}) };
    try {
      const raw = this.isTauri()
        ? await this.invoke<unknown>("save_toss_credentials", credentials)
        : await this.rest<unknown>("/api/v1/toss/credentials", { ...orderPost(credentials), cache: "no-store" });
      const issue = normalizeTossConnectionIssue(raw);
      if (issue || (isRecord(raw) && raw.ok === false)) throw new Error(issue ?? "credential_connect_failed");
      if (isRecord(raw)) {
        if (raw.connected === false) return normalizeAccountSummary({ connection_error_code: "credential_connect_failed" });
        if (isRecord(raw.summary) || isRecord(raw.account_summary)) return normalizeAccountSummary(raw);
      }
    } catch (error) {
      const code = error instanceof Error ? error.message : String(error);
      const issue = normalizeTossConnectionIssue(error);
      if (issue) throw new Error(issue);
      if (/HTTP (?:404|405|501)$|^command save_toss_credentials not found\.?$/i.test(code))
        throw new Error("service_restart_required");
      throw new Error("credential_connect_failed");
    }
  }

  async getTossOrderReadiness(symbol?: string): Promise<TossOrderReadiness> {
    const path = symbol ? `/api/toss/order-readiness?symbol=${encodeURIComponent(symbol)}` : "/api/toss/order-readiness";
    let raw: unknown;
    try {
      raw = await this.sectorTransport("get_toss_order_readiness", { symbol }, path);
      if (isRecord(raw) && raw.ok === false) throw new AccountReadFailure(failedAccount(raw));
    } catch (error) {
      const account = error instanceof AccountReadFailure ? error.account : failedAccount(error);
      if (account.keysConfigured === undefined && !account.connectionIssue && !account.missingNames?.length) throw new Error("readiness_failed");
      return { enabled: false, account_bound: false, has_trading_scope: false, keys_configured: account.keysConfigured,
        reason: account.connectionIssue ?? "readiness_failed", missing_env_keys: account.missingNames ?? [],
        connection_error_code: account.connectionIssue, account_summary: account };
    }
    const r = orderRecord(raw, "readiness");
    return {
      keys_configured: savedKeys(r, isRecord(raw) ? raw : {}),
      connection_error_code: normalizeTossConnectionIssue(r) ?? normalizeTossConnectionIssue(raw),
      enabled: (r.enabled ?? r.ready) === true,
      has_trading_scope: r.has_trading_scope === true,
      account_bound: r.account_bound === true,
      reason: str(r.reason ?? r.status) ?? "",
      missing_env_keys: strArray(r.missing_env_keys ?? r.missing_keys) ?? [],
      ...(typeof r.regular_session_open === "boolean" ? { regular_session_open: r.regular_session_open } : {}),
      ...(isRecord(r.account_summary) ? { account_summary: normalizeAccountSummary({
        ...r, keys_configured: savedKeys(r, isRecord(raw) ? raw : {}),
        connection_error_code: normalizeTossConnectionIssue(r) ?? normalizeTossConnectionIssue(raw),
      }) } : {}),
      cash_buying_power: optionalIntegerText(r.cash_buying_power),
      sellable_quantity: optionalIntegerText(r.sellable_quantity),
    };
  }

  async getTossQuoteBoard(symbol: string): Promise<{ bids: { price: string; volume: string }[]; asks: { price: string; volume: string }[]; notice: string }> {
    const path = `/api/toss/quote-board?symbol=${encodeURIComponent(symbol)}`;
    const raw = await this.sectorTransport("get_toss_quote_board", { symbol }, path);
    const record = isRecord(raw) ? raw : {};
    const levels = (value: unknown) => Array.isArray(value)
      ? value.flatMap((row) => isRecord(row) && typeof row.price === "string" && typeof row.volume === "string"
        ? [{ price: row.price, volume: row.volume }] : [])
      : [];
    return {
      bids: levels(record.bids),
      asks: levels(record.asks),
      notice: typeof record.notice_ko === "string" ? record.notice_ko : "토스 호가를 지금 가져오지 못했습니다.",
    };
  }

  async getBuyingPower(): Promise<string> {
    const r = orderRecord(await this.rest<unknown>("/api/toss/buying-power"), "buying_power");
    return integerText(r.cash_buying_power ?? r.cashBuyingPower ?? r.cash_buying_power_krw);
  }

  async getSellableQuantity(symbol: string): Promise<string> {
    const path = `/api/toss/sellable-quantity?symbol=${encodeURIComponent(symbol)}`;
    const r = orderRecord(await this.rest<unknown>(path), "sellable_quantity");
    return integerText(r.sellable_quantity ?? r.sellableQuantity ?? r.quantity);
  }

  async submitManualOrder(request: ManualOrderRequest): Promise<ManualOrderReceipt> {
    const raw = await this.sectorTransport("submit_manual_order", { request }, "/api/toss/manual-orders", orderPost(request));
    return normalizeOrderReceipt(raw);
  }

  async cancelManualOrder(orderId: string, confirmation: ManualOrderConfirmation): Promise<ManualOrderReceipt> {
    const path = `/api/toss/manual-orders/${encodeURIComponent(orderId)}/cancel`;
    const raw = await this.sectorTransport("cancel_manual_order", { order_id: orderId, ...confirmation }, path, orderPost(confirmation));
    return normalizeOrderReceipt(raw);
  }

  async getBreakingFlashes(signal?: AbortSignal): Promise<BreakingFlashesResponse> {
    const raw = await this.rest<unknown>("/api/breaking", { signal });
    assertResponseOk(raw, "breaking_failed");
    const body = isRecord(raw) ? raw : {};
    const flashes = normalizeBreakingFlashes(body.breaking_flashes ?? body.flashes ?? raw);
    if (!flashes) throw new Error("invalid_breaking_payload");
    return { ok: true, breaking_flashes: flashes, jarvis_briefing: normalizeJarvisBriefing(body.jarvis_briefing) };
  }

  async getRecommendedPicks(date: string): Promise<PicksResponse> {
    if (this.isTauri()) {
      // apiClient.test.ts 계약: { date } 인자 전달.
      const raw = await this.invoke<unknown>("get_recommended_picks", { date });
      return normalizePicks(raw, date);
    }
    const raw = await this.rest<unknown>(`/api/picks?date=${encodeURIComponent(date)}`);
    return normalizePicks(raw, date);
  }

  async traceTicker(code: string): Promise<TraceResponse> {
    const raw = this.isTauri()
      ? await this.invoke<TraceResponse>("trace_ticker", { code, ticker: code })
      : await this.rest<TraceResponse>(`/api/trace/${encodeURIComponent(code)}`);
    assertResponseOk(raw, "trace_failed");
    return raw;
  }

  async setCellPin(cellId: string, weight: number): Promise<PinResponse> {
    const raw = await this.both<Omit<PinResponse, "cells" | "picks"> & { cells?: unknown[]; picks?: unknown[] }>("set_cell_pin", "/api/pin", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ cell_id: cellId, weight }),
    });
    assertResponseOk(raw, "pin_failed");
    return {
      ...raw,
      cells: raw.cells?.filter(isRecord).map((cell) => normalizeCell(cell)),
      picks: raw.picks?.map(normalizePick),
    };
  }

  async setFocusHolding(code: string): Promise<FocusHoldingResponse> {
    if (this.isTauri()) {
      // Tauri IPC 계약: set_focus_holding(cell_id, tickers).
      return this.invoke<FocusHoldingResponse>("set_focus_holding", {
        cell_id: code,
        tickers: [code],
      });
    }
    return this.rest<FocusHoldingResponse>("/api/focus-holding", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code }),
    });
  }

  async getWatchlist(): Promise<WatchlistResponse> {
    const raw = await this.both<unknown>("get_watchlist", "/api/watchlist");
    return normalizeWatchlist(raw);
  }

  async upsertWatchlistHolding(
    holding: HoldingInput,
  ): Promise<UpsertHoldingResponse> {
    const raw = this.isTauri()
      ? await this.invoke<unknown>("upsert_watchlist_holding", { ...holding })
      : await this.rest<unknown>("/api/watchlist", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(holding),
        });
    assertResponseOk(raw, "upsert_failed");
    return normalizeUpsertHolding(raw, holding.name_ko);
  }

  async removeWatchlistHolding(id: string): Promise<RemoveHoldingResponse> {
    const raw = this.isTauri()
      ? await this.invoke<RemoveHoldingResponse>("remove_watchlist_holding", { id })
      : await this.rest<RemoveHoldingResponse>(`/api/watchlist/${encodeURIComponent(id)}`, { method: "DELETE" });
    assertResponseOk(raw, "remove_failed");
    return { ...raw, id: String(raw.id) };
  }

  async getConnectorHealth(): Promise<ConnectorHealthResponse> {
    const raw = await this.both<unknown>("get_connector_health", "/api/health/connectors");
    return normalizeConnectorHealth(raw);
  }

  async getConnectorSummary(): Promise<ConnectorsSummary> {
    const raw = await this.both<unknown>("get_connector_summary", "/api/health/summary");
    return normalizeConnectorSummary(raw);
  }

  async getForwardScorecard(): Promise<ScorecardResponse> {
    const raw = await this.both<unknown>("get_forward_scorecard", "/api/scorecard");
    return normalizeScorecard(raw);
  }

  async triggerShadowCycle(scenario?: string): Promise<ShadowCycleResponse> {
    const raw = await this.both<unknown>("trigger_shadow_cycle", "/api/replay/trigger", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(scenario ? { scenario } : {}),
    });
    return normalizeShadowCycle(raw);
  }

  // ---- Wave 4: 종합상황실 (정세 1H · 플레이북 · 셀 근거) ----

  /** GET /api/situation/hourly | get_hourly_situation */
  async getHourlySituation(): Promise<HourlySituationResponse> {
    const raw = await this.both<unknown>("get_hourly_situation", "/api/situation/hourly");
    return normalizeHourlySituation(raw);
  }

  /** POST /api/situation/check | trigger_hourly_check */
  async triggerHourlyCheck(): Promise<HourlyCheckResponse> {
    const raw = await this.both<unknown>("trigger_hourly_check", "/api/situation/check", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({}),
    });
    const r = isRecord(raw) ? raw : {};
    return {
      ok: r.ok !== false,
      // 백엔드가 { ok, situation } 또는 { ok, latest } 중 어느 쪽으로든 실어 보낼 수 있다.
      situation: isRecord(r.situation) || isRecord(r.latest)
        ? normalizeSituationSnapshot(r.situation ?? r.latest)
        : null,
      history: Array.isArray(r.history) ? r.history as HourlySituationResponse["history"] : undefined,
    };
  }

  /** GET /api/holdings/playbooks | get_holding_playbooks */
  async getHoldingPlaybooks(): Promise<HoldingPlaybook[]> {
    const raw = await this.both<unknown>("get_holding_playbooks", "/api/holdings/playbooks");
    assertResponseOk(raw, "playbooks_failed");
    return normalizePlaybooks(raw);
  }

  /** GET /api/cells/:cellId/evidence | get_cell_evidence */
  async getCellEvidence(cellId: string): Promise<EvidenceHeadline[]> {
    const raw = this.isTauri()
      ? await this.invoke<unknown>("get_cell_evidence", { cellId, cell_id: cellId })
      : await this.rest<unknown>(`/api/cells/${encodeURIComponent(cellId)}/evidence`);
    assertResponseOk(raw, "cell_evidence_failed");
    return normalizeEvidenceList(raw);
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
      let generation = 0;
      let timer: ReturnType<typeof setTimeout> | null = null;
      let retryDelayMs = TICK_RETRY_MIN_MS;

      const stopListening = async (stop: () => void): Promise<void> => {
        try {
          await stop();
        } catch {
          // The native listener may already be gone.
        }
      };
      const retry = (): void => {
        if (timer !== null) clearTimeout(timer);
        generation += 1;
        if (unsub) void stopListening(unsub);
        unsub = null;
        timer = setTimeout(() => {
          timer = null;
          void listen();
        }, retryDelayMs);
        retryDelayMs = Math.min(retryDelayMs * 1.5, TICK_RETRY_MAX_MS);
        onOffline();
      };
      const armWatchdog = (): void => {
        if (timer !== null) clearTimeout(timer);
        timer = setTimeout(retry, TAURI_TICK_SILENCE_MS);
      };
      const listen = async (): Promise<void> => {
        const current = ++generation;
        armWatchdog();
        try {
          const stop = await this.d.tauriListen(TAURI_TICK_EVENT, (ev) => {
            if (cancelled || generation !== current) return;
            const tick = normalizeTick(ev.payload);
            if (!tick) return;
            retryDelayMs = TICK_RETRY_MIN_MS;
            armWatchdog();
            onTick(tick);
          });
          if (cancelled || generation !== current) {
            void stopListening(stop);
            return;
          }
          unsub = stop;
          armWatchdog();
        } catch {
          if (!cancelled && generation === current) retry();
        }
      };
      void listen();
      return () => {
        cancelled = true;
        if (timer !== null) clearTimeout(timer);
        if (unsub) void stopListening(unsub);
        unsub = null;
      };
    }

    // REST 모드: WS 폴백
    let closed = false;
    let socket: WebSocketLike | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let retryDelayMs = TICK_RETRY_MIN_MS;
    const retry = (): void => {
      if (closed || retryTimer !== null) return;
      retryTimer = setTimeout(() => {
        retryTimer = null;
        connect();
      }, retryDelayMs);
      retryDelayMs = Math.min(retryDelayMs * 1.5, TICK_RETRY_MAX_MS);
    };
    const connect = (): void => {
      if (closed || socket) return;
      let ws: WebSocketLike;
      try {
        ws = this.d.wsFactory(WS_URL);
      } catch {
        onOffline();
        retry();
        return;
      }
      socket = ws;
      ws.onopen = () => {
        if (!closed && socket === ws) retryDelayMs = TICK_RETRY_MIN_MS;
      };
      ws.onmessage = (ev) => {
        if (closed || socket !== ws) return;
        let parsed: unknown;
        try {
          parsed = typeof ev.data === "string" ? JSON.parse(ev.data) : ev.data;
        } catch {
          return;
        }
        const tick = normalizeTick(parsed);
        if (tick) onTick(tick);
      };
      ws.onerror = () => { if (!closed && socket === ws) onOffline(); };
      ws.onclose = () => {
        if (closed || socket !== ws) return;
        socket = null;
        onOffline();
        retry();
      };
    };
    const handleOnline = (): void => {
      retryDelayMs = TICK_RETRY_MIN_MS;
      if (closed || socket) return;
      if (retryTimer !== null) clearTimeout(retryTimer);
      retryTimer = null;
      connect();
    };
    if (typeof window !== "undefined") window.addEventListener("online", handleOnline);
    connect();
    return () => {
      closed = true;
      if (typeof window !== "undefined") window.removeEventListener("online", handleOnline);
      if (retryTimer !== null) clearTimeout(retryTimer);
      socket?.close();
      socket = null;
    };
  }

  /** 틱의 dirty_cells를 현재 셀 상태에 병합한다(4Hz 미만 diff, 설계서 §5.6-5). */
  mergeDirtyCells(current: Map<string, CellView>, tick: TickMessage): Map<string, CellView> {
    const merged = new Map(current);
    for (const dirty of tick.dirty_cells) {
      if (typeof dirty === "string") {
        // 문자열 id diff: 기존 상태에 +0.1 증가(테스트 계약 유지).
        const cellId = dirty;
        const prev = merged.get(cellId);
        merged.set(cellId, normalizeCell({
          cell_id: cellId, attention_score: (prev?.attention_score ?? 0) + 0.1, active: true,
        }, prev));
        continue;
      }
      // DirtyCellDto(서버 실측값): 정확히 병합·갱신.
      const raw = dirty as unknown as Record<string, unknown>;
      const cellId = str(raw.cell_id) ?? "";
      if (!cellId) continue;
      const prev = merged.get(cellId);
      merged.set(cellId, normalizeCell(raw, prev));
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

// ---- 정규화 어댑터 (Canonical JSON ↔ UI 뷰 모델) ----

function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}
function str(v: unknown): string | null {
  return typeof v === "string" ? v : null;
}
function bool(v: unknown): boolean | null {
  return typeof v === "boolean" ? v : null;
}
function isRecord(v: unknown): v is Record<string, unknown> {
  return v != null && typeof v === "object" && !Array.isArray(v);
}

function assertResponseOk(raw: unknown, fallback: string): void {
  if (isRecord(raw) && raw.ok === false) throw new Error(str(raw.error) ?? fallback);
}

function orderPost(body: object): RequestInit {
  return { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
}

function orderRecord(raw: unknown, field: string): Record<string, unknown> {
  assertResponseOk(raw, "toss_request_failed");
  if (!isRecord(raw)) throw new Error("invalid_toss_response");
  const nested = raw[field] ?? raw.data;
  return isRecord(nested) ? nested : raw;
}

function optionalIntegerText(value: unknown): string | undefined {
  if (typeof value === "string" && /^\d+$/.test(value)) return value;
  if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0) return String(value);
  return undefined;
}

function integerText(value: unknown): string {
  const text = optionalIntegerText(value);
  if (text == null) throw new Error("invalid_toss_amount");
  return text;
}

function normalizeOrderReceipt(raw: unknown): ManualOrderReceipt {
  const r = orderRecord(raw, "order");
  const id = str(r.order_id ?? r.orderId);
  if (!id?.trim()) throw new Error("invalid_order_receipt");
  return { order_id: id, client_order_id: str(r.client_order_id ?? r.clientOrderId) ?? undefined };
}

function numericFields<K extends string>(raw: Record<string, unknown>, keys: readonly K[]): Record<K, number> {
  return Object.fromEntries(keys.map((key) => [key, num(raw[key]) ?? 0])) as Record<K, number>;
}

function records(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value) ? value.filter(isRecord) : [];
}

function normalizeShield(raw: unknown): DownsideShieldPlan | null {
  if (!isRecord(raw)) return null;
  const values = numericFields(raw, [
    "safe_entry_price_krw", "support_price_krw", "stop_loss_price_krw", "target_price_krw",
    "secondary_target_price_krw", "max_loss_per_share_krw", "reward_per_share_krw", "max_loss_pct",
    "upside_pct", "secondary_upside_pct", "risk_reward_ratio", "tick_size_krw", "suggested_qty_for_100k_risk",
  ]);
  if (values.stop_loss_price_krw <= 0 || values.safe_entry_price_krw <= values.stop_loss_price_krw ||
      values.target_price_krw <= values.safe_entry_price_krw || values.tick_size_krw <= 0) return null;
  function budget(value: unknown) {
    return numericFields(isRecord(value) ? value : {}, [
      "budget_krw", "max_shares", "invested_krw", "max_loss_krw", "expected_target_profit_krw", "budget_loss_pct",
    ]);
  }
  return {
    ...values,
    is_etf: raw.is_etf === true,
    is_chase_capped: raw.is_chase_capped === true,
    entry_blocked: raw.entry_blocked === true,
    sample_100k: budget(raw.sample_100k),
    sample_500k: budget(raw.sample_500k),
    sample_1m: budget(raw.sample_1m),
    shield_strategy_ko: str(raw.shield_strategy_ko) ?? "",
  };
}

function normalizeDeskStocks(value: unknown): SectorStockDeskItem[] {
  return records(value).flatMap((r) => {
    const ticker = str(r.ticker);
    if (!ticker) return [];
    const tier = (["PRIME_VALUE_VOLUME", "SECTOR_LEADER", "WAIT_PULLBACK", "MINE_BLOCKED"] as const)
      .find((item) => item === r.highlight_tier) ?? "WAIT_PULLBACK";
    return [{
      ...numericFields(r, [
        "last_price", "change_pct", "volume", "avg_volume_20d", "volume_ratio_20d", "sma_20", "sma20_gap_pct",
        "fifty_two_week_high", "fifty_two_week_low", "swing_low_20d", "swing_low_60d", "fifty_two_week_discount_pct",
        "range_pos_20d", "atr_14_pct", "volume_score", "undervaluation_score", "value_volume_score", "bullish_heat",
      ]),
      ticker, name_ko: str(r.name_ko) ?? ticker, kind: str(r.kind) ?? "",
      is_etf: bool(r.is_etf) ?? r.kind === "ETF",
      market: str(r.market ?? r.market_segment) ?? undefined,
      is_kospi200: bool(r.is_kospi200 ?? r.kospi200) ?? undefined,
      is_common_stock: bool(r.is_common_stock) ?? undefined,
      is_preferred: bool(r.is_preferred) ?? undefined,
      quote_is_live: bool(r.quote_is_live) ?? undefined,
      primary_sector_window: str(r.primary_sector_window) ?? "",
      membership: r.membership === "CATALYST_LINKED" ? "CATALYST_LINKED" : "PRIMARY",
      is_primary_member: bool(r.is_primary_member) ?? r.membership === "PRIMARY",
      is_held: r.is_held === true, highlight_tier: tier,
      lit_bullish_cells: strArray(r.lit_bullish_cells) ?? [],
      alerting_risk_cells: strArray(r.alerting_risk_cells) ?? [],
      mine_block_reason_ko: str(r.mine_block_reason_ko),
      highlight_reason_ko: str(r.highlight_reason_ko) ?? "",
      downside_shield: normalizeShield(r.downside_shield),
    }];
  });
}

export function normalizeSectorDesk(raw: unknown): PromisingSectorDeskReport | undefined {
  if (!isRecord(raw)) return undefined;
  const r = isRecord(raw.sector_desk) ? raw.sector_desk : isRecord(raw.desk) ? raw.desk : raw;
  const top = str(r.top_sector_id);
  const active = str(r.active_sector_id);
  if (!top || !active || !Array.isArray(r.sectors)) return undefined;
  return {
    generated_at: str(r.generated_at) ?? "", kst_phase: str(r.kst_phase) ?? "",
    regime: regimeOf(r.regime, "NEUTRAL"), dart_fresh: r.dart_fresh === true,
    entry_allowed: r.entry_allowed === true, entry_block_reason_ko: str(r.entry_block_reason_ko),
    top_sector_id: top, active_sector_id: active,
    sectors: records(r.sectors).flatMap((item) => {
      const id = str(item.sector_id);
      if (!id) return [];
      return [{
        ...numericFields(item, [
          "rank", "prospect_score", "heat_component", "source_u_component", "shift_1h_component", "value_volume_component",
          "risk_penalty_multiplier", "independent_sources_u", "delta_score_1h", "prime_value_volume_count",
          "primary_constituent_count", "catalyst_linked_count", "constituent_count",
        ]),
        sector_id: id, sector_name_ko: str(item.sector_name_ko) ?? id,
        is_top_sector: bool(item.is_top_sector) ?? id === top, is_active_sector: item.is_active_sector === true,
        bias_1h: str(item.bias_1h) ?? "MIXED", thesis_ko: str(item.thesis_ko) ?? "",
        lit_bullish_cells: strArray(item.lit_bullish_cells) ?? [],
        alerting_risk_cells: strArray(item.alerting_risk_cells) ?? [],
      }];
    }),
    active_sector_stocks: normalizeDeskStocks(r.active_sector_stocks),
    prime_value_volume_picks: normalizeDeskStocks(r.prime_value_volume_picks),
    kospi_prime_picks: Array.isArray(r.kospi_prime_picks) ? normalizeDeskStocks(r.kospi_prime_picks) : undefined,
    sell_desk_alerts: records(r.sell_desk_alerts).flatMap((item) => {
      const ticker = str(item.ticker);
      if (!ticker) return [];
      return [{
        ticker, name_ko: str(item.name_ko) ?? ticker, action: str(item.action) ?? "",
        urgency: str(item.urgency) ?? "LOW", pnl_pct: num(item.pnl_pct),
        stop_loss_ref: num(item.stop_loss_ref), take_profit_1_ref: num(item.take_profit_1_ref),
        alert_level: str(item.alert_level) ?? "NONE", reason_ko: str(item.reason_ko) ?? "",
      }];
    }),
    read_only_notice_ko: str(r.read_only_notice_ko) ?? "",
  };
}

export const EMPTY_ACCOUNT: AccountSummaryView = {
  status: "checking", asOf: null, cashBalanceKrw: null, totalValuationKrw: null,
  unrealizedPnlKrw: null, returnPct: null, currencyScope: null,
};

const ACCOUNT_STATUSES = ["unconfigured", "checking", "connected", "limited", "offline", "error"] as const;
const TOSS_ENV_NAMES = ["TOSS_CLIENT_ID", "TOSS_CLIENT_SECRET", "TOSS_ACCOUNT_SEQ"];

function accountDecimal(value: unknown): string | null {
  const text = typeof value === "number" && Number.isFinite(value) ? String(value) : str(value);
  return text && /^-?\d+(?:\.\d+)?$/.test(text) ? text : null;
}

export const TOSS_CONNECTION_GUIDANCE: Record<TossConnectionIssue, { label: string; detail: string }> = {
  toss_ip_not_allowed: {
    label: "허용 IP 확인",
    detail: "토스증권 WTS > 설정 > Open API > 허용 IP 관리에서 현재 PC 공인 IP를 등록한 후 [연결 재확인]을 클릭하세요",
  },
  toss_auth_failed: {
    label: "API 키 확인",
    detail: "토스 API 인증에 실패했습니다. WTS에서 Client ID와 Client Secret을 확인하세요.",
  },
  toss_account_not_found: {
    label: "계좌 확인",
    detail: "이 키로 조회할 수 있는 토스 계좌를 찾지 못했습니다. 계좌 식별 번호와 계좌 접근 권한을 확인하세요.",
  },
  toss_account_selection_required: {
    label: "계좌 선택 필요",
    detail: "연결 가능한 계좌가 여러 개입니다. 연결할 계좌의 식별 번호를 입력하세요.",
  },
  service_restart_required: {
    label: "로컬 설정 확인",
    detail: "로컬 .env를 설정한 뒤 서비스를 재시작하고 연결 상태를 확인하세요.",
  },
  credential_connect_failed: {
    label: "연결 확인 필요",
    detail: "토스 연결에 실패했습니다. 연결 상태를 다시 확인하세요.",
  },
};

function isTossConnectionIssue(value: unknown): value is TossConnectionIssue {
  return typeof value === "string" && Object.hasOwn(TOSS_CONNECTION_GUIDANCE, value);
}

export function normalizeTossConnectionIssue(raw: unknown): TossConnectionIssue | undefined {
  if (raw instanceof Error) return isTossConnectionIssue(raw.message) ? raw.message : undefined;
  if (!isRecord(raw)) return isTossConnectionIssue(raw) ? raw : undefined;
  const nested = raw.account_summary ?? raw.summary ?? raw.account;
  const account = isRecord(nested) ? nested : {};
  const code = raw.connection_error_code ?? account.connection_error_code ??
    raw.unavailable_reason_code ?? account.unavailable_reason_code ??
    raw.error ?? account.error ?? raw.error_code ?? account.error_code;
  return isTossConnectionIssue(code) ? code : undefined;
}

export function isPositiveAccountSeq(value: string): boolean {
  return /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value));
}

function savedKeys(inner: Record<string, unknown>, root: Record<string, unknown>): boolean | undefined {
  return [inner.keys_configured, inner.keysConfigured, root.keys_configured, root.keysConfigured]
    .find((value): value is boolean => typeof value === "boolean");
}

export function normalizeAccountSummary(raw: unknown): AccountSummaryView {
  const root = isRecord(raw) ? raw : {};
  const account = root.account_summary ?? root.summary ?? root.account;
  const r = isRecord(account) ? account : root;
  const statusText = str(r.status ?? r.connection_status ?? root.connection_status)?.toLowerCase();
  const missing = strArray(r.missingNames ?? r.missing_env_keys ?? root.missing_env_keys ?? root.missing_keys) ?? [];
  const connectionIssue = normalizeTossConnectionIssue(root) ?? normalizeTossConnectionIssue(r.reason);
  const connected = bool(r.connected ?? root.connected);
  const mode = str(r.mode ?? root.mode)?.toUpperCase();
  const status = connected === true && mode === "DEGRADED" ? "limited"
    : connectionIssue && connected !== true ? "error"
    : ACCOUNT_STATUSES.find((value) => value === statusText) ??
      (missing.length || root.error === "toss_keys_missing" ? "unconfigured"
        : connected === true && mode !== "DEGRADED" ? "connected"
        : connected === false ? "unconfigured" : "limited");
  const scope = r.currencyScope ?? r.currency_scope;
  const showValues = status === "connected" || status === "limited";
  return {
    status,
    keysConfigured: savedKeys(r, root) ?? (root.error === "toss_keys_missing" ? false : undefined),
    asOf: str(r.asOf ?? r.as_of ?? root.account_as_of),
    cashBalanceKrw: showValues ? accountDecimal(r.cashBalanceKrw ?? r.cash_balance_krw ?? r.cash_krw) : null,
    totalValuationKrw: showValues ? accountDecimal(r.totalValuationKrw ?? r.total_valuation_krw ?? r.total_eval_krw) : null,
    unrealizedPnlKrw: showValues ? accountDecimal(r.unrealizedPnlKrw ?? r.unrealized_pnl_krw ?? r.total_pnl_krw) : null,
    returnPct: showValues ? accountDecimal(r.returnPct ?? r.return_pct ?? r.return_rate_pct) : null,
    currencyScope: scope === "KRW_POSITIONS" || scope === "KRW_CONVERTED_POSITIONS" ? scope : null,
    unavailableReason: connectionIssue ? TOSS_CONNECTION_GUIDANCE[connectionIssue].detail
      : connected !== false ? str(r.unavailableReason ?? r.unavailable_reason_ko ?? r.unavailable_reason) ?? undefined : undefined,
    connectionIssue,
    cashUnavailableReason: str(r.cash_unavailable_reason_ko ?? r.cash_unavailable_reason) ?? undefined,
    missingNames: missing.filter((name) => TOSS_ENV_NAMES.includes(name)),
    regularSessionOpen: bool(r.regularSessionOpen ?? r.regular_session_open ?? root.regular_session_open) ?? undefined,
    canConfigureInApp: bool(r.canConfigureInApp ?? r.can_configure_in_app ?? root.can_configure_in_app) ?? undefined,
  };
}

function normalizeRotationRows(raw: unknown): RotationRow[] {
  return records(raw).flatMap((r) => {
    const labelKo = str(r.labelKo ?? r.label_ko ?? r.sector_name_ko ?? r.name_ko);
    const sectorKey = str(r.sectorKey ?? r.sector_key ?? r.sector_id ?? r.category) ?? labelKo;
    if (!labelKo || !sectorKey) return [];
    return [{
      sectorKey, labelKo, metric: num(r.metric ?? r.score) ?? undefined, unit: str(r.unit) ?? undefined,
      marketScope: str(r.marketScope ?? r.market_scope) ?? undefined,
      investorScope: str(r.investorScope ?? r.investor_scope) ?? undefined,
      observedAt: str(r.observedAt ?? r.observed_at) ?? undefined,
      sourceIds: strArray(r.sourceIds ?? r.source_ids) ?? undefined,
      windowIds: strArray(r.windowIds ?? r.window_ids) ?? undefined,
    }];
  });
}

export function normalizeGlobalMoneyFlow(raw: unknown): GlobalMoneyFlowView | undefined {
  if (!isRecord(raw)) return undefined;
  const inflow = normalizeRotationRows(raw.inflow ?? raw.inflow_sectors);
  const outflow = normalizeRotationRows(raw.outflow ?? raw.outflow_sectors);
  const basis = raw.basis === "net-flow" || raw.basis === "signal" ? raw.basis
    : raw.basis == null && (inflow.length || outflow.length) ? "signal" : "unavailable";
  const regime = raw.regime ?? raw.market_direction;
  const asOf = str(raw.asOf ?? raw.as_of ?? raw.generated_at);
  const coverage = strArray(raw.coveredWindows ?? raw.covered_windows);
  const verifiedTopPicks = Array.isArray(raw.top_picks) ? records(raw.top_picks).flatMap((row) => {
    const ticker = str(row.ticker);
    const traceCells = strArray(row.trace_cells) ?? [];
    return ticker && row.evidence_mode === "VERIFIED_LIVE" && traceCells.length ? [{ ticker, traceCells }] : [];
  }) : undefined;
  return {
    basis,
    sessionDateKst: str(raw.sessionDateKst ?? raw.session_date_kst) ??
      (asOf && Number.isFinite(Date.parse(asOf)) ? kstDateToday(() => Date.parse(asOf)) : ""),
    asOf,
    regime: regime == null ? null : regimeOf(regime, "NEUTRAL"),
    headlineKo: str(raw.headlineKo ?? raw.headline_ko ?? raw.world_headline_ko ?? raw.regime_headline),
    coveredWindows: coverage ?? [...new Set([...inflow, ...outflow].map((row) => row.sectorKey))],
    inflow: basis === "unavailable" ? [] : inflow,
    outflow: basis === "unavailable" ? [] : outflow,
    verifiedTopPicks,
  };
}

function marketDataMode(value: unknown): MarketDataMode | undefined {
  return (["LIVE_TOSS", "PUBLIC_DELAYED", "PUBLIC_KRX", "SHADOW"] as const).find((mode) => mode === value);
}

function jevAction(value: unknown): PicksResponse["picks"][number]["jev_verdict"] {
  return (["BUY", "ROTATE", "HOLD", "NEUTRAL", "RISK_OFF", "SELL"] as const)
    .find((action) => action === value) ?? "NEUTRAL";
}

/** 서버 셀(Canonical/Dual-Schema) → UI CellView. */
export function normalizeCell(raw: Record<string, unknown>, prev?: CellView): CellView {
  const u = num(raw.u) ?? num(raw.independent_sources) ?? num(raw.u_independent) ?? prev?.u ?? 0;
  const k = num(raw.k) ?? num(raw.categories) ?? num(raw.k_windows) ?? prev?.k ?? 0;
  const v5m = num(raw.v5m) ?? num(raw.velocity_5m) ?? num(raw.v5m_join) ?? prev?.v5m ?? 0;
  const attention =
    num(raw.attention_score) ?? num(raw.score) ?? prev?.attention_score ?? 0;
  const polarity = num(raw.polarity) ?? prev?.polarity ?? 0;
  const wPin = num(raw.w_pin) ?? prev?.w_pin ?? 1.0;
  const hasTelemetry = ["active", "u", "independent_sources", "u_independent", "attention_score", "score"]
    .some((key) => key in raw);
  const active = bool(raw.active) ?? (!hasTelemetry && prev ? prev.active : attention > 0 || u > 0);
  const status = str(raw.collection_status)?.trim().toUpperCase();
  const collectionStatus = !("collection_status" in raw) ? prev?.collection_status
    : status === "VERIFIED_LIVE" || status === "VERIFIED" ? "VERIFIED_LIVE"
    : status === "ERROR" ? "ERROR" : undefined;
  const sameStatus = collectionStatus === prev?.collection_status && (!("collection_status" in raw) || collectionStatus !== undefined);
  const textField = (key: "error_reason_code" | "collection_error" | "error_reason_ko" | "error_detail_ko" | "last_verified_at", alias?: string) => {
    const name = key in raw ? key : alias && alias in raw ? alias : undefined;
    return name ? str(raw[name])?.trim().slice(0, 240) || null : sameStatus ? prev?.[key] : undefined;
  };
  return {
    cell_id: str(raw.cell_id) ?? prev?.cell_id ?? "",
    u,
    k,
    v5m,
    polarity,
    attention_score: Math.max(0, Math.min(1, attention)),
    w_pin: wPin,
    active,
    collection_status: collectionStatus,
    error_reason_code: textField("error_reason_code", "collection_reason_code"),
    collection_error: textField("collection_error", "collection_reason_ko"),
    error_reason_ko: textField("error_reason_ko"),
    error_detail_ko: textField("error_detail_ko"),
    verified_sources: "verified_sources" in raw ? strArray(raw.verified_sources) ?? undefined
      : sameStatus ? prev?.verified_sources : undefined,
    last_verified_at: textField("last_verified_at"),
  };
}

/** 서버 픽(Canonical/Dual-Schema) → UI RecommendedPickView. */
export function normalizePick(raw: unknown): PicksResponse["picks"][number] {
  if (!isRecord(raw)) {
    return {
      rank: 0,
      ticker: "",
      name_ko: "",
      jev_verdict: "NEUTRAL",
      cause_cells: [],
      risk_cells: [],
      ref_entry: null,
      ref_target: null,
      ref_stop: null,
      score: 0,
    };
  }
  return {
    rank: num(raw.rank) ?? num(raw.rank_no) ?? 0,
    ticker: str(raw.ticker) ?? "",
    name_ko: str(raw.name_ko) ?? "",
    jev_verdict: jevAction(raw.jev_verdict ?? raw.jev_action),
    mine_cells_clear: raw.mine_cells_clear === 0 ? false : bool(raw.mine_cells_clear) ?? undefined,
    dart_fresh: raw.dart_fresh === 0 ? false : bool(raw.dart_fresh) ?? undefined,
    evidence_mode: str(raw.evidence_mode) ?? undefined,
    cause_cells: strArray(raw.cause_cells) ?? strArray(raw.trace_cells) ?? [],
    risk_cells: strArray(raw.risk_cells) ?? [],
    ref_entry: num(raw.ref_entry) ?? num(raw.entry_price_guide) ?? null,
    ref_target: num(raw.ref_target) ?? num(raw.take_profit_guide) ?? null,
    ref_stop: num(raw.ref_stop) ?? num(raw.stop_loss_guide) ?? null,
    score: num(raw.score) ?? num(raw.confidence) ?? 0,
    reasoning_ko: str(raw.reasoning_ko) ?? str(raw.catalyst_summary_ko) ?? null,
    // Wave 4 정보 품질 메타: 백엔드 RecommendedPick 필드 그대로 전달 (없으면 undefined).
    quality_score: num(raw.quality_score) ?? undefined,
    quality_grade: str(raw.quality_grade) ?? undefined,
    independent_sources_u: num(raw.independent_sources_u) ?? undefined,
    cross_window_k: num(raw.cross_window_k) ?? undefined,
    official_source_backed: bool(raw.official_source_backed) ?? undefined,
  };
}

function strArray(v: unknown): string[] | null {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : null;
}

export const JARVIS_READ_ONLY_NOTICE = "시장 브리핑 · 최종 주문은 토스 수동 주문에서 직접 확인";

function normalizeJarvisBriefing(raw: unknown): JarvisCommandBriefing | undefined {
  if (!isRecord(raw)) return undefined;
  const world = str(raw.world_headline_ko)?.trim();
  const buy = str(raw.buy_directive_ko)?.trim();
  const sell = str(raw.sell_directive_ko)?.trim();
  if (!world || !buy || !sell) return undefined;
  const notice = str(raw.read_only_notice_ko)?.trim();
  return {
    generated_at: str(raw.generated_at) ?? "",
    kst_phase: str(raw.kst_phase) ?? "UNKNOWN",
    market_data_mode: str(raw.market_data_mode) ?? "UNKNOWN",
    regime: str(raw.regime) ?? "NEUTRAL",
    world_headline_ko: world,
    buy_directive_ko: buy,
    sell_directive_ko: sell,
    top_buy_ticker: str(raw.top_buy_ticker)?.trim() || null,
    urgent_sell_tickers: strArray(raw.urgent_sell_tickers) ?? [],
    active_flash_count: Math.max(0, Math.trunc(num(raw.active_flash_count) ?? 0)),
    read_only_notice_ko: notice?.startsWith("시장 브리핑") ? notice : JARVIS_READ_ONLY_NOTICE,
  };
}

function normalizeFlashSelections(raw: unknown, side: "buy" | "sell"): FlashStockSelection[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter(isRecord).flatMap((row) => {
    const ticker = str(row.ticker)?.trim();
    const action = row.action;
    if (!ticker || (action !== "BUY_CANDIDATE" && action !== "SELL_HELD" && action !== "AVOID_ENTRY")) return [];
    if ((action === "BUY_CANDIDATE") !== (side === "buy")) return [];
    return [{
      ticker,
      name_ko: str(row.name_ko) || ticker,
      action,
      is_direct_mention: bool(row.is_direct_mention) ?? false,
      is_held: bool(row.is_held) ?? false,
      is_mine: bool(row.is_mine) ?? false,
      current_price: num(row.current_price),
      entry_guide: num(row.entry_guide),
      take_profit_guide: num(row.take_profit_guide),
      stop_loss_guide: num(row.stop_loss_guide),
      reason_ko: str(row.reason_ko) ?? "",
      matched_cells: strArray(row.matched_cells) ?? [],
    }];
  });
}

function normalizeBreakingFlashes(raw: unknown): BreakingFlashVerdict[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  return raw.filter(isRecord).flatMap((row) => {
    const flashId = str(row.flash_id)?.trim();
    const title = str(row.title)?.trim();
    if (!flashId || !title) return [];
    return [{
      flash_id: flashId,
      title,
      published_at: str(row.published_at) ?? "",
      site_id: str(row.site_id) ?? "",
      source_domain: str(row.source_domain) ?? "",
      category: str(row.category) ?? "",
      url: str(row.url) ?? "",
      polarity: num(row.polarity) ?? 0,
      quality_grade: str(row.quality_grade) ?? "",
      quality_score: num(row.quality_score) ?? 0,
      matched_cells: strArray(row.matched_cells) ?? [],
      urgency: str(row.urgency) ?? "MEDIUM",
      jarvis_verdict_ko: str(row.jarvis_verdict_ko) ?? "",
      buy_candidates: normalizeFlashSelections(row.buy_candidates, "buy"),
      sell_avoid_candidates: normalizeFlashSelections(row.sell_avoid_candidates, "sell"),
    }];
  });
}

/** 구형 백엔드의 기존 판단과 근거가 확인된 범위에서만 요약한다. */
export function deriveJarvisBriefing(context: {
  generatedAt: string;
  phase: MarketPhase;
  marketMode?: MarketDataMode;
  offline: boolean;
  dartReady: boolean;
  picks: PicksResponse["picks"];
  hourly: HourlySituationSnapshot | null;
  holdings: WatchlistHoldingView[];
  playbooks: HoldingPlaybook[];
  flashCount: number;
}): JarvisCommandBriefing {
  const { generatedAt, phase, marketMode, offline, dartReady, picks, hourly, holdings, playbooks, flashCount } = context;
  const regime = hourly?.regime ?? "NEUTRAL";
  const liveQuotes = !offline && (marketMode === "LIVE_TOSS" || marketMode === "PUBLIC_KRX");
  const buyPause = !liveQuotes ? "시장 데이터 연결 또는 시세 확인 대기"
    : phase !== "ACTIVE" ? "시장 활성 시간 대기"
    : !dartReady ? "DART 공시 신선도 확인 대기"
    : !hourly ? "1H 정세 확인 대기"
    : regime === "RISK_OFF" || regime === "CAUTION" ? "방어·주의 국면"
    : null;
  const buy = buyPause ? undefined : picks.find((pick) => pick.ticker && pick.jev_verdict === "BUY");
  const held = holdings.filter((row) => row.active && row.kind !== "WATCH");
  const heldTickers = new Set(held.map((row) => row.ticker));
  const urgent = new Set([
    ...held.filter((row) => row.alert_level === "ALERT" || row.alert_level === "ROTATE").map((row) => row.ticker),
    ...playbooks.filter((pb) => pb.kind === "HOLDING" && heldTickers.has(pb.ticker)
      && (pb.urgency === "HIGH" || pb.urgency === "CRITICAL")).map((pb) => pb.ticker),
  ]);
  const buyName = buy && (buy.name_ko || buy.ticker);
  const buyEntry = buy?.ref_entry == null ? "진입 참고가 확인 대기" : `진입 참고가 ${buy.ref_entry.toLocaleString("ko-KR")}원`;
  return {
    generated_at: generatedAt,
    kst_phase: phase,
    market_data_mode: marketMode ?? "UNKNOWN",
    regime,
    world_headline_ko: hourly?.summary_ko || "1H 정세 업데이트를 기다리는 중입니다.",
    buy_directive_ko: buyName ? `${buyName} 매수 후보 · ${buyEntry}` : `관망 · ${buyPause ?? "확인된 매수 후보 없음"}`,
    sell_directive_ko: urgent.size > 0 ? `${[...urgent].join(", ")} 보유 경보 · 대응책을 확인하세요.`
      : held.length > 0 ? `등록 보유 ${held.length}종목 · 대응책에서 유지·리스크 조건을 확인하세요.`
      : "등록된 보유종목이 없습니다.",
    top_buy_ticker: buy?.ticker ?? null,
    urgent_sell_tickers: [...urgent],
    active_flash_count: flashCount,
    read_only_notice_ko: JARVIS_READ_ONLY_NOTICE,
  };
}

/** key_configured(0/1) 또는 env_var 유실 여부로 .env 키 상태를 판정한다. */
function envVarMissing(c: Record<string, unknown>): boolean {
  if (c.key_configured !== undefined) return (num(c.key_configured) ?? 1) === 0;
  if (c.env_var !== undefined) return true; // env_var가 명시된 행은 유실 키 존재
  return false;
}

/** snapshot | picks 응답 → PicksResponse. */
function normalizePicks(raw: unknown, date: string): PicksResponse {
  if (!isRecord(raw)) {
    return { ok: false, pick_date: date, picks: [] };
  }
  const list = Array.isArray(raw.picks) ? raw.picks : [];
  return {
    ok: raw.ok !== false,
    pick_date: str(raw.pick_date) ?? date,
    picks: list.map(normalizePick),
  };
}

/** GET /api/snapshot | get_initial_snapshot 응답 → SnapshotResponse. */
function normalizeSuccessAge(raw: Record<string, unknown>) {
  return {
    newest_success_at: raw.newest_success_at === null ? null : str(raw.newest_success_at) ?? undefined,
    newest_success_age_sec: raw.newest_success_age_sec === null ? null : num(raw.newest_success_age_sec) ?? undefined,
    max_success_age_sec: raw.max_success_age_sec === null ? null : num(raw.max_success_age_sec) ?? undefined,
  };
}

export function normalizeConnectorSummary(value: unknown): ConnectorsSummary {
  const raw = isRecord(value) ? value : {};
  const degraded = num(raw.degraded) ?? 0;
  const byWindow: NonNullable<ConnectorsSummary["by_window"]> = {};
  if (isRecord(raw.by_window)) {
    for (const [id, row] of Object.entries(raw.by_window)) {
      if (!/^C(?:0[1-9]|10)$/.test(id) || !isRecord(row)) continue;
      const total = num(row.total);
      const waitingKey = num(row.waiting_key) ?? 0;
      const verified = num(row.verified_live_ok);
      if (total === null || verified === null || waitingKey < 0 || waitingKey > total || verified < 0) continue;
      const runnable = total - waitingKey;
      if (verified > runnable) continue;
      const errors = num(row.error_count) ?? num(row.degraded) ?? 0;
      byWindow[id] = {
        total,
        ok: num(row.ok) ?? verified,
        verified_live_ok: verified,
        error_count: errors,
        waiting_key: waitingKey,
        status: errors > 0 ? "error" : id === "C10" ? "quote"
          : runnable > 0 && verified === runnable ? "verified" : "pending",
      };
    }
  }
  return {
    total: num(raw.total) ?? 0,
    ok: num(raw.ok) ?? 0,
    degraded,
    waiting_key: num(raw.waiting_key) ?? 0,
    verified_live_ok: num(raw.verified_live_ok) ?? undefined,
    cells_error_count: num(raw.cells_error_count) ?? undefined,
    error_count: num(raw.error_count) ?? degraded,
    open_circuit_count: num(raw.open_circuit_count) ?? undefined,
    error_sites: Array.isArray(raw.error_sites) ? raw.error_sites.filter(isRecord).flatMap((row) => {
      const siteId = str(row.site_id);
      return siteId ? [{
        site_id: siteId,
        category: str(row.category) ?? "",
        circuit_state: str(row.circuit_state) ?? "",
        consecutive_failures: num(row.consecutive_failures) ?? 0,
        last_failure_at: str(row.last_failure_at),
      }] : [];
    }) : undefined,
    error_sites_omitted: num(raw.error_sites_omitted) ?? undefined,
    ...normalizeSuccessAge(raw),
    by_window: isRecord(raw.by_window) ? byWindow : undefined,
  };
}

export function normalizeSnapshot(raw: unknown): SnapshotResponse {
  if (!isRecord(raw)) {
    return {
      ok: false,
      ts_ms: Date.now(),
      phase: "PRE_OPEN",
      kst_phase: "pre_open",
      dart_fresh_sec: null,
      dart_fail_closed: true,
      cells: [],
      picks: [],
      holdings: [],
      connectors_summary: { total: 0, ok: 0, degraded: 0, waiting_key: 0 },
    };
  }
  const cells = (Array.isArray(raw.cells) ? raw.cells : [])
    .filter(isRecord)
    .map((c) => normalizeCell(c));
  const picks = (Array.isArray(raw.picks) ? raw.picks : []).map(normalizePick);
  const focusTickers = new Set(
    (Array.isArray(raw.cells) ? raw.cells : []).filter(isRecord)
      .flatMap((cell) => readFocusTickers(cell.focus_tickers)),
  );
  const holdings = normalizeHoldings(raw.holdings, focusTickers);
  // Wave 4 optional payload: 서버가 실어 보내면 그대로 전달, 아니면 생략.
  const qualitySummary = isRecord(raw.quality_summary)
    ? {
        total: num(raw.quality_summary.total) ?? 0,
        grade_a: num(raw.quality_summary.grade_a) ?? 0,
        grade_b: num(raw.quality_summary.grade_b) ?? 0,
        avg_score: num(raw.quality_summary.avg_score) ?? 0,
      }
    : undefined;
  const playbooks = Array.isArray(raw.playbooks)
    ? raw.playbooks.map(normalizePlaybook)
    : undefined;
  const liveItems = num(raw.live_items_ingested);
  return {
    ok: raw.ok !== false,
    ts_ms: num(raw.ts_ms) ?? Date.now(),
    phase: normalizeMarketPhase(raw.phase ?? raw.kst_phase) ?? "PRE_OPEN",
    kst_phase: str(raw.kst_phase) ?? str(raw.phase) ?? "pre_open",
    dart_fresh_sec: num(raw.dart_age_sec) ?? num(raw.dart_fresh_sec),
    dart_fail_closed: raw.dart_fail_closed !== false,
    dart_fresh: bool(raw.dart_fresh) ?? undefined,
    market_data_mode: marketDataMode(raw.market_data_mode),
    picks_revision: num(raw.picks_revision) ?? str(raw.picks_revision) ?? undefined,
    cells,
    picks,
    holdings,
    connectors_summary: normalizeConnectorSummary(raw.connectors_summary),
    ...(liveItems != null ? { live_items_ingested: liveItems } : {}),
    ...(qualitySummary ? { quality_summary: qualitySummary } : {}),
    ...(playbooks ? { playbooks } : {}),
    jarvis_briefing: normalizeJarvisBriefing(raw.jarvis_briefing),
    breaking_flashes: normalizeBreakingFlashes(raw.breaking_flashes),
    sector_desk: normalizeSectorDesk(raw.sector_desk),
    global_money_flow: normalizeGlobalMoneyFlow(raw.global_money_flow),
    kospi_prime_picks: Array.isArray(raw.kospi_prime_picks) ? normalizeDeskStocks(raw.kospi_prime_picks) : undefined,
    hourly_situation: isRecord(raw.hourly_situation)
      ? "latest" in raw.hourly_situation ? normalizeHourlySituation(raw.hourly_situation)
        : { ok: true, latest: normalizeSituationSnapshot(raw.hourly_situation), history: [] }
      : undefined,
    regular_session_open: bool(raw.regular_session_open) ?? undefined,
  };
}

/** 서버 보유·감시 행 → UI WatchlistHoldingView. */
function normalizeHolding(raw: Record<string, unknown>, focusTickers: ReadonlySet<string>): WatchlistHoldingView {
  const ticker = str(raw.ticker) ?? "";
  const id = raw.id;
  return {
    id: String(id ?? ""),
    ticker,
    name_ko: str(raw.name_ko) ?? "",
    is_focus: bool(raw.is_focus) ?? (focusTickers.has(ticker) || readFocusTickers(raw.focus_tickers).includes(ticker)),
    active: bool(raw.active) ?? (raw.active !== 0),
    kind: raw.kind === "WATCH" ? "WATCH" : "HOLDING",
    avg_price: num(raw.avg_price) ?? num(raw.avg_entry_price),
    quantity: num(raw.quantity),
    notes: str(raw.notes),
    risk_cells: strArray(raw.risk_cells) ?? [],
    alert_level: WATCHLIST_ALERT_LEVELS.find((v) => v === raw.alert_level) ?? "NONE",
    alert_message_ko:
      str(raw.alert_message_ko) ??
      str(raw.last_alert_cell) ??
      null,
  };
}

function readFocusTickers(value: unknown): string[] {
  if (typeof value !== "string") return strArray(value) ?? [];
  try {
    return strArray(JSON.parse(value)) ?? [];
  } catch {
    return [];
  }
}

function normalizeHoldings(v: unknown, focusTickers: ReadonlySet<string> = new Set()): WatchlistHoldingView[] {
  return (Array.isArray(v) ? v : []).filter(isRecord).map((row) => normalizeHolding(row, focusTickers));
}

/** GET /api/watchlist | get_watchlist 응답 → WatchlistResponse. */
function normalizeWatchlist(raw: unknown): WatchlistResponse {
  if (!isRecord(raw)) return { ok: false, holdings: [] };
  return {
    ok: raw.ok !== false,
    holdings: normalizeHoldings(raw.holdings),
  };
}

/** POST /api/watchlist | upsert_watchlist_holding 응답 정규화 (id → 문자열). */
function normalizeUpsertHolding(
  raw: unknown,
  nameKo: string,
): UpsertHoldingResponse {
  const r = isRecord(raw) ? raw : {};
  return {
    ok: r.ok !== false,
    id: String(r.id ?? ""),
    ticker: str(r.ticker) ?? "",
    risk_cells: strArray(r.risk_cells) ?? [],
    alert_level: WATCHLIST_ALERT_LEVELS.find((v) => v === r.alert_level) ?? "NONE",
    name_ko: str(r.name_ko) ?? nameKo,
  };
}

/** GET /api/health/connectors 응답 → ConnectorHealthResponse. */
export function normalizeConnectorHealth(raw: unknown): ConnectorHealthResponse {
  if (!isRecord(raw)) {
    return {
      ok: false,
      dart_last_ok_at: null,
      dart_fail_closed: true,
      connectors: [],
    };
  }
  const connectors = (Array.isArray(raw.connectors) ? raw.connectors : [])
    .filter(isRecord)
    .map((c) => {
      const circuit = str(c.circuit_state) ?? "OPEN";
      const bucket = isRecord(c.token_bucket) ? c.token_bucket : null;
      const capacity =
        num(bucket?.capacity) ??
        num(c.bucket_per_min) ??
        60;
      const remaining =
        num(bucket?.remaining) ??
        num(c.tokens_available) ??
        60;
      const envOk =
        bool(c.env_keys_ok) ??
        (() => {
          const kc = bool(c.key_configured);
          if (kc !== null) return kc;
          return !envVarMissing(c);
        })();
      const envVar = str(c.env_var);
      const missing = strArray(c.missing_env_keys) ??
        (envOk ? [] : envVar ? [envVar] : []);
      return {
        site_id: str(c.site_id) ?? "",
        category: str(c.category) ?? "",
        domain: str(c.domain) ?? "",
        protocol: str(c.protocol) ?? "",
        tier: str(c.route_tier) ?? str(c.tier) ?? "",
        circuit_state: (
          ["CLOSED", "OPEN", "HALF_OPEN"] as const
        ).includes(circuit as "CLOSED" | "OPEN" | "HALF_OPEN")
          ? (circuit as "CLOSED" | "OPEN" | "HALF_OPEN")
          : (circuit.toUpperCase() as "CLOSED" | "OPEN" | "HALF_OPEN"),
        latency_ms: num(c.latency_ms) ?? num(c.last_latency_ms) ?? 0,
        token_bucket: {
          capacity,
          remaining,
          refill_per_min: num(bucket?.refill_per_min) ?? capacity,
        },
        env_keys_ok: envOk,
        missing_env_keys: missing,
      };
    });
  return {
    ok: raw.ok !== false,
    dart_last_ok_at: str(raw.dart_last_ok_at) ?? null,
    dart_fail_closed: Boolean(raw.dart_fail_closed),
    connectors,
  };
}

/** GET /api/scorecard 응답 → UI ScorecardResponse (집계형·행형 듀얼 스키마). */
export function normalizeScorecard(raw: unknown): ScorecardResponse {
  if (!isRecord(raw)) {
    return { ok: false, summary: emptySummary(), daily_records: [] };
  }
  const daily: ScorecardResponse["daily_records"] = [];
  const rows = (Array.isArray(raw.daily_records) ? raw.daily_records : []).filter(isRecord);
  const s = isRecord(raw.summary) ? raw.summary : null;
  const explicitScored = num(s?.scored_count) ?? num(s?.total_scored) ?? num(raw.scored_count);
  const scoredRows: NonNullable<ScorecardResponse["scored_rows"]> = [];
  const isPickList = rows.some((row) => "ticker" in row || "forward_return_pct" in row || "hit" in row);
  const rowHits = emptyCounts();
  const rowMisses = emptyCounts();

  if (isPickList) {
    const byDate = new Map<string, { picks: number; hits: number; misses: number; sum: number; cum: number }>();
    let cumulative = 0;
    for (const r of rows) {
      const date = str(r.pick_date) ?? str(r.date) ?? "";
      const action = jevAction(r.jev_action ?? r.jev_verdict ?? r.verdict);
      const key = action.toLowerCase() as keyof ReturnType<typeof emptyCounts>;
      const status = str(r.status)?.toUpperCase();
      const declaredHit = bool(r.hit);
      const pending = explicitScored === 0 || r.scored_count === 0 ||
        (declaredHit === null && status !== undefined && status !== "SCORED") ||
        (status !== undefined && ["PROPOSED", "SHOWN", "LOCKED", "PENDING", "PENDING_SCORE"].includes(status));
      const hit = pending ? null : declaredHit ?? (num(r.hits) === null ? null : r.hits === 1);
      const ret = num(r.forward_return_pct) ?? 0;
      scoredRows.push({ date, ticker: str(r.ticker) ?? "", jev_action: action, hit });
      const agg = byDate.get(date) ?? { picks: 0, hits: 0, misses: 0, sum: 0, cum: 0 };
      agg.picks += 1;
      if (hit !== null) {
        if (hit) {
          agg.hits += 1;
          rowHits[key] += 1;
        } else {
          agg.misses += 1;
          rowMisses[key] += 1;
        }
        agg.sum += ret;
        cumulative += ret;
      }
      agg.cum = cumulative;
      byDate.set(date, agg);
    }
    for (const [date, agg] of byDate) {
      const scored = agg.hits + agg.misses;
      daily.push({
        date,
        picks_count: agg.picks,
        scored_count: scored,
        hits: agg.hits,
        misses: agg.misses,
        hit_rate_pct: scored > 0 ? (agg.hits / scored) * 100 : 0,
        avg_return_pct: scored > 0 ? agg.sum / scored : 0,
        cumulative_return_pct: agg.cum,
      });
    }
  } else {
    // 이미 일자별 집계형이면 그대로 매핑.
    for (const r of rows) {
      const date = str(r.date) ?? str(r.pick_date) ?? "";
      daily.push({
        date,
        picks_count: num(r.picks_count) ?? 0,
        scored_count: num(r.scored_count) ?? (explicitScored === 0 ? 0 : (num(r.hits) ?? 0) + (num(r.misses) ?? 0)),
        hits: num(r.hits) ?? 0,
        misses: num(r.misses) ?? 0,
        hit_rate_pct: num(r.hit_rate_pct) ?? 0,
        avg_return_pct: num(r.avg_return_pct) ?? 0,
        cumulative_return_pct: num(r.cumulative_return_pct) ?? 0,
      });
    }
  }

  const counts = (value: unknown, fallback: number): ReturnType<typeof emptyCounts> => {
    const out = emptyCounts();
    if (isRecord(value)) {
      for (const key of Object.keys(out) as (keyof typeof out)[]) {
        out[key] = num(value[key] ?? value[key.toUpperCase()]) ?? 0;
      }
    } else {
      out.buy = num(value) ?? fallback;
    }
    return out;
  };
  const hits = isPickList ? rowHits : counts(s?.hits, daily.reduce((sum, row) => sum + row.hits, 0));
  const misses = isPickList ? rowMisses : counts(s?.misses, daily.reduce((sum, row) => sum + row.misses, 0));
  const totalHits = Object.values(hits).reduce((sum, count) => sum + count, 0);
  const totalMisses = Object.values(misses).reduce((sum, count) => sum + count, 0);
  const totalScored = isPickList ? totalHits + totalMisses : explicitScored ?? totalHits + totalMisses;
  const sumReturns = daily.reduce((sum, row) => sum + row.avg_return_pct * (row.scored_count ?? 0), 0);
  return {
    ok: raw.ok !== false,
    summary: {
      total_scored: totalScored,
      hits,
      misses,
      hit_rate_pct: (isPickList ? null : num(s?.hit_rate_pct)) ?? (totalScored > 0 ? totalHits / totalScored * 100 : 0),
      avg_return_pct: (isPickList ? null : num(s?.avg_return_pct)) ?? (totalScored > 0 ? sumReturns / totalScored : 0),
      cumulative_return_pct: (isPickList ? null : num(s?.cumulative_return_pct)) ?? sumReturns,
    },
    daily_records: daily,
    scored_rows: isPickList ? scoredRows : undefined,
  };
}

function emptyCounts() {
  return { buy: 0, rotate: 0, risk_off: 0, sell: 0, hold: 0, neutral: 0 };
}

function emptySummary(): ScorecardResponse["summary"] {
  return {
    total_scored: 0,
    hits: emptyCounts(),
    misses: emptyCounts(),
    hit_rate_pct: 0,
    avg_return_pct: 0,
    cumulative_return_pct: 0,
  };
}

/** POST /api/replay/trigger | trigger_shadow_cycle 응답 정규화. */
function normalizeShadowCycle(raw: unknown): ShadowCycleResponse {
  const r = isRecord(raw) ? raw : {};
  return {
    ok: r.ok !== false,
    ingested_items: num(r.ingested_items) ?? 0,
    dirty_count: num(r.dirty_count) ?? 0,
    picks_count: num(r.picks_count) ?? 0,
    snapshot: isRecord(r.snapshot) ? normalizeSnapshot(r.snapshot) : undefined,
  };
}

// ---- Wave 4 정규화 어댑터 ----

const REGIMES: readonly MarketRegime[] = ["RISK_ON", "NEUTRAL", "CAUTION", "RISK_OFF"];

function regimeOf(v: unknown, fallback: MarketRegime): MarketRegime {
  const s = str(v)?.toUpperCase();
  return (s && (REGIMES as readonly string[]).includes(s) ? s : fallback) as MarketRegime;
}

function normalizeCellDelta(v: unknown): CellDeltaItem {
  const r = isRecord(v) ? v : {};
  return {
    cell_id: str(r.cell_id) ?? "",
    title_ko: str(r.title_ko) ?? str(r.title) ?? "",
    prev_score: num(r.prev_score) ?? num(r.prev_attention) ?? 0,
    curr_score: num(r.curr_score) ?? num(r.curr_attention) ?? 0,
    prev_polarity: num(r.prev_polarity) ?? 0,
    curr_polarity: num(r.curr_polarity) ?? 0,
    reason_ko: str(r.reason_ko) ?? str(r.reason) ?? "",
  };
}

/** 섹터(카테고리 창) 모멘텀 이동 정규화. 백엔드 bias BULLISH/BEARISH/MIXED → UI UP/DOWN/FLAT. */
export function normalizeSectorShift(v: unknown): SectorShift {
  const r = isRecord(v) ? v : {};
  const bias = str(r.bias)?.toUpperCase();
  // 백엔드 cockpit_engine::situation::SectorShift.bias는 "BULLISH"|"BEARISH"|"MIXED".
  // UI SectorShift.bias는 "UP"|"DOWN"|"FLAT"이므로 두 표기(기존 UP/DOWN 포함)를 모두 받는다.
  return {
    category: str(r.category) ?? "",
    avg_score: num(r.avg_score) ?? 0,
    delta_score: num(r.delta_score) ?? 0,
    bias:
      bias === "BULLISH" || bias === "UP"
        ? "UP"
        : bias === "BEARISH" || bias === "DOWN"
          ? "DOWN"
          : "FLAT",
  };
}

/** 서버 근거 행 → UI EvidenceHeadline. */
export function normalizeEvidence(v: unknown): EvidenceHeadline {
  const r = isRecord(v) ? v : {};
  return {
    site_id: str(r.site_id) ?? "",
    title: str(r.title) ?? str(r.headline) ?? "",
    url: str(r.url) ?? str(r.link) ?? "",
    published_at: str(r.published_at) ?? str(r.published) ?? null,
    route_tier: str(r.route_tier) ?? str(r.tier) ?? "",
    quality_score: num(r.quality_score) ?? num(r.quality) ?? 0,
    polarity: num(r.polarity) ?? 0,
  };
}

/** evidence 배열 응답 → EvidenceHeadline[]. */
function normalizeEvidenceList(raw: unknown): EvidenceHeadline[] {
  const list = isRecord(raw) && Array.isArray(raw.evidence)
    ? raw.evidence
    : Array.isArray(raw)
      ? raw
      : [];
  return list.map(normalizeEvidence);
}

/** 1H 정세 스냅샷 정규화. */
export function normalizeSituationSnapshot(raw: unknown): HourlySituationSnapshot {
  const r = isRecord(raw) ? raw : {};
  return {
    checked_at: str(r.checked_at) ?? "",
    kst_hour_bucket: str(r.kst_hour_bucket) ?? "",
    regime: regimeOf(r.regime, "NEUTRAL"),
    prev_regime: r.prev_regime == null ? null : regimeOf(r.prev_regime, "NEUTRAL"),
    regime_changed: bool(r.regime_changed) ?? false,
    lit_cells_count: num(r.lit_cells_count) ?? 0,
    avg_quality_score: num(r.avg_quality_score) ?? 0,
    newly_lit: (Array.isArray(r.newly_lit) ? r.newly_lit
      : Array.isArray(r.newly_lit_cells) ? r.newly_lit_cells : []).map(normalizeCellDelta),
    cooled_cells: (Array.isArray(r.cooled_cells) ? r.cooled_cells : []).map(normalizeCellDelta),
    polarity_flipped: (Array.isArray(r.polarity_flipped) ? r.polarity_flipped
      : Array.isArray(r.polarity_flips) ? r.polarity_flips : []).map(
      normalizeCellDelta,
    ),
    sector_shifts: (Array.isArray(r.sector_shifts) ? r.sector_shifts : []).map(normalizeSectorShift),
    holding_alerts_ko: strArray(r.holding_alerts_ko) ?? [],
    top_evidence: normalizeEvidenceList(r.top_evidence),
    summary_ko: str(r.summary_ko) ?? str(r.summary) ?? "",
  };
}

/** GET /api/situation/hourly | get_hourly_situation 응답 정규화. */
export function normalizeHourlySituation(raw: unknown): HourlySituationResponse {
  if (!isRecord(raw)) return { ok: false, latest: null, history: [] };
  const latest = isRecord(raw.latest) ? normalizeSituationSnapshot(raw.latest) : null;
  const history = (Array.isArray(raw.history) ? raw.history : [])
    .filter(isRecord)
    .map((h) => ({
      checked_at: str(h.checked_at) ?? "",
      kst_hour_bucket: str(h.kst_hour_bucket) ?? "",
      regime: regimeOf(h.regime, "NEUTRAL"),
      regime_changed: bool(h.regime_changed) ?? false,
      summary_ko: str(h.summary_ko) ?? "",
      lit_cells_count: num(h.lit_cells_count) ?? undefined,
      avg_quality_score: num(h.avg_quality_score) ?? undefined,
    }));
  return { ok: raw.ok !== false, latest, history };
}

const PLAYBOOK_ACTIONS: readonly PlaybookAction[] = [
  "HOLD_TREND",
  "TAKE_PROFIT_PART",
  "RISK_CAUTION",
  "STOP_LOSS_WARN",
  "REPLACE_REVIEW",
];

/**
 * 백엔드 cockpit_engine::playbook::PlaybookAction enum(SCREAMING_SNAKE_CASE 직렬화:
 * HOLD/TRIM_PROFIT/DEFEND_WATCH/CUT_LOSS_ALERT/ROTATE_CANDIDATE)을 UI PlaybookAction
 * 별칭으로 매핑한다. 이미 UI 표기("HOLD_TREND" 등)면 그대로 유지.
 */
function mapPlaybookAction(action: string): PlaybookAction | string {
  switch (action) {
    case "HOLD": return "HOLD_TREND";
    case "TRIM_PROFIT": return "TAKE_PROFIT_PART";
    case "DEFEND_WATCH": return "RISK_CAUTION";
    case "CUT_LOSS_ALERT": return "STOP_LOSS_WARN";
    case "ROTATE_CANDIDATE": return "REPLACE_REVIEW";
    default: return action;
  }
}

/** 서버 플레이북 행 → UI HoldingPlaybook. */
export function normalizePlaybook(raw: unknown): HoldingPlaybook {
  const r = isRecord(raw) ? raw : {};
  const action = mapPlaybookAction(str(r.action) ?? "HOLD_TREND");
  const urgency = str(r.urgency) ?? "LOW";
  const rc = isRecord(r.replace_candidate) ? r.replace_candidate : null;
  return {
    holding_id:
      str(r.holding_id) ??
      str(r.id) ??
      (typeof r.holding_id === "number"
        ? String(r.holding_id)
        : typeof r.id === "number"
          ? String(r.id)
          : ""),
    ticker: str(r.ticker) ?? "",
    name_ko: str(r.name_ko) ?? "",
    kind: str(r.kind) ?? "HOLDING",
    avg_entry_price: num(r.avg_entry_price) ?? num(r.avg_price),
    current_price_ref: num(r.current_price_ref) ?? num(r.current_price),
    quantity: num(r.quantity),
    pnl_pct: num(r.pnl_pct),
    action: (PLAYBOOK_ACTIONS as readonly string[]).includes(action)
      ? (action as PlaybookAction)
      : action,
    urgency,
    alert_level: str(r.alert_level) ?? "NONE",
    risk_cells_alerting: strArray(r.risk_cells_alerting) ?? [],
    bullish_cells_lit: strArray(r.bullish_cells_lit) ?? [],
    hourly_situation_impact_ko: str(r.hourly_situation_impact_ko) ?? "",
    invalidation_triggers_ko: strArray(r.invalidation_triggers_ko) ?? [],
    action_steps_ko: strArray(r.action_steps_ko) ?? [],
    evidence_headlines: normalizeEvidenceList(r.evidence_headlines),
    replace_candidate: rc
      ? {
          ticker: str(rc.ticker) ?? "",
          name_ko: str(rc.name_ko) ?? "",
          reason_ko: str(rc.reason_ko) ?? "",
          confidence: num(rc.confidence) ?? undefined,
        }
      : null,
    read_only_notice_ko: str(r.read_only_notice_ko) ?? "",
    stop_loss_ref: num(r.stop_loss_ref),
    take_profit_1_ref: num(r.take_profit_1_ref),
    take_profit_2_ref: num(r.take_profit_2_ref),
  };
}

/** GET /api/holdings/playbooks | get_holding_playbooks 응답 정규화. */
function normalizePlaybooks(raw: unknown): HoldingPlaybook[] {
  const list = isRecord(raw) && Array.isArray(raw.playbooks)
    ? raw.playbooks
    : Array.isArray(raw)
      ? raw
      : [];
  return list.map(normalizePlaybook);
}

export function normalizeTick(raw: unknown): TickMessage | null {
  if (!isRecord(raw) || raw.type !== "cockpit:tick") return null;
  const ref = isRecord(raw.picks_ref) ? raw.picks_ref : null;
  return {
    type: "cockpit:tick",
    tick_seq: num(raw.tick_seq) ?? 0,
    ts_ms: num(raw.ts_ms) ?? Date.now(),
    kst_phase: str(raw.kst_phase) ?? "PRE_OPEN",
    dart_fail_closed: bool(raw.dart_fail_closed) ?? undefined,
    market_data_mode: marketDataMode(raw.market_data_mode),
    dart_fresh: bool(raw.dart_fresh) ?? undefined,
    dart_age_sec: raw.dart_age_sec === undefined ? undefined : num(raw.dart_age_sec),
    picks_revision: num(raw.picks_revision) ?? str(raw.picks_revision) ?? undefined,
    ingested_count: num(raw.ingested_count) ?? undefined,
    dirty_cells: Array.isArray(raw.dirty_cells)
      ? raw.dirty_cells.filter((cell): cell is TickMessage["dirty_cells"][number] => typeof cell === "string" || isRecord(cell))
      : [],
    watchlist_alert: normalizeWatchlistAlert(raw.watchlist_alert),
    picks_ref: str(ref?.date) ?? str(raw.picks_ref) ?? "",
    picks_count: num(ref?.count) ?? undefined,
    connectors_summary: isRecord(raw.connectors_summary) ? normalizeConnectorSummary(raw.connectors_summary) : undefined,
    jarvis_briefing: normalizeJarvisBriefing(raw.jarvis_briefing),
    breaking_flashes: normalizeBreakingFlashes(raw.breaking_flashes),
    global_money_flow: normalizeGlobalMoneyFlow(raw.global_money_flow),
    regular_session_open: bool(raw.regular_session_open) ?? undefined,
  };
}

/** watchlist_alert: null | { ticker, level, message_ko } | [](빈 배열=없음). */
function normalizeWatchlistAlert(
  v: unknown,
): TickMessage["watchlist_alert"] {
  const item = Array.isArray(v) ? v.find(isRecord) : v;
  if (!isRecord(item)) return null;
  const ticker = str(item.ticker);
  if (!ticker) return null;
  return {
    ticker,
    level: str(item.level) ?? str(item.alert_level) ?? "NONE",
    message_ko: str(item.message_ko) ?? null,
  };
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
export function normalizeMarketPhase(value: unknown): MarketPhase | undefined {
  const phase = str(value)?.toUpperCase();
  return (["PRE_OPEN", "ACTIVE", "LOCKED", "EOD_FLAT", "SCORED", "CLOSED"] as const).find((v) => v === phase);
}

export function kstDayOfWeek(tsMs: number): number {
  return new Date(tsMs + 9 * 3600 * 1000).getUTCDay();
}

export function phaseFromKstClock(clock: string, day = kstDayOfWeek(Date.now())): MarketPhase {
  const [h, m] = clock.split(":").map((x) => parseInt(x, 10));
  const mins = h * 60 + (m || 0);
  if (mins < 7 * 60 + 45) return "PRE_OPEN";
  if (day === 0 || day === 6) return "CLOSED";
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
