/**
 * API 클라이언트 계약·머지 로직 검사.
 * - dirty-cell 머지 (4Hz 미만 diff, 설계서 §5.6-5)
 * - Tauri / REST 트랜스포트 분기
 * - 틱 정규화
 */

import { describe, expect, it, vi } from "vitest";
import { ApiClient, kstClock, phaseFromKstClock, normalizeTick } from "../api/client";
import type { CellView, TickMessage } from "../api/types";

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
});

describe("KST 시간 유틸", () => {
  it("kstClock은 UTC+9 시각을 반환한다", () => {
    // 2026-11-27T00:30:00Z = 09:30 KST
    expect(kstClock(Date.UTC(2026, 10, 27, 0, 30, 0))).toBe("09:30:00");
  });

  it("phaseFromKstClock 페이즈 경계", () => {
    expect(phaseFromKstClock("08:44:59")).toBe("PRE_OPEN");
    expect(phaseFromKstClock("09:00:00")).toBe("ACTIVE");
    expect(phaseFromKstClock("15:09:59")).toBe("ACTIVE");
    expect(phaseFromKstClock("15:10:00")).toBe("LOCKED");
    expect(phaseFromKstClock("15:19:59")).toBe("LOCKED");
    expect(phaseFromKstClock("15:20:00")).toBe("EOD_FLAT");
    expect(phaseFromKstClock("15:35:00")).toBe("SCORED");
  });
});
