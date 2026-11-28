/**
 * 색상 분류 규칙, 창 헤더 텔레메트리, 비겹침 셀 레이아웃, FlowCanvas FX 검사.
 * - polarity >= +0.25 → 에메랄드 / <= -0.25 → 크림슨
 * - 중립 polarity + attention >= 0.30 → 무채색 화이트/슬레이트 셰인 (노랑/주황 금지)
 * - attention < 0.30 → 어두운 유리 (기본 배경)
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { FlowCanvas, type FlowArc } from "../components/FlowCanvas";
import { RadialWindow, type WindowHealthSummary } from "../components/RadialWindow";
import { CELL_CATALOG } from "../data/cells";
import type { CellView, MarketDataMode, TraceResponse } from "../api/types";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function cellEl(cellId: string): HTMLElement | null {
  return document.querySelector(`[data-cell-id="${cellId}"]`);
}

function mkView(
  partial: Partial<CellView> & { polarity: number; attention_score: number },
): CellView {
  return {
    cell_id: "",
    u: 2,
    k: 2,
    v5m: 1,
    w_pin: 1.0,
    active: true,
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
  cells: Array<{ id: string; view: CellView }>,
  extra?: {
    windowId?: string;
    titleKo?: string;
    windowHealth?: WindowHealthSummary;
    quoteMode?: MarketDataMode;
    burstCells?: ReadonlySet<string>;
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
      onSelectSector={extra?.onSelectSector}
    />,
  );
}

function bgOf(el: HTMLElement | null): string {
  return (el as HTMLElement | null)?.style.background ?? "";
}

describe("셀 색상 분류 (Strict Red/Green/Monochrome)", () => {
  it("polarity >= +0.25 → 에메랄드 배경", () => {
    renderWindow([{ id: "C09-01", view: mkView({ polarity: 0.6, attention_score: 0.8 }) }]);
    const el = cellEl("C09-01");
    expect(bgOf(el)).toContain("47, 212, 138");
    expect(el?.getAttribute("data-tone")).toBe("bull");
  });

  it("polarity <= -0.25 → 크림슨 배경", () => {
    renderWindow([{ id: "C09-06", view: mkView({ polarity: -0.8, attention_score: 0.7 }) }]);
    const el = cellEl("C09-06");
    expect(bgOf(el)).toContain("255, 84, 112");
    expect(el?.getAttribute("data-tone")).toBe("bear");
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

  it("경계값: polarity 0.25는 에메랄드, -0.25는 크림슨", () => {
    renderWindow([
      { id: "C09-01", view: mkView({ polarity: 0.25, attention_score: 0.4 }) },
      { id: "C09-08", view: mkView({ polarity: -0.25, attention_score: 0.4 }) },
    ]);
    expect(bgOf(cellEl("C09-01"))).toContain("47, 212, 138");
    expect(bgOf(cellEl("C09-08"))).toContain("255, 84, 112");
  });
});

describe("지뢰·핀 배지 및 비겹침 한국어 레이아웃", () => {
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

  it(".cell-head가 제목과 배지를 분리하고, 축약 순한국어(N곳·+M / 호가N) 표기와 importance/burst 속성을 렌더링한다", () => {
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

    // 배지가 없는 일반 셀은 .cell-badges를 생략하고 N곳 만 간결하게 표시한다
    expect(cellEl("C09-02")?.querySelector(".cell-head .cell-badges")).toBeNull();
    expect(cellEl("C09-02")?.getAttribute("data-importance")).toBe("high");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")).toHaveTextContent("4곳");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")?.textContent).not.toContain("·+");
    expect(cellEl("C09-02")?.querySelector(".cell-ukv")?.textContent).not.toContain("출처");

    expect(cellEl("C09-04")?.querySelector(".cell-ukv")).toHaveTextContent("2곳·+1");
    expect(cellEl("C09-04")?.querySelector(".cell-sub .attn-pill")).toHaveTextContent("92%");

    expect(cellEl("C09-03")?.getAttribute("data-importance")).toBe("active");
    expect(cellEl("C09-10")?.getAttribute("data-importance")).toBe("standby");
    expect(cellEl("C09-10")?.querySelector(".cell-standby")).toHaveTextContent("감시 대기");
  });

  it("C10 셀은 간결한 호가N 라벨과 수급 대기를 표시한다", () => {
    renderWindow(
      [{ id: "C10-01", view: mkView({ u: 3, k: 1, v5m: 1, polarity: 0.4, attention_score: 0.5 }) }],
      { windowId: "C10", titleKo: "토스 수급·호가" },
    );
    expect(cellEl("C10-01")?.querySelector(".cell-ukv")).toHaveTextContent("호가3");
    expect(cellEl("C10-02")?.querySelector(".cell-standby")).toHaveTextContent("수급 대기");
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

  it("C09 상태별 배지: verified → ●0(green), error → ✖N(red), pending → 대기(neutral)", () => {
    const { rerender } = render(
      <RadialWindow
        windowId="C09"
        titleKo="DART 공시·실적"
        gridArea="C09"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
        windowHealth={mkHealth({ status: "verified", error_count: 0 })}
      />,
    );
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("●0");
    expect(screen.getByTestId("window-health-C09")).toHaveClass("tone-green");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-status", "verified");

    rerender(
      <RadialWindow
        windowId="C09"
        titleKo="DART 공시·실적"
        gridArea="C09"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
        windowHealth={mkHealth({ status: "error", error_count: 1 })}
      />,
    );
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("✖1");
    expect(screen.getByTestId("window-health-C09")).toHaveClass("tone-red");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-status", "error");

    rerender(
      <RadialWindow
        windowId="C09"
        titleKo="DART 공시·실적"
        gridArea="C09"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
        windowHealth={mkHealth({ status: "pending", error_count: 0, verified_live_ok: 0 })}
      />,
    );
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("대기");
    expect(screen.getByTestId("window-health-C09")).toHaveClass("tone-neutral");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-status", "pending");
  });

  it("모든 커넥터가 API 키 대기인 창(C06 등 total>0 && waiting_key>=total)은 '키대기' neutral을 표시한다", () => {
    const { rerender } = render(
      <RadialWindow
        windowId="C06"
        titleKo="2차전지·신소재·화학"
        gridArea="C06"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
        windowHealth={mkHealth({
          total: 1,
          ok: 0,
          verified_live_ok: 0,
          error_count: 0,
          waiting_key: 1,
          status: "pending",
        })}
      />,
    );
    const badge = screen.getByTestId("window-health-C06");
    expect(badge).toHaveTextContent("키대기");
    expect(badge).toHaveClass("tone-neutral");
    expect(badge).toHaveAttribute("data-status", "pending");

    rerender(
      <RadialWindow
        windowId="C06"
        titleKo="2차전지·신소재·화학"
        gridArea="C06"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
        windowHealth={mkHealth({
          total: 4,
          ok: 1,
          verified_live_ok: 0,
          error_count: 0,
          waiting_key: 1,
          status: "pending",
        })}
      />,
    );
    expect(screen.getByTestId("window-health-C06")).toHaveTextContent("대기");
  });

  it("C10 시세 모드별 배지: error → ✖N, LIVE_TOSS → LIVE(blue), PUBLIC_* → 시세, SHADOW → 모의, 기본 → 호가", () => {
    const cases: Array<{
      health: WindowHealthSummary;
      mode?: MarketDataMode;
      text: string;
      tone: string;
    }> = [
      { health: mkHealth({ status: "quote", error_count: 2 }), mode: "LIVE_TOSS", text: "✖2", tone: "tone-red" },
      { health: mkHealth({ status: "quote", error_count: 0 }), mode: "LIVE_TOSS", text: "LIVE", tone: "tone-blue" },
      { health: mkHealth({ status: "quote", error_count: 0 }), mode: "PUBLIC_KRX", text: "시세", tone: "tone-neutral" },
      { health: mkHealth({ status: "quote", error_count: 0 }), mode: "PUBLIC_DELAYED", text: "시세", tone: "tone-neutral" },
      { health: mkHealth({ status: "quote", error_count: 0 }), mode: "SHADOW", text: "모의", tone: "tone-neutral" },
      { health: mkHealth({ status: "quote", error_count: 0 }), mode: undefined, text: "호가", tone: "tone-neutral" },
    ];

    const { rerender } = render(
      <RadialWindow
        windowId="C10"
        titleKo="토스 수급·호가"
        gridArea="C10"
        cells={[]}
        cellState={new Map()}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
      />,
    );
    expect(screen.getByTestId("window-health-C10")).toHaveTextContent("…");

    for (const c of cases) {
      rerender(
        <RadialWindow
          windowId="C10"
          titleKo="토스 수급·호가"
          gridArea="C10"
          cells={[]}
          cellState={new Map()}
          riskCells={new Set()}
          traceLitCells={new Set()}
          traceMode={false}
          onCellClick={() => undefined}
          onCellHover={() => undefined}
          windowHealth={c.health}
          quoteMode={c.mode}
        />,
      );
      const badge = screen.getByTestId("window-health-C10");
      expect(badge).toHaveTextContent(c.text);
      expect(badge).toHaveClass(c.tone);
    }
  });
});

describe("FlowCanvas 4-layer FX, 60fps 지오메트리 캐시, 색상 규율", () => {
  function setupCanvasRig() {
    const strokeStyles: string[] = [];
    const fillStyles: string[] = [];
    const gradientStops: string[] = [];
    const compositeOps: string[] = [];
    const lineWidths: number[] = [];
    const clearRectCalls: Array<[number, number, number, number]> = [];
    const setLineDashCalls: number[][] = [];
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
      strokeRect: vi.fn(),
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      quadraticCurveTo: vi.fn(),
      arc: vi.fn(),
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

    const rafCallbacks: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => undefined);

    const hub = document.createElement("section");
    hub.setAttribute("data-hub-anchor", "");
    const hubRectSpy = vi
      .spyOn(hub, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(300, 200, 400, 300));

    const topBar = document.createElement("header");
    topBar.setAttribute("data-testid", "top-bar");
    const topBarRectSpy = vi
      .spyOn(topBar, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(0, 0, 1280, 30));

    const cellBull = document.createElement("button");
    cellBull.setAttribute("data-cell-id", "C09-01");
    const bullRectSpy = vi
      .spyOn(cellBull, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(40, 240, 90, 44));

    const cellMine = document.createElement("button");
    cellMine.setAttribute("data-cell-id", "C09-06");
    const mineRectSpy = vi
      .spyOn(cellMine, "getBoundingClientRect")
      .mockReturnValue(new DOMRect(40, 320, 90, 44));

    document.body.append(topBar, hub, cellBull, cellMine);

    return {
      strokeStyles,
      fillStyles,
      gradientStops,
      compositeOps,
      lineWidths,
      clearRectCalls,
      setLineDashCalls,
      rafCallbacks,
      rectSpies: [hubRectSpy, topBarRectSpy, bullRectSpy, mineRectSpy],
      cleanupDom: () => {
        topBar.remove();
        hub.remove();
        cellBull.remove();
        cellMine.remove();
      },
    };
  }

  it("평시 화이트 허브 프레임 + 적/녹 레이저·플라즈마 + 60fps 지오메트리 캐시 + source-over 후처리 clearRect", () => {
    const rig = setupCanvasRig();
    try {
      const arcs: FlowArc[] = [
        { fromCellId: "C09-01", weight: 4, speedMs: 900, polarity: 0.7, burst: 0.8, burstAtMs: 1000 },
        { fromCellId: "C09-06", weight: 3, speedMs: 850, polarity: -0.8 },
      ];
      render(<FlowCanvas arcs={arcs} trace={null} />);

      expect(rig.rafCallbacks.length).toBeGreaterThanOrEqual(1);
      rig.rafCallbacks.shift()!(1000);

      // 평시 허브 프레임은 중립 화이트 아웃라인(0.28), 앰비언트 블루/노랑/금색 금지
      const allColors = [...rig.strokeStyles, ...rig.fillStyles, ...rig.gradientStops].join(" ");
      expect(allColors).toContain("rgba(255, 255, 255, 0.28)");
      expect(allColors).not.toContain("77, 159, 255");
      expect(allColors).not.toContain("255, 180, 84");
      expect(allColors).not.toContain("245, 196, 81");

      // 적/녹 4레이어 & 지뢰 링 & lighter 합성
      expect(allColors).toContain("0, 230, 118");
      expect(allColors).toContain("47, 212, 138");
      expect(allColors).toContain("255, 59, 92");
      expect(allColors).toContain("255, 84, 112");
      expect(rig.compositeOps).toContain("lighter");
      expect(rig.setLineDashCalls.some((d) => d.length > 0)).toBe(true);

      // 후처리 clearRect가 source-over 상태에서 허브 내부 및 상단 상태바를 보호한다
      expect(rig.compositeOps[rig.compositeOps.length - 1]).toBe("source-over");
      expect(rig.clearRectCalls).toContainEqual([301, 201, 398, 298]);
      expect(rig.clearRectCalls).toContainEqual([0, 0, 1280, 30]);

      // 60fps 지오메트리 캐시: 16ms 뒤 다음 프레임에서는 DOM getBoundingClientRect를 재호출하지 않는다
      for (const spy of rig.rectSpies) spy.mockClear();
      rig.rafCallbacks.shift()!(1016);
      const remeasures = rig.rectSpies.reduce((sum, spy) => sum + spy.mock.calls.length, 0);
      expect(remeasures).toBe(0);
    } finally {
      rig.cleanupDom();
    }
  });

  it("TRACE FLOW 잠금 시 Electric Blue(41, 121, 255) 스캐너와 arcs의 burst 상속을 사용한다", () => {
    const rig = setupCanvasRig();
    try {
      const arcs: FlowArc[] = [
        { fromCellId: "C09-01", weight: 2, speedMs: 800, polarity: 0.9, burst: 1.0, burstAtMs: 1000 },
      ];
      const trace: TraceResponse = {
        ok: true,
        ticker: "005930",
        name_ko: "삼성전자",
        cause_cells: ["C09-01"],
        risk_cells: [],
        flows: [{ from_cell: "C09-01", weight: 2, speed_ms: 800, polarity: 0.9 }],
      };
      render(<FlowCanvas arcs={arcs} trace={trace} />);
      rig.rafCallbacks.shift()!(1000);

      const allColors = [...rig.strokeStyles, ...rig.fillStyles, ...rig.gradientStops].join(" ");
      expect(allColors).toContain("41, 121, 255");
      expect(allColors).toContain("0, 230, 118");
      expect(allColors).not.toContain("255, 180, 84");
      // burst=1.0 상속으로 블룸 선폭이 9px 이상으로 증폭된다 (미상속 weight=2는 ~7.26px)
      expect(Math.max(...rig.lineWidths)).toBeGreaterThan(9);
    } finally {
      rig.cleanupDom();
    }
  });
});
