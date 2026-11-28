import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { deriveCellPresentation } from "../App";
import { normalizeCell } from "../api/client";
import type { CellCounts, CellView } from "../api/types";
import { buildConduits, FlowCanvas, pointAtDistance, type FlowArc } from "../components/FlowCanvas";
import { RadialWindow } from "../components/RadialWindow";
import { CELL_CATALOG } from "../data/cells";

function renderWindow(views: CellView[], offline = false) {
  const entries = CELL_CATALOG.filter(({ windowId }) => windowId === "C09");
  const cellState = new Map(views.map((view) => [view.cell_id, view]));
  const cellPresentation = new Map(entries.map(({ cellId }) => [cellId, deriveCellPresentation(cellState.get(cellId), offline)]));
  const counts: CellCounts = { normal: 0, error: 0, unavailable: 0 };
  for (const { kind } of cellPresentation.values()) {
    counts[kind === "live-active" || kind === "live-quiet" ? "normal" : kind]++;
  }
  const { container } = render(<RadialWindow windowId="C09" titleKo="DART 공시" gridArea="C09" cells={entries}
    cellState={cellState} cellPresentation={cellPresentation} counts={counts} offline={offline}
    riskCells={new Set(["C09-06"])} traceLitCells={new Set()} traceMode={false}
    onCellClick={vi.fn()} onCellHover={vi.fn()} />);
  return (id: string) => container.querySelector(`[data-cell-id="C09-${id}"]`);
}

function live(id: string, polarity: number, score = 0, u = 1): CellView {
  return normalizeCell({ cell_id: `C09-${id}`, u, collection_status: "VERIFIED_LIVE", polarity, attention_score: score });
}

describe("셀 상태와 색상", () => {
  it("활성 극성의 ±0.25 경계, 0%와 100%, 정상 0건을 표시한다", () => {
    const cell = renderWindow([live("01", 0.25, 1, 40), live("02", -0.25), live("03", -0.249),
      live("04", 0.249), live("05", 1, 0.8, 0)]);
    expect(cell("01")).toHaveAttribute("data-tone", "bull");
    expect(cell("01")).toHaveTextContent("40곳 · 100%");
    expect(cell("01")?.querySelector(".cell-meter")).toHaveStyle("--cell-meter-pct: 100%");
    expect(cell("02")).toHaveAttribute("data-tone", "bear");
    expect(cell("02")).toHaveTextContent("1곳 · 0%");
    expect(cell("03")).toHaveAttribute("data-tone", "neutral");
    expect(cell("04")).toHaveAttribute("data-tone", "neutral");
    expect(cell("05")).toHaveAttribute("data-cell-status", "verified");
    expect(cell("05")).toHaveAttribute("data-cell-state", "live-quiet");
    expect(cell("05")).toHaveTextContent("0곳 · 정상");
    expect(cell("05")?.querySelector(".cell-meter")).toBeNull();
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("● 5 정상대기 5");
  });

  it.each([
    ["TOSS_IP_NOT_ALLOWED", "IP"], ["IP_NOT_ALLOWED", "IP"], ["KEY_MISSING", "키"], ["AUTH_REQUIRED", "키"],
    ["CIRCUIT_OPEN", "끊김"], ["OFFLINE", "끊김"], ["STALE", "지연"], ["FETCH_FAILED", "수집"], ["NEW_CODE", "수집"],
  ])("명시적 오류 %s를 짧은 한 줄로 보여 준다", (code, keyword) => {
    const cell = renderWindow([normalizeCell({ cell_id: "C09-06", w_pin: 2,
      collection_status: "ERROR", error_reason_code: code, error_detail_ko: "운영 수집 경로의 상세 사유입니다." })])("06");
    expect(cell).toHaveAttribute("data-cell-status", "error");
    expect(cell).toHaveAttribute("data-cell-state", "error");
    expect(cell?.querySelector(".cell-state-line")).toHaveTextContent(`오류 · ${keyword}`);
    expect(cell?.querySelector(".cell-meter")).toBeNull();
    expect(cell?.querySelector(".cell-badges")).toHaveTextContent("지뢰2.0x");
    expect(cell).toHaveAttribute("title", expect.stringContaining("운영 수집 경로의 상세 사유입니다."));
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-error-count", "1");
  });

  it.each([
    ["WAITING_KEY", "키 대기"], ["NOT_CONFIGURED", "키 대기"],
    ["SYNTHETIC_ONLY", "출처 대기"], ["UNOFFICIAL_ONLY", "출처 대기"],
    ["NO_VERIFIED_RECORDS", "검증 대기"], ["NO_LIVE_DATA", "검증 대기"],
  ])("%s는 운영 실패와 구별한다", (code, label) => {
    const cell = renderWindow([normalizeCell({ cell_id: "C09-06", collection_status: "ERROR", error_reason_code: code })])("06");
    expect(cell).toHaveAttribute("data-cell-status", "pending");
    expect(cell).toHaveTextContent(label);
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-error-count", "0");
  });

  it("상태가 없는 초기 데이터와 Shadow 단독 출처는 대기 상태를 유지한다", () => {
    const cell = renderWindow([
      normalizeCell({ cell_id: "C09-01", u: 4, error_reason_code: "FETCH_FAILED" }),
      { ...live("02", -1, 1), verified_sources: ["c10_shadow_feed"] },
    ]);
    expect(cell("01")).toHaveTextContent("확인 중");
    expect(cell("02")).toHaveTextContent("출처 대기");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-unavailable-count", "10");
  });

  it("수신이 끊기면 이전 검증과 오류가 모두 연결 대기로 바뀐다", () => {
    const cell = renderWindow([live("02", -1, 1), normalizeCell({ cell_id: "C09-06", collection_status: "ERROR" })], true);
    expect(cell("02")).toHaveTextContent("연결 대기");
    expect(cell("06")).toHaveTextContent("연결 대기");
    expect(screen.getByTestId("window-health-C09")).toHaveAttribute("data-error-count", "0");
    expect(screen.getByTestId("window-health-C09")).toHaveTextContent("연결 대기");
  });
});

