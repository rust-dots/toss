/**
 * API 클라이언트 계약·머지 로직 검사.
 * - dirty-cell 머지 (4Hz 미만 diff, 설계서 §5.6-5)
 * - Tauri / REST 트랜스포트 분기
 * - 틱 정규화
 */

import { describe, expect, it, vi } from "vitest";
import {
  ApiClient,
  kstClock,
  phaseFromKstClock,
  normalizeTick,
  normalizeAccountSummary,
  normalizeCell,
  normalizeSnapshot,
  normalizeConnectorHealth,
  normalizeConnectorSummary,
  normalizeScorecard,
  normalizeHourlySituation,
  normalizePick,
  normalizePlaybook,
  normalizeSectorShift,
  normalizeEvidence,
} from "../api/client";
import type { CellView, TickMessage } from "../api/types";
import type { WebSocketLike } from "../api/client";

function mkCell(id: string, over: Partial<CellView> = {}): CellView {
  return {
    cell_id: id, u: 1, k: 1, v5m: 0, polarity: 0.2,
    attention_score: 0.3, w_pin: 1.0, active: true, ...over,
  };
}

function mkClient(deps: Partial<ConstructorParameters<typeof ApiClient>[0]> = {}): ApiClient {
  return new ApiClient({
    hasTauri: () => false,
    fetchFn: (async () => {
      throw new Error("network disabled in test");
    }) as never,
    wsFactory: (() => {
      throw new Error("ws disabled in test");
    }) as never,
    ...deps,
  });
}

describe("mergeDirtyCells", () => {
  it("dirty 셀만 갱신하고 나머지는 보존한다", () => {
    const client = mkClient();
    const current = new Map<string, CellView>([
      ["C03-02", mkCell("C03-02", { u: 3, attention_score: 0.6 })],
      ["C10-06", mkCell("C10-06", { u: 2, attention_score: 0.4 })],
    ]);
    const tick: TickMessage = {
      type: "cockpit:tick", tick_seq: 1, ts_ms: Date.now(),
      kst_phase: "ACTIVE", dart_fail_closed: false,
      dirty_cells: ["C03-02"], watchlist_alert: null, picks_ref: "p1",
    };
    const merged = client.mergeDirtyCells(current, tick);
    expect(merged.get("C03-02")!.attention_score).toBeCloseTo(0.7); // +0.1 증가
    expect(merged.get("C03-02")!.u).toBe(3); // 기존 유지
    expect(merged.get("C10-06")!.attention_score).toBeCloseTo(0.4); // 미변경
    expect(merged.get("C10-06")!.active).toBe(true);
  });

  it("현재 없는 dirty 셀은 신규 생성한다", () => {
    const client = mkClient();
    const merged = client.mergeDirtyCells(new Map(), {
      type: "cockpit:tick", tick_seq: 2, ts_ms: Date.now(),
      kst_phase: "ACTIVE", dart_fail_closed: false,
      dirty_cells: ["C02-04", "C09-06"], watchlist_alert: null, picks_ref: "",
    });
    expect(merged.size).toBe(2);
    expect(merged.get("C02-04")!.active).toBe(true);
    expect(merged.get("C09-06")!.attention_score).toBeGreaterThan(0);
  });

  it("dirty_cells가 비어 있으면 원본과 동일하다", () => {
    const client = mkClient();
    const current = new Map([["C01-01", mkCell("C01-01")]]);
    const merged = client.mergeDirtyCells(current, {
      type: "cockpit:tick", tick_seq: 3, ts_ms: Date.now(),
      kst_phase: "LOCKED", dart_fail_closed: true,
      dirty_cells: [], watchlist_alert: null, picks_ref: "",
    });
    expect(merged.get("C01-01")).toEqual(current.get("C01-01"));
  });
});

describe("트랜스포트 분기", () => {
  it("Tauri 감지 시 invoke를 호출한다 (set_cell_pin)", async () => {
    const invoke = vi.fn(async (_cmd: string, args?: Record<string, unknown>) => ({
      ok: true, cell_id: (args as { cell_id: string }).cell_id, w_pin: 2.0, recalculated_picks_count: 3,
    }));
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    const r = await client.setCellPin("C09-02", 2.0);
    expect(invoke).toHaveBeenCalledWith("set_cell_pin", { cell_id: "C09-02", weight: 2.0 });
    expect(r.recalculated_picks_count).toBe(3);
  });

  it("Tauri 없이 REST 실패 시 예외를 던진다 (오프라인 폴백 트리거)", async () => {
    const client = mkClient();
    await expect(client.getInitialSnapshot()).rejects.toThrow();
  });

  it("get_recommended_picks는 Tauri에서 date 인자를 전달한다", async () => {
    const invoke = vi.fn(async () => ({ ok: true, pick_date: "20261127", picks: [] }));
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    await client.getRecommendedPicks("20261127");
    expect(invoke).toHaveBeenCalledWith("get_recommended_picks", { date: "20261127" });
  });

  it("Tauri TRACE FLOW와 셀 근거 요청에 두 가지 IPC 키를 모두 전달한다", async () => {
    const flows = [{ from_cell: "C02-03", weight: 2.6, speed_ms: 735, polarity: -0.4 }];
    const invoke = vi.fn(async (cmd: string) => cmd === "trace_ticker"
      ? { ok: true, ticker: "000660", flows }
      : { ok: true, evidence: [{ title: "공시 원문" }] });
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    expect((await client.traceTicker("000660")).flows).toEqual(flows);
    expect((await client.getCellEvidence("C02-03"))[0].title).toBe("공시 원문");
    expect(invoke.mock.calls).toEqual([
      ["trace_ticker", { code: "000660", ticker: "000660" }],
      ["get_cell_evidence", { cellId: "C02-03", cell_id: "C02-03" }],
    ]);
  });

  it("StrictMode 구독 해제 이후 같은 API 클라이언트로 소켓을 다시 연결한다", () => {
    const sockets: WebSocketLike[] = [];
    const onOffline = vi.fn();
    const onTick = vi.fn();
    const client = mkClient({
      wsFactory: () => {
        const socket: WebSocketLike = {
          readyState: 0, close: () => socket.onclose?.(), onopen: null, onerror: null, onclose: null, onmessage: null,
        };
        sockets.push(socket);
        return socket;
      },
    });
    client.subscribeTick(onTick, onOffline)();
    const stop = client.subscribeTick(onTick, onOffline);
    expect(sockets).toHaveLength(2);
    sockets[0].onmessage?.({ data: { type: "cockpit:tick", tick_seq: 1 } });
    sockets[1].onmessage?.({ data: { type: "cockpit:tick", tick_seq: 2 } });
    stop();
    expect(onOffline).not.toHaveBeenCalled();
    expect(onTick).toHaveBeenCalledTimes(1);
    expect(onTick).toHaveBeenCalledWith(expect.objectContaining({ tick_seq: 2 }));
  });
});

