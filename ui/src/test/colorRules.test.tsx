/**
 * 색상 분류 규칙, 외곽 셀 ERROR 표기, 창 헤더 텔레메트리, FlowCanvas 단일 코어 수렴 FX 검사.
 * - polarity >= +0.25 → Vivid Green (0, 230, 118) / <= -0.25 → Vivid Red (255, 23, 68)
 * - 중립 polarity + attention >= 0.30 → 무채색 화이트/슬레이트 셰인 (노랑/주황 금지)
 * - 미수집/키미설정/수집실패 셀 → data-cell-status="error" + ERROR 배지 ("감시 대기"/"수급 대기" 금지)
 * - FlowCanvas → [data-testid="convergence-orb"] 단일 코어 3차 베지어 수렴 + Dual-Layer ERROR 차단 + 외과적 마스크
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { FlowCanvas, type FlowArc } from "../components/FlowCanvas";
import {
  RadialWindow,
  type ExtendedCellView,
  type WindowHealthSummary,
} from "../components/RadialWindow";
import { CELL_CATALOG } from "../data/cells";
import type { MarketDataMode, TraceResponse } from "../api/types";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function cellEl(cellId: string): HTMLElement | null {
  return document.querySelector(`[data-cell-id="${cellId}"]`);
}

function mkView(
  partial: Partial<ExtendedCellView> & { polarity: number; attention_score: number },
): ExtendedCellView {
  return {
    cell_id: "",
    u: 2,
    k: 2,
    v5m: 1,
    w_pin: 1.0,
    active: true,
    collection_status: "VERIFIED_LIVE",
    ...partial,
  };
}

function mkHealth(over: Partial<WindowHealthSummary> = {}): WindowHealthSummary {
  return {
    total: 4,
    ok: 4,
    verified_live_ok: 4,
    error_count: 0,
    waiting_key: 0,
    status: "verified",
    ...over,
  };
}

function renderWindow(
  cells: Array<{ id: string; view: ExtendedCellView }>,
  extra?: {
    windowId?: string;
    titleKo?: string;
    windowHealth?: WindowHealthSummary;
    quoteMode?: MarketDataMode;
    burstCells?: ReadonlySet<string>;
    offline?: boolean;
    hydrated?: boolean;
    onSelectSector?: (sector: string) => void;
  },
): void {
  const windowId = extra?.windowId ?? "C09";
  const titleKo = extra?.titleKo ?? (windowId === "C10" ? "토스 수급·호가" : "DART 공시·실적");
  const state = new Map(cells.map((c) => [c.id, c.view]));
  render(
    <RadialWindow
      windowId={windowId}
      titleKo={titleKo}
      gridArea={windowId}
      cells={CELL_CATALOG.filter((c) => c.windowId === windowId)}
      cellState={state}
      riskCells={new Set()}
      traceLitCells={new Set()}
      traceMode={false}
      onCellClick={() => undefined}
      onCellHover={() => undefined}
      windowHealth={extra?.windowHealth}
      quoteMode={extra?.quoteMode}
      burstCells={extra?.burstCells}
      offline={extra?.offline}
      hydrated={extra?.hydrated}
      onSelectSector={extra?.onSelectSector}
    />,
  );
}

function bgOf(el: HTMLElement | null): string {
  return (el as HTMLElement | null)?.style.background ?? "";
}

describe("셀 색상 분류 (Strict Vivid Green/Red/Monochrome)", () => {
  it("polarity >= +0.25 → Vivid Green (0, 230, 118) 배경 + verified", () => {
    renderWindow([
      { id: "C09-01", view: mkView({ polarity: 0.6, attention_score: 0.8, collection_status: "VERIFIED_LIVE" }) },
    ]);
    const el = cellEl("C09-01");
    expect(bgOf(el)).toContain("0, 230, 118");
    expect(el?.getAttribute("data-tone")).toBe("bull");
    expect(el?.getAttribute("data-cell-status")).toBe("verified");
  });

  it("polarity <= -0.25 → Vivid Red (255, 23, 68) 배경 + verified", () => {
    renderWindow([
      { id: "C09-06", view: mkView({ polarity: -0.8, attention_score: 0.7, collection_status: "VERIFIED" }) },
    ]);
    const el = cellEl("C09-06");
    expect(bgOf(el)).toContain("255, 23, 68");
    expect(el?.getAttribute("data-tone")).toBe("bear");
    expect(el?.getAttribute("data-cell-status")).toBe("verified");
  });

  it("중립 polarity + attention >= 0.30 → 무채색 화이트/슬레이트 셰인 (노랑/주황 금지)", () => {
    renderWindow([{ id: "C09-09", view: mkView({ polarity: 0.1, attention_score: 0.5 }) }]);
    const el = cellEl("C09-09");
    const bg = bgOf(el);
    expect(bg).toContain("226, 232, 240");
    expect(bg).not.toContain("255, 180, 84");
    expect(bg).not.toContain("245, 196, 81");
    expect(el?.getAttribute("data-tone")).toBe("neutral");
  });

  it("중립 polarity + attention < 0.30 → 어두운 유리 (기본 배경, 강조색 없음)", () => {
    renderWindow([{ id: "C09-10", view: mkView({ polarity: 0.05, attention_score: 0.1 }) }]);
    const el = cellEl("C09-10");
    expect(bgOf(el)).toBe("");
    expect(el?.getAttribute("data-tone")).toBe("idle");
  });

  it("경계값: polarity 0.25는 Vivid Green, -0.25는 Vivid Red", () => {
    renderWindow([
      { id: "C09-01", view: mkView({ polarity: 0.25, attention_score: 0.4 }) },
      { id: "C09-08", view: mkView({ polarity: -0.25, attention_score: 0.4 }) },
    ]);
    expect(bgOf(cellEl("C09-01"))).toContain("0, 230, 118");
    expect(bgOf(cellEl("C09-08"))).toContain("255, 23, 68");
  });
});

describe("지뢰·핀 배지, ERROR 상태 및 비겹침 한국어 레이아웃", () => {
  it("C09-06/C09-07은 지뢰 배지를 가진다", () => {
    renderWindow([]);
    for (const id of ["C09-06", "C09-07"]) {
      expect(cellEl(id)?.getAttribute("data-mine")).toBe("true");
      expect(cellEl(id)?.querySelector(".cell-badge.mine")).toBeTruthy();
    }
  });

  it("서버 스냅샷 w_pin이 Pin/Mute 배지를 복원한다", () => {
    const cell = mkView({ polarity: 0.5, attention_score: 0.5 });
    renderWindow([
      { id: "C09-02", view: { ...cell, w_pin: 2 } },
      { id: "C09-03", view: { ...cell, w_pin: 0 } },
    ]);
    expect(cellEl("C09-02")?.classList.contains("pin-2")).toBe(true);
    expect(cellEl("C09-02")).toHaveTextContent("2.0x");
    expect(cellEl("C09-03")?.classList.contains("muted")).toBe(true);
    expect(cellEl("C09-03")).toHaveTextContent("0.0x");
  });

  it("미수집/키미설정/수집실패 셀은 '감시 대기'/'수급 대기' 대신 data-cell-status='error' + ERROR 배지를 출력한다", () => {
    renderWindow(
      [
        {
          id: "C05-01",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "KEY_MISSING",
            collection_error: "키 없음",
          }),
        },
        {
          id: "C05-04",
          view: mkView({
            u: 2,
            k: 1,
            v5m: 0,
            polarity: 0.45,
            attention_score: 0.62,
            collection_status: "VERIFIED_LIVE",
          }),
        },
        {
          id: "C05-05",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "FETCH_FAILED",
          }),
        },
        {
          id: "C05-06",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "CIRCUIT_OPEN",
          }),
        },
        {
          id: "C05-07",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "NO_VERIFIED_RECORDS",
            collection_error: "검증 기록 0건",
          }),
        },
        {
          id: "C05-08",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "SYNTHETIC_ONLY",
          }),
        },
        {
          id: "C05-09",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "STALE",
          }),
        },
        {
          id: "C05-10",
          view: mkView({
            u: 0,
            k: 0,
            v5m: 0,
            polarity: 0,
            attention_score: 0,
            active: false,
            collection_status: "ERROR",
            error_reason_code: "UNOFFICIAL_ONLY",
          }),
        },
      ],
      { windowId: "C05", titleKo: "조선·해운·자동차·로봇" },
    );

    const rootText = document.body.textContent ?? "";
    expect(rootText).not.toContain("감시 대기");
    expect(rootText).not.toContain("수급 대기");

    expect(cellEl("C05-01")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C05-01")?.getAttribute("data-tone")).toBe("error");
    expect(cellEl("C05-01")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C05-01")?.querySelector(".cell-err-reason")).toHaveTextContent("키미설정");
    expect(bgOf(cellEl("C05-01"))).toContain("repeating-linear-gradient");

    expect(cellEl("C05-05")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C05-05")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C05-05")?.querySelector(".cell-err-reason")).toHaveTextContent("수집실패");

    expect(cellEl("C05-06")?.querySelector(".cell-err-reason")).toHaveTextContent("회로개방");
    expect(cellEl("C05-07")?.querySelector(".cell-err-reason")).toHaveTextContent("미수집");
    expect(cellEl("C05-08")?.querySelector(".cell-err-reason")).toHaveTextContent("모의전용");
    expect(cellEl("C05-09")?.querySelector(".cell-err-reason")).toHaveTextContent("지연초과");
    expect(cellEl("C05-10")?.querySelector(".cell-err-reason")).toHaveTextContent("비공식만");

    expect(cellEl("C05-04")?.getAttribute("data-cell-status")).toBe("verified");
    expect(cellEl("C05-04")?.querySelector(".cell-ukv")).toHaveTextContent("2곳");

    const badge = screen.getByTestId("window-health-C05");
    expect(badge).toHaveTextContent("●1 · ERR 9");
    expect(badge).toHaveClass("tone-red");
    expect(badge).toHaveAttribute("data-status", "error");
  });

  it("오프라인 상태에서는 모든 셀이 ERROR + 연결끊김을 표시하고, VERIFIED_LIVE 0건 정적 응답은 0곳을 허용한다", () => {
    renderWindow(
      [
        {
          id: "C09-01",
          view: mkView({ u: 0, k: 0, v5m: 0, polarity: 0, attention_score: 0, collection_status: "VERIFIED_LIVE" }),
        },
      ],
      { windowId: "C09", offline: true },
    );
    expect(cellEl("C09-01")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C09-01")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C09-01")?.querySelector(".cell-err-reason")).toHaveTextContent("연결끊김");
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("ERROR 10");

    cleanup();
    renderWindow(
      [
        {
          id: "C09-01",
          view: mkView({ u: 0, k: 0, v5m: 0, polarity: 0, attention_score: 0, collection_status: "VERIFIED_LIVE" }),
        },
      ],
      { windowId: "C09", offline: false },
    );
    expect(cellEl("C09-01")?.getAttribute("data-cell-status")).toBe("verified");
    expect(cellEl("C09-01")?.querySelector(".cell-ukv")).toHaveTextContent("0곳");
  });

  it(".cell-head가 제목과 배지를 분리하고, 축약 순한국어(N곳·+M / 호가N) 및 미수집 셀 ERROR를 렌더링한다", () => {
    renderWindow(
      [
        {
          id: "C09-01",
          view: mkView({ u: 6, k: 2, v5m: 2, polarity: 0.6, attention_score: 0.8, w_pin: 2 }),
        },
        {
          id: "C09-02",
          view: mkView({ u: 4, k: 1, v5m: 0, polarity: 0.4, attention_score: 0.5, w_pin: 1 }),
        },
        {
          id: "C09-03",
          view: mkView({ u: 1, k: 1, v5m: 0, polarity: 0.1, attention_score: 0.25, w_pin: 1 }),
        },
        {
          id: "C09-04",
          view: mkView({ u: 2, k: 1, v5m: 1, polarity: 0.5, attention_score: 0.92, w_pin: 1 }),
        },
      ],
      { burstCells: new Set(["C09-01"]) },
    );

    const head1 = cellEl("C09-01")?.querySelector(".cell-head");
    expect(head1).toBeTruthy();
    expect(head1?.querySelector(".cell-name")).toHaveTextContent("어닝 서프라이즈");
    expect(head1?.querySelector(".cell-badges .cell-badge.pin")).toHaveTextContent("2.0x");
    expect(cellEl("C09-01")?.classList.contains("cell-burst")).toBe(true);
    expect(cellEl("C09-01")?.getAttribute("data-importance")).toBe("critical");
    expect(cellEl("C09-01")?.querySelector(".cell-sub .cell-ukv")).toHaveTextContent("6곳·+2");
    expect(cellEl("C09-01")?.querySelector(".cell-sub .attn-pill")).toHaveTextContent("80%");
    expect(cellEl("C09-01")?.textContent).not.toContain("U6·K2·V2");
    expect(cellEl("C09-01")?.getAttribute("title")).toContain("U=6 K=2 V5m=2");
    expect(cellEl("C09-01")?.getAttribute("title")).toContain("attention 0.80");

    expect(cellEl("C09-02")?.querySelector(".cell-head .cell-badges")).toBeNull();
    expect(cellEl("C09-02")?.getAttribute("data-importance")).toBe("high");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")).toHaveTextContent("4곳");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")?.textContent).not.toContain("·+");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")?.textContent).not.toContain("출처");

    expect(cellEl("C09-04")?.querySelector(".cell-ukv")).toHaveTextContent("2곳·+1");
    expect(cellEl("C09-04")?.querySelector(".cell-sub .attn-pill")).toHaveTextContent("92%");

    expect(cellEl("C09-03")?.getAttribute("data-importance")).toBe("active");
    expect(cellEl("C09-10")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C09-10")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C09-10")?.querySelector(".cell-err-reason")).toHaveTextContent("키미설정");
    expect(document.body.textContent).not.toContain("감시 대기");
  });

  it("C10 셀은 검증 시 호가N 라벨을, 미수집/SHADOW 시 수급 대기 대신 ERROR + 키미설정을 표시한다", () => {
    renderWindow(
      [{ id: "C10-01", view: mkView({ u: 3, k: 1, v5m: 1, polarity: 0.4, attention_score: 0.5 }) }],
      { windowId: "C10", titleKo: "토스 수급·호가", quoteMode: "LIVE_TOSS" },
    );
    expect(cellEl("C10-01")?.getAttribute("data-cell-status")).toBe("verified");
    expect(cellEl("C10-01")?.querySelector(".cell-ukv")).toHaveTextContent("호가3");
    expect(cellEl("C10-02")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C10-02")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C10-02")?.querySelector(".cell-err-reason")).toHaveTextContent("키미설정");
    expect(document.body.textContent).not.toContain("수급 대기");

    cleanup();
    renderWindow(
      [
        {
          id: "C10-01",
          view: { cell_id: "C10-01", u: 3, k: 1, v5m: 1, polarity: 0.4, attention_score: 0.5, w_pin: 1, active: true },
        },
      ],
      { windowId: "C10", titleKo: "토스 수급·호가", quoteMode: "SHADOW" },
    );
    expect(cellEl("C10-01")?.getAttribute("data-cell-status")).toBe("error");
    expect(cellEl("C10-01")?.querySelector(".cell-err-badge")).toHaveTextContent("ERROR");
    expect(cellEl("C10-01")?.querySelector(".cell-err-reason")).toHaveTextContent("키미설정");
    expect(screen.getByTestId("window-health-C10")).toHaveTextContent("ERROR 10");
  });
});

describe("창 헤더 텔레메트리 배지 ([data-testid=window-health-*])", () => {
  it("C09 windowHealth 누락 시 '…' neutral 이고 초록색이 아니며 섹터 버튼 ARIA 라벨을 유지한다", () => {
    renderWindow([], { windowId: "C09", titleKo: "DART 공시·실적", onSelectSector: () => undefined });
    const badge = screen.getByTestId("window-health-C09");
    expect(badge).toHaveTextContent("…");
    expect(badge).toHaveClass("tone-neutral");
    expect(badge).not.toHaveClass("tone-green");
    expect(screen.getByRole("button", { name: "C09 DART 공시·실적" })).toBeInTheDocument();
  });

  it("창 상태별 배지: 전칸 정상(●10 정상), 부분 오류(●1 · ERR 9), 커넥터 오류(✖2), 전칸 오류(ERROR 10), C10 LIVE 10", () => {
    const allC09Verified = CELL_CATALOG.filter((c) => c.windowId === "C09").map((c) => ({
      id: c.cellId,
      view: mkView({ polarity: 0.4, attention_score: 0.6 }),
    }));
    renderWindow(allC09Verified, {
      windowId: "C09",
      windowHealth: mkHealth({ status: "verified", error_count: 0 }),
    });
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("●10 정상");
    expect(screen.getByTestId("window-health-C09")).toHaveClass("tone-green");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-status", "verified");

    cleanup();
    renderWindow(allC09Verified, {
      windowId: "C09",
      windowHealth: mkHealth({ status: "error", error_count: 2 }),
    });
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("✖2");
    expect(screen.getByTestId("window-health-C09")).toHaveClass("tone-red");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-status", "error");

    cleanup();
    renderWindow([], {
      windowId: "C06",
      titleKo: "2차전지·신소재·화학",
      windowHealth: mkHealth({ total: 1, ok: 0, verified_live_ok: 0, error_count: 0, waiting_key: 1, status: "pending" }),
    });
    expect(screen.getByTestId("window-health-C06")).toHaveTextContent("ERROR 10");
    expect(screen.getByTestId("window-health-C06")).toHaveClass("tone-red");
    expect(screen.getByTestId("window-health-C06")).toHaveAttribute("data-status", "error");

    cleanup();
    const allC10Verified = CELL_CATALOG.filter((c) => c.windowId === "C10").map((c) => ({
      id: c.cellId,
      view: mkView({ polarity: 0.5, attention_score: 0.7 }),
    }));
    renderWindow(allC10Verified, {
      windowId: "C10",
      titleKo: "토스 수급·호가",
      windowHealth: mkHealth({ status: "quote", error_count: 0 }),
      quoteMode: "LIVE_TOSS",
    });
    expect(screen.getByTestId("window-health-C10")).toHaveTextContent("LIVE 10");
    expect(screen.getByTestId("window-health-C10")).toHaveClass("tone-blue");
    expect(screen.getByTestId("window-health-C10")).toHaveAttribute("data-status", "verified");
  });
});

describe("FlowCanvas 단일 코어 수렴 FX, Dual-Layer ERROR 차단, 외과적 마스크, 60fps 캐시", () => {
  function setupSingleCoreCanvasRig(options?: { withCore?: boolean; reducedMotion?: boolean }) {
    const withCore = options?.withCore ?? true;
    const strokeStyles: string[] = [];
    const fillStyles: string[] = [];
    const gradientStops: string[] = [];
    const compositeOps: string[] = [];
    const lineWidths: number[] = [];
    const clearRectCalls: Array<[number, number, number, number]> = [];
    const fillRectCalls: Array<[number, number, number, number]> = [];
    const setLineDashCalls: number[][] = [];
    const bezierCalls: Array<[number, number, number, number, number, number]> = [];
    const arcCalls: Array<{ x: number; y: number; r: number }> = [];
    let currentComposite = "source-over";
    let currentStroke = "";
    let currentFill = "";
    let currentLineWidth = 1;

    const ctx = {
      get globalCompositeOperation() {
        return currentComposite;
      },
      set globalCompositeOperation(val: string) {
        currentComposite = val;
        compositeOps.push(val);
      },
      get strokeStyle() {
        return currentStroke;
      },
      set strokeStyle(val: string) {
        currentStroke = String(val);
        strokeStyles.push(currentStroke);
      },
      get fillStyle() {
        return currentFill;
      },
      set fillStyle(val: string) {
        currentFill = String(val);
        fillStyles.push(currentFill);
      },
      get lineWidth() {
        return currentLineWidth;
      },
      set lineWidth(val: number) {
        currentLineWidth = val;
        lineWidths.push(val);
      },
      lineCap: "butt",
      lineDashOffset: 0,
      clearRect: vi.fn((x: number, y: number, w: number, h: number) => {
        clearRectCalls.push([x, y, w, h]);
      }),
      fillRect: vi.fn((x: number, y: number, w: number, h: number) => {
        fillRectCalls.push([x, y, w, h]);
      }),
      strokeRect: vi.fn(),
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      quadraticCurveTo: vi.fn(),
      bezierCurveTo: vi.fn((cp1x: number, cp1y: number, cp2x: number, cp2y: number, x: number, y: number) => {
        bezierCalls.push([cp1x, cp1y, cp2x, cp2y, x, y]);
      }),
      arc: vi.fn((x: number, y: number, r: number) => {
        arcCalls.push({ x, y, r });
      }),
      closePath: vi.fn(),
      stroke: vi.fn(),
      fill: vi.fn(),
      setTransform: vi.fn(),
      setLineDash: vi.fn((seg: number[]) => {
        setLineDashCalls.push([...seg]);
      }),
      createRadialGradient: vi.fn(() => ({
        addColorStop: (_offset: number, color: string) => {
          gradientStops.push(color);
        },
      })),
    };

    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
      (() => ctx) as unknown as typeof HTMLCanvasElement.prototype.getContext,
    );

    if (options?.reducedMotion !== undefined) {
      vi.spyOn(window, "matchMedia").mockImplementation(
        ((query: string) => ({
          matches: query.includes("prefers-reduced-motion") ? options.reducedMotion : false,
          media: query,
          onchange: null,
          addListener: vi.fn(),
          removeListener: vi.fn(),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
          dispatchEvent: vi.fn(),
        })) as unknown as typeof window.matchMedia,
      );
    }

    const rafCallbacks: FrameRequestCallback[] = [];
    const rafSpy = vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => undefined);

    const topBar = document.createElement("header");
    topBar.setAttribute("data-testid", "top-bar");
    const topBarSpy = vi.spyOn(topBar, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1280, 30));

    const hub = document.createElement("section");
    hub.setAttribute("data-hub-anchor", "");
    const hubSpy = vi.spyOn(hub, "getBoundingClientRect").mockReturnValue(new DOMRect(300, 100, 680, 780));

    const rectSpies = [topBarSpy, hubSpy];
    const domNodes: HTMLElement[] = [topBar, hub];

    if (withCore) {
      const core = document.createElement("section");
      core.setAttribute("data-testid", "signal-convergence-core");
      rectSpies.push(vi.spyOn(core, "getBoundingClientRect").mockReturnValue(new DOMRect(300, 220, 680, 166)));

      const orb = document.createElement("div");
      orb.setAttribute("data-testid", "convergence-orb");
      // (579, 246, 122, 122) → center (640, 307), radius 61
      rectSpies.push(vi.spyOn(orb, "getBoundingClientRect").mockReturnValue(new DOMRect(579, 246, 122, 122)));

      const orbReadout = document.createElement("div");
      orbReadout.setAttribute("data-testid", "convergence-orb-readout");
      rectSpies.push(vi.spyOn(orbReadout, "getBoundingClientRect").mockReturnValue(new DOMRect(599, 266, 82, 82)));

      const intakeTextRow = document.createElement("li");
      intakeTextRow.setAttribute("data-flow-mask", "text");
      rectSpies.push(vi.spyOn(intakeTextRow, "getBoundingClientRect").mockReturnValue(new DOMRect(312, 250, 240, 34)));

      const picksCard = document.createElement("section");
      picksCard.setAttribute("data-testid", "kospi-prime-picks");
      rectSpies.push(vi.spyOn(picksCard, "getBoundingClientRect").mockReturnValue(new DOMRect(310, 420, 330, 220)));

      const orderCard = document.createElement("section");
      orderCard.setAttribute("data-testid", "manual-order-window");
      rectSpies.push(vi.spyOn(orderCard, "getBoundingClientRect").mockReturnValue(new DOMRect(650, 420, 320, 380)));

      orb.append(orbReadout);
      core.append(intakeTextRow, orb);
      hub.append(core, picksCard, orderCard);
    }

    const cellBull = document.createElement("button");
    cellBull.setAttribute("data-cell-id", "C09-01");
    cellBull.setAttribute("data-cell-status", "verified");
    rectSpies.push(vi.spyOn(cellBull, "getBoundingClientRect").mockReturnValue(new DOMRect(40, 240, 90, 44)));

    const cellMine = document.createElement("button");
    cellMine.setAttribute("data-cell-id", "C09-06");
    cellMine.setAttribute("data-cell-status", "verified");
    rectSpies.push(vi.spyOn(cellMine, "getBoundingClientRect").mockReturnValue(new DOMRect(40, 320, 90, 44)));

    const cellLower = document.createElement("button");
    cellLower.setAttribute("data-cell-id", "C05-04");
    cellLower.setAttribute("data-cell-status", "verified");
    rectSpies.push(vi.spyOn(cellLower, "getBoundingClientRect").mockReturnValue(new DOMRect(1100, 680, 90, 44)));

    const cellError = document.createElement("button");
    cellError.setAttribute("data-cell-id", "C05-01");
    cellError.setAttribute("data-cell-status", "error");
    rectSpies.push(vi.spyOn(cellError, "getBoundingClientRect").mockReturnValue(new DOMRect(1100, 560, 90, 44)));

    domNodes.push(cellBull, cellMine, cellLower, cellError);
    document.body.append(...domNodes);

    return {
      ctx,
      strokeStyles,
      fillStyles,
      gradientStops,
      compositeOps,
      lineWidths,
      clearRectCalls,
      fillRectCalls,
      setLineDashCalls,
      bezierCalls,
      arcCalls,
      rafCallbacks,
      rafSpy,
      rectSpies,
      cleanupDom: () => {
        for (const node of domNodes) node.remove();
      },
    };
  }

  it("VERIFIED 아크만 [data-testid=convergence-orb] 중심으로 수렴하고 ERROR 셀은 0개 발사하며 Zone 2 하늘길을 clearRect로 지우지 않는다", () => {
    const rig = setupSingleCoreCanvasRig({ withCore: true });
    try {
      const arcs: FlowArc[] = [
        {
          fromCellId: "C09-01",
          weight: 4,
          speedMs: 900,
          polarity: 0.7,
          collectionStatus: "VERIFIED_LIVE",
          verified: true,
          burst: 1.0,
          burstAtMs: 1000,
        },
        {
          fromCellId: "C09-06",
          weight: 3,
          speedMs: 850,
          polarity: -0.8,
          collectionStatus: "VERIFIED",
          verified: true,
        },
        {
          fromCellId: "C05-01",
          weight: 5,
          speedMs: 600,
          polarity: 0.9,
          collectionStatus: "ERROR",
          verified: false,
        },
      ];
      render(<FlowCanvas arcs={arcs} trace={null} />);

      expect(rig.rafCallbacks.length).toBeGreaterThanOrEqual(1);
      rig.rafCallbacks.shift()!(1000);

      // 1. Every bezierCurveTo call ends within <= 8px of orb center (640, 307)
      // 2. Only 2 verified conduits × 4 layers = 8 bezierCurveTo calls (ERROR cell C05-01 emits 0)
      expect(rig.bezierCalls).toHaveLength(8);
      for (const [, , , , endX, endY] of rig.bezierCalls) {
        const dist = Math.hypot(endX - 640, endY - 307);
        expect(dist).toBeLessThanOrEqual(8);
      }
      // Also confirm no emitter at C05-01 (1100..1190, 560..604)
      expect(rig.arcCalls.some((a) => a.x >= 1095 && a.y >= 555)).toBe(false);

      // 3. Strict Vivid Green/Red, ZERO amber/yellow/gold/desaturated/ambient-blue
      const allColors = [...rig.strokeStyles, ...rig.fillStyles, ...rig.gradientStops].join(" ");
      expect(allColors).toContain("rgba(255, 255, 255, 0.28)");
      expect(allColors).toContain("0, 230, 118");
      expect(allColors).toContain("255, 23, 68");
      expect(allColors).not.toContain("255, 180, 84");
      expect(allColors).not.toContain("245, 196, 81");
      expect(allColors).not.toContain("77, 159, 255");
      expect(allColors).not.toContain("47, 212, 138");
      expect(allColors).not.toContain("255, 84, 112");

      expect(rig.compositeOps).toContain("lighter");
      expect(rig.compositeOps).toContain("destination-out");
      expect(rig.compositeOps[rig.compositeOps.length - 1]).toBe("source-over");
      expect(rig.setLineDashCalls.some((d) => d.length > 0)).toBe(true);

      // 4. Each polarized stream draws 5..8 radial-gradient comet heads (2 streams -> 10..16 comet grads + up to 2 accretion grads)
      expect(rig.ctx.createRadialGradient.mock.calls.length).toBeGreaterThanOrEqual(10);

      // 5. Burst on C09-01 spawns concentric shockwave arc() calls around (640, 307)
      const orbArcs = rig.arcCalls.filter((a) => Math.hypot(a.x - 640, a.y - 307) < 1 && a.r >= 8);
      expect(orbArcs.length).toBeGreaterThanOrEqual(1);

      // 6. Stage A surgical clearRect: clears top-bar & Zone 3 cards (+2px inset), NEVER wipes full center-hub [301, 101, 678, 778]
      expect(rig.clearRectCalls).toContainEqual([0, 0, 1280, 30]);
      expect(rig.clearRectCalls).toContainEqual([312, 422, 326, 216]);
      expect(rig.clearRectCalls).toContainEqual([652, 422, 316, 376]);
      expect(rig.clearRectCalls).not.toContainEqual([301, 101, 678, 778]);

      // 7. Stage B soft scrim masks [data-flow-mask="text"] & [data-testid="convergence-orb-readout"]
      expect(rig.fillStyles).toContain("rgba(0, 0, 0, 0.76)");
      expect(rig.fillRectCalls).toContainEqual([312, 250, 240, 34]);
      expect(rig.arcCalls.some((a) => Math.hypot(a.x - 640, a.y - 307) < 1 && a.r <= 28)).toBe(true);

      // 8. 60fps geometry cache: 0 getBoundingClientRect calls on steady frame at +16ms
      for (const spy of rig.rectSpies) spy.mockClear();
      rig.rafCallbacks.shift()!(1016);
      const remeasures = rig.rectSpies.reduce((sum, spy) => sum + spy.mock.calls.length, 0);
      expect(remeasures).toBe(0);
    } finally {
      rig.cleanupDom();
    }
  });

  it("DOM data-cell-status='error' 셀은 signalFlows 및 TRACE FLOW에서도 0개 FX로 차단된다", () => {
    const rig = setupSingleCoreCanvasRig({ withCore: true });
    try {
      const signalFlows: FlowArc[] = [
        { fromCellId: "C05-04", weight: 3, speedMs: 800, polarity: 0.65, collectionStatus: "VERIFIED_LIVE" },
      ];
      const trace: TraceResponse = {
        ok: true,
        ticker: "005930",
        name_ko: "삼성전자",
        cause_cells: ["C05-01", "C09-01"],
        risk_cells: [],
        flows: [
          { from_cell: "C05-01", weight: 4, speed_ms: 700, polarity: 0.8 },
          { from_cell: "C09-01", weight: 3, speed_ms: 750, polarity: 0.9 },
        ],
      };
      render(<FlowCanvas signalFlows={signalFlows} arcs={[{ fromCellId: "C09-01", weight: 2, speedMs: 800, polarity: 0.9, burst: 1.0, burstAtMs: 1000 }]} trace={trace} />);
      rig.rafCallbacks.shift()!(1000);

      // Only C09-01 (verified) draws 4 bezier layers; C05-01 (DOM data-cell-status="error") draws 0
      expect(rig.bezierCalls).toHaveLength(4);
      const allColors = [...rig.strokeStyles, ...rig.fillStyles, ...rig.gradientStops].join(" ");
      expect(allColors).toContain("41, 121, 255");
      expect(allColors).toContain("0, 230, 118");
      expect(Math.max(...rig.lineWidths)).toBeGreaterThan(10);
    } finally {
      rig.cleanupDom();
    }
  });

  it("signalFlows 미마운트 폴백(.center-hub 상단 중앙) 및 prefers-reduced-motion 정적 스냅샷을 지원한다", () => {
    const rig = setupSingleCoreCanvasRig({ withCore: false, reducedMotion: true });
    try {
      const signalFlows: FlowArc[] = [
        { fromCellId: "C09-01", weight: 3, speedMs: 850, polarity: 0.7, collectionStatus: "VERIFIED_LIVE" },
      ];
      render(<FlowCanvas signalFlows={signalFlows} trace={null} />);

      // reducedMotion draws synchronously on mount without queuing continuous rAF loop
      expect(rig.rafSpy).not.toHaveBeenCalled();
      expect(rig.bezierCalls).toHaveLength(4);
      // Fallback target for hub (300, 100, 680, 780): x = 640, y = 100 + min(210, max(120, 780*0.23)) = 279.4
      for (const [, , , , endX, endY] of rig.bezierCalls) {
        expect(Math.hypot(endX - 640, endY - 279.4)).toBeLessThanOrEqual(8);
      }
      // Pre-merge fallback preserves full hub clearRect [301, 101, 678, 778] when orb/core is not mounted
      expect(rig.clearRectCalls).toContainEqual([301, 101, 678, 778]);
    } finally {
      rig.cleanupDom();
    }
  });
});