const box = (left: number, top: number, right: number, bottom: number) => ({ left, top, right, bottom });
const frames = Array.from({ length: 10 }, (_, index) => ({
  ...box(index % 2 ? 1125 : 12, 46 + Math.floor(index / 2) * 174.4,
    index % 2 ? 1468 : 355, 210.4 + Math.floor(index / 2) * 174.4),
  id: `C${String(index + 1).padStart(2, "0")}`,
}));
const geometry = {
  gutters: [box(355, 46, 375, 908), box(1105, 46, 1125, 908)] satisfies [ReturnType<typeof box>, ReturnType<typeof box>],
  crossbar: box(388, 217, 1092, 237),
  aperture: box(674, 237, 806, 373),
  orb: box(679, 243, 801, 365),
  readout: box(698, 262, 782, 346),
  frames,
};
const arc = (fromCellId: string, burst = false): FlowArc => ({
  fromCellId, weight: 2, speed: 120, polarity: 0.5, attention: 0.3, burst,
});

describe("흐름선 경로와 마스크", () => {
  afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it("두 트렁크와 창당 한 탭을 사용하고 통로 안에서 오브 양쪽에 도착한다", () => {
    const entries = [arc("C01-01"), arc("C01-02", true), arc("C02-01"), arc("C03-02")];
    const trace = new Map([["C02-01", entries[2]]]);
    const { conduits, allowedCorridors } = buildConduits(geometry, entries, trace);
    expect(conduits).toHaveLength(2);
    expect(conduits[0].taps.map(({ arc }) => arc.fromCellId)).toEqual(["C01-02", "C03-02"]);
    expect(conduits[1].taps[0].traced).toBe(true);
    const leftTap = conduits[0].taps[0];
    const rightTap = conduits[1].taps[0];
    expect(pointAtDistance(leftTap, 0)).toMatchObject({ x: 360 });
    expect(pointAtDistance(leftTap, leftTap.length)).toMatchObject({ x: 692 });
    expect(pointAtDistance(rightTap, 0)).toMatchObject({ x: 788 });
    expect(pointAtDistance(rightTap, rightTap.length)).toMatchObject({ x: 1120 });
    for (const { taps, trunk } of conduits) {
      expect(trunk.filter((part) => "control" in part)).not.toHaveLength(0);
      for (const tap of taps) {
        for (let offset = 0; offset <= tap.length; offset += 0.5) {
          const { x, y } = pointAtDistance(tap, offset);
          expect(allowedCorridors.some((b) => x >= b.left && x <= b.right && y >= b.top && y <= b.bottom)).toBe(true);
        }
      }
    }
    expect(buildConduits(geometry, [], new Map()).conduits).toEqual([]);
    expect(buildConduits({ ...geometry, crossbar: box(388, 217, 1092, 221) }, entries, trace).conduits).toEqual([]);
  });

  it("검증된 활성 DOM 셀만 그린 뒤 마지막에 DPR 정수 좌표로 불투명 제거한다", () => {
    const events: unknown[][] = [];
    const context = {
      save: vi.fn(() => events.push(["save"])), restore: vi.fn(() => events.push(["restore"])),
      setTransform: vi.fn(), clearRect: vi.fn(), beginPath: vi.fn(), clip: vi.fn(),
      moveTo: vi.fn(), lineTo: vi.fn(), quadraticCurveTo: vi.fn(), arc: vi.fn(), fill: vi.fn(),
      lineWidth: 0, strokeStyle: "", globalAlpha: 0, globalCompositeOperation: "",
      stroke() { events.push(["stroke", this.globalCompositeOperation, this.strokeStyle]); },
      fillRect(...area: number[]) { events.push(["erase", this.globalCompositeOperation, this.globalAlpha, ...area]); },
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => context as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("Path2D", class { rect() {} });
    vi.stubGlobal("devicePixelRatio", 1.25);
    const positions = new Map([
      ["flow-canvas", box(0, 0, 1480, 920)], ["hub", box(375, 46, 1105, 908)],
      ["left", geometry.gutters[0]], ["right", geometry.gutters[1]], ["bar", geometry.crossbar],
      ["opening", geometry.aperture], ["convergence-orb", geometry.orb],
      ["convergence-orb-readout", geometry.readout], ["top-bar", box(5.2, 8.4, 370.2, 41.1)],
      ...frames.map((frame): [string, ReturnType<typeof box>] => [frame.id, frame]),
    ]);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const id = this.dataset.testid ?? this.dataset.windowId ?? this.id;
      const r = positions.get(id);
      return r ? new DOMRect(r.left, r.top, r.right - r.left, r.bottom - r.top) : new DOMRect();
    });
    const arcs = [arc("C01-01"), arc("C02-01"), arc("C03-01"), arc("C04-01")];
    const { container } = render(<div>
      <FlowCanvas arcs={arcs} eligibleCellIds={new Set(arcs.map(({ fromCellId }) => fromCellId))} paused />
      <div data-testid="top-bar" />
      <div className="center-hub" id="hub" />
      <div data-flow-gutter="left" id="left" /><div data-flow-gutter="right" id="right" />
      <div data-flow-crossbar id="bar" /><div data-flow-aperture id="opening" />
      <div data-testid="convergence-orb" /><div data-testid="convergence-orb-readout" />
      {frames.map(({ id }) => <div key={id} data-window-id={id} />)}
      {["live-active", "live-quiet", "error", "unavailable"].map((state, index) =>
        <div key={state} data-cell-id={arcs[index].fromCellId} data-cell-state={state} />)}
    </div>);
    expect(container.querySelector("canvas")).toHaveAttribute("aria-hidden", "true");
    const strokes = events.filter(([operation]) => operation === "stroke");
    expect(strokes.slice(-2)).toEqual([["stroke", "source-over", "#47586D"], ["stroke", "source-over", "#00E676"]]);
    expect(strokes.every((event, index) => event[2] === (index % 2 ? "#00E676" : "#47586D"))).toBe(true);
    const drawEvents = events.slice(events.findLastIndex(([operation]) => operation === "stroke") + 1);
    expect(drawEvents.slice(0, 2)).toEqual([["restore"], ["save"]]);
    const erasures = drawEvents.slice(2, -1);
    expect(erasures).toHaveLength(12);
    expect(erasures).toContainEqual(["erase", "destination-out", 1, 3, 7, 464, 48]);
    expect(erasures.every(([name, operation, alpha, ...area]) => name === "erase" &&
      operation === "destination-out" && alpha === 1 && area.every(Number.isInteger))).toBe(true);
  });
});