describe("normalizeTick", () => {
  it("cockpit:tick 프레임을 정규화한다", () => {
    const t = normalizeTick({
      type: "cockpit:tick", tick_seq: 7, ts_ms: 1000,
      kst_phase: "ACTIVE", dart_fail_closed: true,
      dirty_cells: ["C01-01"], watchlist_alert: null, picks_ref: "x",
    });
    expect(t).not.toBeNull();
    expect(t!.tick_seq).toBe(7);
    expect(t!.dirty_cells).toEqual(["C01-01"]);
  });

  it("다른 타입이나 malformed 프레임은 null", () => {
    expect(normalizeTick({ type: "other" })).toBeNull();
    expect(normalizeTick(null)).toBeNull();
    expect(normalizeTick("junk")).toBeNull();
  });

  it("시장 모드, DART 신선도, 픽과 수집 변경, WARN 경보 메타데이터를 보존한다", () => {
    const meta = {
      market_data_mode: "PUBLIC_KRX", dart_fresh: false, dart_age_sec: 61, picks_revision: 8, ingested_count: 19,
    };
    expect(normalizeTick({
      type: "cockpit:tick", ...meta,
      watchlist_alert: [{ ticker: "005930", level: "WARN", message_ko: "공시 확인" }],
    })).toMatchObject({ ...meta, watchlist_alert: { ticker: "005930", level: "WARN", message_ko: "공시 확인" } });
  });

  it("DirtyCellDto(객체) dirty_cells를 서버 실측값으로 병합한다", () => {
    const client = mkClient();
    const current = new Map<string, CellView>([
      ["C03-02", mkCell("C03-02", { u: 1, attention_score: 0.2, active: false })],
    ]);
    const merged = client.mergeDirtyCells(current, {
      type: "cockpit:tick", tick_seq: 9, ts_ms: Date.now(),
      kst_phase: "ACTIVE", dart_fail_closed: false,
      dirty_cells: [
        {
          cell_id: "C03-02",
          attention_score: 0.8,
          polarity: -0.5,
          w_pin: 2.0,
          independent_sources: 5,
          categories: 3,
          velocity_5m: 4,
          is_mine: 0,
          color: "crimson",
        },
      ],
      watchlist_alert: null, picks_ref: "",
    } as never);
    const c = merged.get("C03-02")!;
    expect(c.u).toBe(5); // independent_sources → u
    expect(c.k).toBe(3); // categories → k
    expect(c.v5m).toBe(4); // velocity_5m → v5m
    expect(c.attention_score).toBeCloseTo(0.8); // 서버 실측값 그대로
    expect(c.polarity).toBeCloseTo(-0.5);
    expect(c.w_pin).toBe(2.0);
    expect(c.active).toBe(true);
  });

  it("문자열과 객체 dirty_cells가 섞여 있어도 둘 다 처리한다", () => {
    const client = mkClient();
    const merged = client.mergeDirtyCells(new Map(), {
      type: "cockpit:tick", tick_seq: 10, ts_ms: Date.now(),
      kst_phase: "ACTIVE", dart_fail_closed: false,
      dirty_cells: [
        "C01-01",
        { cell_id: "C02-02", attention_score: 0.5, independent_sources: 2, categories: 1, velocity_5m: 1, polarity: 0.1, w_pin: 1.0 },
      ],
      watchlist_alert: null, picks_ref: "",
    } as never);
    expect(merged.get("C01-01")!.attention_score).toBeCloseTo(0.1); // 문자열 diff +0.1
    expect(merged.get("C02-02")!.attention_score).toBeCloseTo(0.5); // 객체 실측값
    expect(merged.get("C02-02")!.u).toBe(2);
  });
});

