/**
 * 색상 분류 규칙 검사 (설계서 §3.1).
 * polarity >= +0.25 → 에메랄드 / <= -0.25 → 크림슨 /
 * 그 외 attention_score >= 0.30 → 노랑·주황 / 미만 → 어두운 유리.
 */

import { describe, expect, it } from "vitest";
import { render } from "@testing-library/react";
import { RadialWindow } from "../components/RadialWindow";
import { CELL_CATALOG } from "../data/cells";

function cellEl(cellId: string): HTMLElement | null {
  return document.querySelector(`[data-cell-id="${cellId}"]`);
}

function mkView(partial: {
  polarity: number;
  attention_score: number;
}): import("../api/types").CellView {
  return {
    cell_id: "",
    u: 2, k: 2, v5m: 1,
    polarity: partial.polarity,
    attention_score: partial.attention_score,
    w_pin: 1.0,
    active: true,
  };
}

function renderWindow(cells: Array<{ id: string; view: import("../api/types").CellView }>): void {
  const state = new Map(cells.map((c) => [c.id, c.view]));
  render(
    <RadialWindow
      windowId="C09"
      titleKo="DART 공시·실적"
      gridArea="C09"
      cells={CELL_CATALOG.filter((c) => c.windowId === "C09")}
      cellState={state}
      pins={new Map()}
      riskCells={new Set()}
      traceLitCells={new Set()}
      traceMode={false}
      onCellClick={() => undefined}
      onCellHover={() => undefined}
    />,
  );
}

function bgOf(el: HTMLElement | null): string {
  return (el as HTMLElement | null)?.style.background ?? "";
}

describe("셀 색상 분류 (§3.1)", () => {
  it("polarity >= +0.25 → 에메랄드 배경", () => {
    renderWindow([{ id: "C09-01", view: mkView({ polarity: 0.6, attention_score: 0.8 }) }]);
    const bg = bgOf(cellEl("C09-01"));
    expect(bg).toContain("47, 212, 138");
  });

  it("polarity <= -0.25 → 크림슨 배경", () => {
    renderWindow([{ id: "C09-06", view: mkView({ polarity: -0.8, attention_score: 0.7 }) }]);
    const bg = bgOf(cellEl("C09-06"));
    expect(bg).toContain("255, 84, 112");
  });

  it("중립 polarity + attention >= 0.30 → 노랑/주황 배경", () => {
    renderWindow([{ id: "C09-09", view: mkView({ polarity: 0.1, attention_score: 0.5 }) }]);
    const bg = bgOf(cellEl("C09-09"));
    expect(bg).toContain("255, 180, 84");
  });

  it("중립 polarity + attention < 0.30 → 어두운 유리 (기본 배경, 강조색 없음)", () => {
    renderWindow([{ id: "C09-10", view: mkView({ polarity: 0.05, attention_score: 0.1 }) }]);
    const el = cellEl("C09-10");
    expect(bgOf(el)).toBe("");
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

describe("지뢰·핀 배지", () => {
  it("C09-06/C09-07은 지뢰 배지를 가진다", () => {
    renderWindow([]);
    for (const id of ["C09-06", "C09-07"]) {
      expect(cellEl(id)?.getAttribute("data-mine")).toBe("true");
      expect(cellEl(id)?.querySelector(".cell-badge.mine")).toBeTruthy();
    }
  });

  it("pin 2.0은 PIN 배지 + pin-2 클래스, 0.0은 MUTE", () => {
    const state = new Map<string, import("../api/types").CellView>([
      ["C09-01", mkView({ polarity: 0.5, attention_score: 0.5 })],
    ]);
    render(
      <RadialWindow
        windowId="C09"
        titleKo="DART"
        gridArea="C09"
        cells={CELL_CATALOG.filter((c) => c.windowId === "C09")}
        cellState={state}
        pins={new Map([["C09-02", 2.0], ["C09-03", 0.0]])}
        riskCells={new Set()}
        traceLitCells={new Set()}
        traceMode={false}
        onCellClick={() => undefined}
        onCellHover={() => undefined}
      />,
    );
    expect(cellEl("C09-02")?.classList.contains("pin-2")).toBe(true);
    expect(cellEl("C09-03")?.classList.contains("muted")).toBe(true);
  });
});