describe("KST 시간 유틸", () => {
  it("kstClock은 UTC+9 시각을 반환한다", () => {
    // 2026-11-27T00:30:00Z = 09:30 KST
    expect(kstClock(Date.UTC(2026, 10, 27, 0, 30, 0))).toBe("09:30:00");
  });

  it("phaseFromKstClock 페이즈 경계", () => {
    expect(phaseFromKstClock("07:44:59", 1)).toBe("PRE_OPEN");
    expect(phaseFromKstClock("07:45:00", 1)).toBe("ACTIVE");
    expect(phaseFromKstClock("15:09:59", 1)).toBe("ACTIVE");
    expect(phaseFromKstClock("15:10:00", 1)).toBe("LOCKED");
    expect(phaseFromKstClock("15:19:59", 1)).toBe("LOCKED");
    expect(phaseFromKstClock("15:20:00", 1)).toBe("EOD_FLAT");
    expect(phaseFromKstClock("15:35:00", 1)).toBe("SCORED");
    expect(phaseFromKstClock("08:00:00", 6)).toBe("CLOSED");
    expect(phaseFromKstClock("15:40:00", 0)).toBe("CLOSED");
  });
});

describe("Dual-Schema 정규화 어댑터", () => {
  it("레거시 요약의 오류 건수를 복원하고 창별 실측이 없으면 생략한다", () => {
    const legacy = { total: 40, ok: 38, degraded: 2, waiting_key: 0 };
    expect(normalizeSnapshot({ connectors_summary: legacy }).connectors_summary).toMatchObject({
      ...legacy, error_count: 2, by_window: undefined,
    });
    expect(normalizeTick({ type: "cockpit:tick" })?.connectors_summary).toBeUndefined();
  });

  it("요약 REST와 틱에서 실증 건수, 오류 원천과 최신성 계약을 유지한다", async () => {
    const payload = {
      total: 40, ok: 38, degraded: 2, waiting_key: 0, error_count: 1, verified_live_ok: 30,
      open_circuit_count: 1, error_sites: [{
        site_id: "c01_fred_csv", category: "C01", circuit_state: "OPEN",
        consecutive_failures: 3, last_failure_at: "2026-11-27T01:00:01Z",
      }], error_sites_omitted: 0,
      newest_success_at: "2026-11-27T01:00:00Z", newest_success_age_sec: 2, max_success_age_sec: 18,
      by_window: { C01: { total: 8, ok: 6, verified_live_ok: 6, error_count: 1, waiting_key: 1, status: "error" } },
    };
    const fetchFn = vi.fn<typeof fetch>(async () => new Response(JSON.stringify(payload)));
    expect(await mkClient({ fetchFn }).getConnectorSummary()).toMatchObject(payload);
    expect(fetchFn.mock.calls[0]?.[0]).toContain("/api/health/summary");
    expect(normalizeTick({ type: "cockpit:tick", connectors_summary: payload })?.connectors_summary).toMatchObject(payload);
    expect(normalizeConnectorSummary({ by_window: { C01: { runnable: 1 } } }).by_window).toEqual({});
  });

  it("snapshot cells를 CellView로 정규화한다 (independent_sources/categories/velocity_5m)", () => {
    const snap = normalizeSnapshot({
      ok: true,
      ts_ms: 1,
      phase: "ACTIVE",
      kst_phase: "active",
      dart_fresh_sec: 3,
      dart_fail_closed: false,
      cells: [
        {
          cell_id: "C01-01",
          attention_score: 0.7,
          polarity: 0.4,
          w_pin: 1.0,
          independent_sources: 4,
          categories: 2,
          velocity_5m: 3,
          is_mine: 0,
          focus_tickers: "[]",
          color: "emerald",
        },
      ],
      picks: [
        {
          rank_no: 1,
          ticker: "005930",
          name_ko: "삼성전자",
          jev_action: "BUY",
          trace_cells: ["C03-02"],
          entry_price_guide: 70000,
          take_profit_guide: 77000,
          stop_loss_guide: 66500,
          confidence: 0.82,
          catalyst_summary_ko: "반도체 수급",
        },
      ],
      holdings: [],
      connectors_summary: { total: 40, ok: 38, degraded: 2, waiting_key: 0 },
    });
    const c = snap.cells[0];
    expect(c.u).toBe(4);
    expect(c.k).toBe(2);
    expect(c.v5m).toBe(3);
    expect(c.attention_score).toBeCloseTo(0.7);
    expect(c.active).toBe(true);
    const p = snap.picks[0];
    expect(p.rank).toBe(1);
    expect(p.jev_verdict).toBe("BUY");
    expect(p.cause_cells).toEqual(["C03-02"]);
    expect(p.ref_entry).toBe(70000);
    expect(p.ref_target).toBe(77000);
    expect(p.ref_stop).toBe(66500);
    expect(p.score).toBeCloseTo(0.82);
    expect(p.reasoning_ko).toBe("반도체 수급");
  });

  it("ConnectorHealth canonical 필드를 정규화한다", () => {
    const h = normalizeConnectorHealth({
      ok: true,
      dart_last_ok_at: "2026-11-27T00:00:00Z",
      dart_fail_closed: false,
      connectors: [
        {
          site_id: "c03_naver_news",
          category: "C03",
          route_tier: "T1_OFFICIAL_REST",
          circuit_state: "closed",
          last_latency_ms: 120,
          tokens_available: 42,
          bucket_per_min: 60,
          key_configured: 0,
          env_var: "NAVER_API_KEY",
        },
      ],
    });
    const c = h.connectors[0];
    expect(c.tier).toBe("T1_OFFICIAL_REST");
    expect(c.circuit_state).toBe("CLOSED"); // toUpperCase
    expect(c.latency_ms).toBe(120);
    expect(c.token_bucket).toEqual({ capacity: 60, remaining: 42, refill_per_min: 60 });
    expect(c.env_keys_ok).toBe(false);
    expect(c.missing_env_keys).toEqual(["NAVER_API_KEY"]);
  });

  it("Scorecard 종목별 scored row를 일자별 집계로 변환한다", () => {
    const s = normalizeScorecard({
      ok: true,
      daily_records: [
        { pick_date: "20261127", ticker: "005930", forward_return_pct: 2.0, hit: true },
        { pick_date: "20261127", ticker: "000660", forward_return_pct: -1.0, hit: false },
        { pick_date: "20261126", ticker: "035420", forward_return_pct: 4.0, hit: true },
      ],
    });
    expect(s.daily_records).toHaveLength(2);
    const d27 = s.daily_records.find((d) => d.date === "20261127")!;
    expect(d27.picks_count).toBe(2);
    expect(d27.hits).toBe(1);
    expect(d27.misses).toBe(1);
    expect(d27.hit_rate_pct).toBeCloseTo(50);
    expect(d27.avg_return_pct).toBeCloseTo(0.5);
    expect(d27.cumulative_return_pct).toBeCloseTo(1.0);
    expect(s.summary.total_scored).toBe(3);
    expect(s.summary.hit_rate_pct).toBeCloseTo(66.66666666666666);
  });

  it("SELL의 hit를 집계하고 0건은 채점 대기로 보존한다", () => {
    const sell = { pick_date: "20261127", ticker: "005930", jev_action: "SELL", hit: true, forward_return_pct: -2 };
    const miss = { pick_date: "20261127", ticker: "035720", jev_action: "ROTATE", hit: false, forward_return_pct: -1 };
    const scored = normalizeScorecard({ daily_records: [sell, miss] });
    expect(scored.summary).toMatchObject({ total_scored: 2, hits: { sell: 1 }, misses: { rotate: 1 }, hit_rate_pct: 50 });
    expect(scored.scored_rows?.map((row) => row.hit)).toEqual([true, false]);
    const pending = normalizeScorecard({ summary: { scored_count: 0 }, daily_records: [miss] });
    expect(pending.summary.total_scored).toBe(0);
    expect(pending.daily_records[0]).toMatchObject({ scored_count: 0, hits: 0, misses: 0 });
    expect(pending.scored_rows?.[0].hit).toBeNull();
  });

  it("픽의 SELL과 감시·저장 응답의 WARN을 보존한다", async () => {
    const holding = { id: 7, ticker: "005930", name_ko: "삼성전자", kind: "WATCH" as const, alert_level: "WARN" };
    const invoke = vi.fn(async (cmd: string) => cmd === "get_watchlist" ? { holdings: [holding] } : holding);
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    expect(normalizePick({ jev_action: "SELL" }).jev_verdict).toBe("SELL");
    expect((await client.getWatchlist()).holdings[0]).toMatchObject({ id: "7", kind: "WATCH", alert_level: "WARN" });
    expect(await client.upsertWatchlistHolding(holding)).toMatchObject({ alert_level: "WARN" });
  });

  it("normalizePick은 백엔드 품질 메타(quality_score 등 5종)를 전달한다", () => {
    const p = normalizePick({
      rank: 1,
      ticker: "005930",
      name_ko: "삼성전자",
      jev_action: "BUY",
      confidence: 0.9,
      quality_score: 88,
      quality_grade: "GOLD",
      independent_sources_u: 5,
      cross_window_k: 3,
      official_source_backed: true,
    });
    expect(p.quality_score).toBe(88);
    expect(p.quality_grade).toBe("GOLD");
    expect(p.independent_sources_u).toBe(5);
    expect(p.cross_window_k).toBe(3);
    expect(p.official_source_backed).toBe(true);
  });

  it("normalizePick은 품질 메타가 null이면 필드를 undefined로 둔다(스냅샷 호환)", () => {
    const p = normalizePick({
      rank: 2,
      ticker: "000660",
      name_ko: "SK하이닉스",
      jev_action: "BUY",
      confidence: 0.7,
      quality_score: null,
      quality_grade: null,
      independent_sources_u: null,
      cross_window_k: null,
      official_source_backed: null,
    });
    expect(p.quality_score).toBeUndefined();
    expect(p.quality_grade).toBeUndefined();
    expect(p.independent_sources_u).toBeUndefined();
    expect(p.cross_window_k).toBeUndefined();
    expect(p.official_source_backed).toBeUndefined();
  });

  it("normalizeSectorShift는 BULLISH/BEARISH/MIXED를 UP/DOWN/FLAT으로 변환한다", () => {
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.6, delta_score: 0.15, bias: "BULLISH" }).bias).toBe("UP");
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.4, delta_score: -0.2, bias: "BEARISH" }).bias).toBe("DOWN");
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.5, delta_score: 0.0, bias: "MIXED" }).bias).toBe("FLAT");
    // 기존 UI 표기(UP/DOWN)도 유지된다.
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.6, delta_score: 0.1, bias: "UP" }).bias).toBe("UP");
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.4, delta_score: -0.1, bias: "DOWN" }).bias).toBe("DOWN");
    // 알 수 없는 값은 FLAT 폴백.
    expect(normalizeSectorShift({ category: "C03", avg_score: 0.5, delta_score: 0, bias: "SOMETHING" }).bias).toBe("FLAT");
  });

  it("normalizePlaybook은 Rust enum 액션(HOLD 등)을 UI 별칭으로 매핑한다", () => {
    const mk = (action: string): string =>
      normalizePlaybook({ ticker: "005930", name_ko: "삼성전자", action }).action;
    expect(mk("HOLD")).toBe("HOLD_TREND");
    expect(mk("TRIM_PROFIT")).toBe("TAKE_PROFIT_PART");
    expect(mk("DEFEND_WATCH")).toBe("RISK_CAUTION");
    expect(mk("CUT_LOSS_ALERT")).toBe("STOP_LOSS_WARN");
    expect(mk("ROTATE_CANDIDATE")).toBe("REPLACE_REVIEW");
    // 이미 UI 표기면 그대로 유지된다.
    expect(mk("HOLD_TREND")).toBe("HOLD_TREND");
    expect(mk("TAKE_PROFIT_PART")).toBe("TAKE_PROFIT_PART");
    expect(mk("RISK_CAUTION")).toBe("RISK_CAUTION");
    expect(mk("STOP_LOSS_WARN")).toBe("STOP_LOSS_WARN");
    expect(mk("REPLACE_REVIEW")).toBe("REPLACE_REVIEW");
  });
});

describe("Wave 4: 종합상황실 API 계약", () => {
  it("getHourlySituation은 REST에서 GET /api/situation/hourly를 호출한다", async () => {
    const fetchFn = vi.fn(async () =>
      ({
        ok: true,
        json: async () => ({
          ok: true,
          latest: { checked_at: "2026-11-27T01:00:00Z", kst_hour_bucket: "10:00", regime: "RISK_ON" },
          history: [],
        }),
      }) as never,
    );
    const client = mkClient({ fetchFn: fetchFn as never });
    const r = await client.getHourlySituation();
    expect(fetchFn).toHaveBeenCalledWith(
      expect.stringContaining("/api/situation/hourly"),
      expect.objectContaining({ headers: { Accept: "application/json" } }),
    );
    expect(r.ok).toBe(true);
    expect(r.latest?.regime).toBe("RISK_ON");
  });

  it("getHourlySituation은 Tauri에서 get_hourly_situation을 호출한다", async () => {
    const invoke = vi.fn(async () => ({ ok: true, latest: null, history: [] }));
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    await client.getHourlySituation();
    expect(invoke).toHaveBeenCalledWith("get_hourly_situation", {});
  });

  it("getHoldingPlaybooks은 Tauri에서 get_holding_playbooks를 호출한다", async () => {
    const invoke = vi.fn(async () => ({ playbooks: [{ ticker: "005930", name_ko: "삼성전자", action: "HOLD_TREND" }] }));
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke as never });
    const r = await client.getHoldingPlaybooks();
    expect(invoke).toHaveBeenCalledWith("get_holding_playbooks", {});
    expect(r).toHaveLength(1);
    expect(r[0].action).toBe("HOLD_TREND");
  });

  it("getCellEvidence는 REST 경로에 cellId를 인코딩한다", async () => {
    const fetchFn = vi.fn(async () =>
      ({
        ok: true,
        json: async () => ({ evidence: [{ site_id: "dart", title: "t", url: "u", quality_score: 90 }] }),
      }) as never,
    );
    const client = mkClient({ fetchFn: fetchFn as never });
    const r = await client.getCellEvidence("C03-02");
    expect(fetchFn).toHaveBeenCalledWith(
      expect.stringContaining("/api/cells/C03-02/evidence"),
      expect.objectContaining({ headers: { Accept: "application/json" } }),
    );
    expect(r).toHaveLength(1);
    expect(r[0].quality_score).toBe(90);
  });

  it("triggerHourlyCheck은 POST /api/situation/check로 situation을 반환한다", async () => {
    const fetchFn = vi.fn(async (_path: string, _init?: RequestInit) =>
      ({
        ok: true,
        json: async () => ({ ok: true, situation: { checked_at: "x", regime: "CAUTION", regime_changed: true } }),
      }) as never,
    );
    const client = mkClient({ fetchFn: fetchFn as never });
    const r = await client.triggerHourlyCheck();
    expect(fetchFn.mock.calls[0]?.[0]).toContain("/api/situation/check");
    expect((fetchFn.mock.calls[0]?.[1] as RequestInit | undefined)?.method).toBe("POST");
    expect(r.ok).toBe(true);
    expect(r.situation?.regime).toBe("CAUTION");
  });

  it("triggerHourlyCheck은 { ok, latest } 래퍼도 situation으로 파싱한다", async () => {
    const history = [{ checked_at: "x", regime: "NEUTRAL", summary_ko: "이전 정세" }];
    const fetchFn = vi.fn(async (_path: string, _init?: RequestInit) =>
      ({
        ok: true,
        json: async () => ({ ok: true, latest: { checked_at: "y", regime: "RISK_OFF", regime_changed: true }, history }),
      }) as never,
    );
    const client = mkClient({ fetchFn: fetchFn as never });
    const r = await client.triggerHourlyCheck();
    expect(r.ok).toBe(true);
    expect(r.situation?.regime).toBe("RISK_OFF");
    expect(r.history).toEqual(history);
  });

  it("triggerHourlyCheck은 situation과 latest가 모두 없으면 null을 반환한다", async () => {
    const fetchFn = vi.fn(async (_path: string, _init?: RequestInit) =>
      ({
        ok: true,
        json: async () => ({ ok: true }),
      }) as never,
    );
    const client = mkClient({ fetchFn: fetchFn as never });
    const r = await client.triggerHourlyCheck();
    expect(r.ok).toBe(true);
    expect(r.situation).toBeNull();
  });

  it("normalizeHourlySituation은 malformed 입력을 크래시 없이 빈 응답으로 만든다", () => {
    const r = normalizeHourlySituation(null);
    expect(r.ok).toBe(false);
    expect(r.latest).toBeNull();
    expect(r.history).toEqual([]);
  });

  it("normalizeSituationSnapshot은 dual-schema 필드를 정규화한다", () => {
    const s = normalizeHourlySituation({
      ok: true,
      latest: {
        checked_at: "2026-11-27T01:00:00Z",
        kst_hour_bucket: "10:00",
        regime: "risk_on",
        prev_regime: "NEUTRAL",
        regime_changed: true,
        lit_cells_count: 7,
        avg_quality_score: 71.4,
        newly_lit: [{ cell_id: "C03-02", title: "HBM", prev_attention: 0.3, curr_attention: 0.7, reason: "뉴스 유입" }],
        cooled_cells: [],
        polarity_flipped: [],
        sector_shifts: [{ category: "C03", avg_score: 0.6, delta_score: 0.15, bias: "up" }],
        holding_alerts_ko: ["삼성전자 주의"],
        top_evidence: [{ site_id: "d", headline: "h", link: "l", quality: 80 }],
        summary_ko: "요약",
      },
      history: [{ kst_hour_bucket: "09:00", regime: "NEUTRAL", regime_changed: false, summary_ko: "이전" }],
    });
    const l = s.latest!;
    expect(l.regime).toBe("RISK_ON");
    expect(l.prev_regime).toBe("NEUTRAL");
    expect(l.newly_lit[0].curr_score).toBeCloseTo(0.7);
    expect(l.newly_lit[0].title_ko).toBe("HBM");
    expect(l.newly_lit[0].reason_ko).toBe("뉴스 유입");
    expect(l.sector_shifts[0].bias).toBe("UP");
    expect(l.top_evidence[0].title).toBe("h");
    expect(l.top_evidence[0].url).toBe("l");
    expect(l.top_evidence[0].quality_score).toBe(80);
    expect(s.history[0].regime).toBe("NEUTRAL");
  });

  it("normalizePlaybook은 참고가·무효화 조건·교체 후보를 정규화한다", () => {
    const pb = normalizePlaybook({
      id: 12,
      ticker: "005930",
      name_ko: "삼성전자",
      kind: "HOLDING",
      avg_price: 71500,
      current_price: 73400,
      quantity: 20,
      pnl_pct: 2.66,
      action: "TAKE_PROFIT_PART",
      urgency: "MEDIUM",
      stop_loss_ref: 68200,
      take_profit_1_ref: 78000,
      take_profit_2_ref: 82000,
      alert_level: "WATCH",
      risk_cells_alerting: ["C01-03"],
      bullish_cells_lit: ["C03-02"],
      hourly_situation_impact_ko: "긍정적",
      invalidation_triggers_ko: ["환율 1420원"],
      action_steps_ko: ["1차 익절 검토"],
      evidence_headlines: [{ site_id: "d", title: "t", url: "u", quality_score: 88 }],
      replace_candidate: { ticker: "000660", name_ko: "SK하이닉스", reason_ko: "강도 우위" },
      read_only_notice_ko: "읽기 전용",
    });
    expect(pb.holding_id).toBe("12");
    expect(pb.avg_entry_price).toBe(71500);
    expect(pb.current_price_ref).toBe(73400);
    expect(pb.action).toBe("TAKE_PROFIT_PART");
    expect(pb.stop_loss_ref).toBe(68200);
    expect(pb.take_profit_2_ref).toBe(82000);
    expect(pb.invalidation_triggers_ko).toEqual(["환율 1420원"]);
    expect(pb.replace_candidate?.ticker).toBe("000660");
    expect(pb.evidence_headlines[0].quality_score).toBe(88);
  });

  it("normalizeEvidence는 route_tier/polarity 폴백을 처리한다", () => {
    const ev = normalizeEvidence({ site_id: "s", headline: "h", link: "u", tier: "T0_OFFICIAL_REST", quality: 55, polarity: -0.4 });
    expect(ev.title).toBe("h");
    expect(ev.url).toBe("u");
    expect(ev.route_tier).toBe("T0_OFFICIAL_REST");
    expect(ev.quality_score).toBe(55);
    expect(ev.polarity).toBeCloseTo(-0.4);
  });
});

describe("Wave 10 account and verified signals", () => {
  it("reads decimal summaries via REST and Tauri without using buying power as cash", async () => {
    const payload = { account_summary: {
      status: "connected", as_of: "2026-11-27T01:23:00Z", total_valuation_krw: "123456789012345678.25",
      unrealized_pnl_krw: "-12.5", return_pct: "0", buying_power_krw: "71000", currency_scope: "KRW_POSITIONS",
    }, regular_session_open: false };
    const fetchFn = vi.fn(async () => Response.json(payload));
    const tauriInvoke = vi.fn().mockResolvedValue(payload);
    const rest = new ApiClient({ fetchFn, hasTauri: () => false });
    const native = new ApiClient({ tauriInvoke, hasTauri: () => true });
    const summary = await rest.getAccountSummary();
    expect(summary).toMatchObject({
      status: "connected", cashBalanceKrw: null, totalValuationKrw: "123456789012345678.25",
      unrealizedPnlKrw: "-12.5", returnPct: "0", regularSessionOpen: false,
    });
    expect(await native.getAccountSummary()).toEqual(summary);
    expect(fetchFn).toHaveBeenCalledWith(expect.stringMatching(/\/api\/v1\/account\/summary$/), expect.objectContaining({ cache: "no-store" }));
    expect(tauriInvoke).toHaveBeenCalledWith("get_account_summary", {});
  });

  it("uses an explicit force refresh on both transports and preserves saved-key state on failures", async () => {
    const failure = { keys_configured: true, connected: false, unavailable_reason_code: "toss_ip_not_allowed",
      client_secret: "synthetic-value" };
    const fetchFn = vi.fn(async () => Response.json(failure, { status: 403 }));
    const tauriInvoke = vi.fn().mockRejectedValue(failure);
    for (const client of [mkClient({ fetchFn }), mkClient({ hasTauri: () => true, tauriInvoke })]) {
      const result = await client.getAccountSummary(true);
      expect(result).toMatchObject({ keysConfigured: true, status: "error", connectionIssue: "toss_ip_not_allowed" });
      expect(JSON.stringify(result)).not.toMatch(/client_secret|synthetic-value/);
    }
    expect(fetchFn).toHaveBeenCalledWith(expect.stringMatching(/\/api\/v1\/account\/summary\?refresh=1$/),
      expect.objectContaining({ cache: "no-store" }));
    expect(tauriInvoke).toHaveBeenCalledWith("get_account_summary", { refresh: true });
  });

  it("uses only explicit booleans from nested or root fields, including legacy readiness", async () => {
    expect(normalizeAccountSummary({ keys_configured: true, account: { keysConfigured: false } }).keysConfigured).toBe(false);
    expect(normalizeAccountSummary({ keysConfigured: true, summary: { keys_configured: "false" } }).keysConfigured).toBe(true);
    expect(normalizeAccountSummary({ connected: true, keysConfigured: "true" }).keysConfigured).toBeUndefined();
    const fetchFn = vi.fn().mockResolvedValueOnce(new Response("", { status: 404 })).mockResolvedValueOnce(Response.json({
      keys_configured: true, readiness: { connection_error_code: "toss_ip_not_allowed", account_summary: { connected: false } },
    }));
    expect(await mkClient({ fetchFn }).getAccountSummary(true)).toMatchObject({
      status: "error", connectionIssue: "toss_ip_not_allowed", keysConfigured: true,
    });
    for (const value of [false, true]) {
      const api = mkClient({ tauriInvoke: vi.fn().mockResolvedValue({ readiness: { keysConfigured: value } }), hasTauri: () => true });
      expect((await api.getTossOrderReadiness()).keys_configured).toBe(value);
    }
  });

  it("falls back to readiness on a legacy route and reports only known missing environment names", async () => {
    const fetchFn = vi.fn()
      .mockResolvedValueOnce(new Response("missing", { status: 404 }))
      .mockResolvedValueOnce(Response.json({
        enabled: false, missing_env_keys: ["TOSS_CLIENT_ID", "unexpected-value"], cash_buying_power: "71000",
      }));
    const client = new ApiClient({ fetchFn, hasTauri: () => false });
    expect(await client.getAccountSummary()).toMatchObject({
      status: "unconfigured", cashBalanceKrw: null, missingNames: ["TOSS_CLIENT_ID"],
    });
  });

  it("connects via the selected transport and sanitizes errors from the credential write", async () => {
    const credentials = { client_id: "fixture-id", client_secret: "fixture-value", account_seq: "12" };
    const fetchFn = vi.fn(async () => Response.json({ ok: true }));
    const native = new ApiClient({
      fetchFn, hasTauri: () => true,
      tauriInvoke: vi.fn().mockRejectedValue(new Error("fixture-value")),
    });
    await expect(native.saveTossCredentials(credentials)).rejects.toThrow(/^credential_connect_failed$/);
    expect(fetchFn).not.toHaveBeenCalled();

    vi.stubGlobal("location", { hostname: "127.0.0.1" });
    try {
      const rest = new ApiClient({ fetchFn, hasTauri: () => false });
      await rest.saveTossCredentials(credentials);
      expect(fetchFn).toHaveBeenCalledWith(expect.stringMatching(/\/api\/v1\/toss\/credentials$/),
        expect.objectContaining({ method: "POST", body: JSON.stringify(credentials), cache: "no-store" }));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("retains explicit cell truth for a pin patch and clears provenance on collection error", () => {
    const live = normalizeCell({
      cell_id: "C03-02", u: 3, active: true, collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
      last_verified_at: "2026-11-27T01:23:00Z",
    });
    expect(normalizeCell({ w_pin: 2 }, live)).toMatchObject({
      w_pin: 2, collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
    });
    const failed = normalizeCell({ collection_status: "ERROR", error_reason_code: "FETCH_FAILED", collection_error: "수집실패" }, live);
    expect(failed).toMatchObject({ collection_status: "ERROR", error_reason_code: "FETCH_FAILED", collection_error: "수집실패" });
    expect(failed.verified_sources).toBeUndefined();
    expect(failed.last_verified_at).toBeUndefined();
    const tick = normalizeTick({ type: "cockpit:tick", dirty_cells: [
      "C03-02", { cell_id: "C03-02", active: false, u: 0 }, "C03-03",
    ] })!;
    const merged = mkClient().mergeDirtyCells(new Map([[live.cell_id, live]]), tick);
    expect(merged.get(live.cell_id)).toMatchObject({
      active: false, u: 0, collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
    });
    expect(merged.get("C03-03")?.collection_status).toBeUndefined();
    expect(normalizeCell({ active: false, u: 0 }).collection_status).toBeUndefined();
    expect(normalizeCell({ collection_status: "UNKNOWN" }, live).verified_sources).toBeUndefined();
    const restored = normalizeCell({ collection_status: "VERIFIED", active: false, u: 0 }, failed);
    expect(restored.collection_status).toBe("VERIFIED_LIVE");
    expect(restored.error_reason_code).toBeUndefined();
    expect(normalizeConnectorSummary({ cells_error_count: 35, error_count: 0 })).toMatchObject({
      cells_error_count: 35, error_count: 0,
    });
  });

  it("omits a blank account sequence in REST and IPC and returns a normalized summary", async () => {
    const credentials = { client_id: "fixture-id", client_secret: "fixture-secret" };
    const raw = { connected: true, summary: { connected: true, mode: "LIVE_TOSS", cash_krw: "0", total_eval_krw: 42 } };
    const invoke = vi.fn().mockResolvedValue(raw);
    const fetchFn = vi.fn(async () => Response.json(raw));
    const native = new ApiClient({ hasTauri: () => true, tauriInvoke: invoke });
    expect(await native.saveTossCredentials({ ...credentials, account_seq: " " }))
      .toMatchObject({ status: "connected", cashBalanceKrw: "0", totalValuationKrw: "42" });
    expect(invoke).toHaveBeenCalledWith("save_toss_credentials", credentials);
    await native.saveTossCredentials({ ...credentials, account_seq: " 42 " });
    expect(invoke).toHaveBeenLastCalledWith("save_toss_credentials", { ...credentials, account_seq: "42" });
    for (const account_seq of ["0", "-3", "abc"]) {
      await expect(native.saveTossCredentials({ ...credentials, account_seq })).rejects.toThrow(/^invalid_credentials$/);
    }
    expect(invoke).toHaveBeenCalledTimes(2);
    vi.stubGlobal("location", { hostname: "127.0.0.1" });
    try {
      const rest = new ApiClient({ fetchFn, hasTauri: () => false });
      await rest.saveTossCredentials(credentials);
      expect(fetchFn).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ body: JSON.stringify(credentials) }));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("normalizes safe codes across 2xx and REST/IPC failures and suppresses raw messages", async () => {
    const credentials = { client_id: "fixture-id", client_secret: "fixture-secret" };
    const fetchFn = vi.fn()
      .mockResolvedValueOnce(Response.json({ connection_error_code: "toss_ip_not_allowed", error: "fixture-secret" }, { status: 403 }))
      .mockResolvedValueOnce(Response.json({ unavailable_reason_code: "toss_auth_failed" }, { status: 401 }))
      .mockResolvedValueOnce(Response.json({ error: "toss_account_not_found" }, { status: 404 }))
      .mockResolvedValueOnce(new Response("missing route", { status: 404 }))
      .mockResolvedValueOnce(Response.json({ connected: false, unavailable_reason_code: "toss_account_selection_required" }))
      .mockResolvedValueOnce(Response.json({ connected: false, message: "fixture-secret", summary: { connected: false } }))
      .mockResolvedValueOnce(Response.json({ error: "fixture-secret" }, { status: 403 }));
    vi.stubGlobal("location", { hostname: "127.0.0.1" });
    try {
      const client = new ApiClient({ fetchFn, hasTauri: () => false });
      for (const code of ["toss_ip_not_allowed", "toss_auth_failed", "toss_account_not_found",
        "service_restart_required", "toss_account_selection_required"]) {
        await expect(client.saveTossCredentials(credentials)).rejects.toThrow(new RegExp(`^${code}$`));
      }
      const failed = await client.saveTossCredentials(credentials);
      expect(failed).toMatchObject({ status: "error", connectionIssue: "credential_connect_failed" });
      expect(JSON.stringify(failed)).not.toContain(credentials.client_secret);
      await expect(client.saveTossCredentials(credentials)).rejects.toThrow(/^credential_connect_failed$/);
    } finally {
      vi.unstubAllGlobals();
    }
    const client = new ApiClient({ hasTauri: () => true, tauriInvoke: vi.fn().mockRejectedValue({
      unavailable_reason_code: "toss_ip_not_allowed", error: "fixture-secret",
    }) });
    await expect(client.saveTossCredentials(credentials)).rejects.toThrow(/^toss_ip_not_allowed$/);
    const model = normalizeAccountSummary({ connected: false, error_code: "toss_ip_not_allowed", error_message: "fixture-secret" });
    expect(model).toMatchObject({ status: "error", connectionIssue: "toss_ip_not_allowed", unavailableReason: expect.stringContaining("허용 IP 관리") });
    expect(JSON.stringify(model)).not.toContain(credentials.client_secret);
    expect(normalizeAccountSummary({ connected: true, mode: "DEGRADED", cash_krw: 14 }))
      .toMatchObject({ status: "limited", cashBalanceKrw: "14" });
  });

  it("labels backend sector scores as signals and preserves only live KOSPI evidence mappings", () => {
    const snapshot = normalizeSnapshot({ global_money_flow: {
      generated_at: "2026-11-26T16:00:00Z", regime_headline: "원천 신호 양호", market_direction: "RISK_ON",
      inflow_sectors: [{ sector_id: "C03", sector_name_ko: "반도체", score: 89, direction: "INFLOW" }],
      outflow_sectors: [{ sector_id: "C08", sector_name_ko: "금융", score: 52, direction: "OUTFLOW" }],
      top_picks: [
        { ticker: "005930", trace_cells: ["C03-02"], evidence_mode: "VERIFIED_LIVE" },
        { ticker: "000660", trace_cells: ["C03-01"], evidence_mode: "SHADOW" },
      ],
    } });
    expect(snapshot.global_money_flow).toMatchObject({
      basis: "signal", sessionDateKst: "20261127", regime: "RISK_ON", headlineKo: "원천 신호 양호",
      inflow: [{ sectorKey: "C03", labelKo: "반도체", metric: 89 }], outflow: [{ sectorKey: "C08", labelKo: "금융", metric: 52 }],
      verifiedTopPicks: [{ ticker: "005930", traceCells: ["C03-02"] }],
    });
  });
});
