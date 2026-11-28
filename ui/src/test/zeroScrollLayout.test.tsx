import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { demoConnectorsFallback, demoHourlySituation, demoScorecardFallback } from "../api/demo";
import type { BreakingFlashVerdict } from "../api/types";
import { BreakingTab, ScorecardTab, SituationTab } from "../components/HubTabs";
import { HealthTab } from "../components/HealthTab";

function nextPage(label: string): void {
  fireEvent.click(within(screen.getByRole("navigation", { name: label })).getByRole("button", { name: "▶" }));
}

describe("고정 높이 탭", () => {
  it("중앙 허브와 고정 오버레이 스타일에 스크롤 컨테이너가 없다", () => {
    const css = readFileSync(join(__dirname, "../styles/glass.css"), "utf8");
    expect(css).not.toMatch(/\boverflow(?:-[xy])?\s*:\s*(?:auto|scroll)\b/);
    expect(css).toMatch(/\.fixed-overlay\s*\{[^}]*position:\s*fixed/);
    expect(css).toMatch(/\.decision-desk\s*\{[^}]*grid-template-columns:\s*repeat\(2, minmax\(0, 1fr\)\)/);
    expect(css).toMatch(/\.center-hub\s*\{[^}]*grid-template-rows:\s*var\(--overview-h\) var\(--convergence-h\) minmax\(0, 1fr\)/);
    expect(css).toMatch(/\.manual-desk \.order-validation \{[^}]*white-space: normal;[^}]*overflow: visible;/);
  });

  it("속보는 2×2 페이지로 제한되고 필터 변경 시 첫 페이지로 돌아간다", () => {
    const flashes: BreakingFlashVerdict[] = Array.from({ length: 9 }, (_, i) => ({
      flash_id: `flash-${i}`, published_at: "2026-11-27T01:00:00Z", site_id: "fixture", source_domain: "example.com",
      category: "C03", title: `속보 ${i}`, url: "", polarity: 0, quality_grade: "A", quality_score: 90,
      matched_cells: [], urgency: "HIGH", jarvis_verdict_ko: "", buy_candidates: [], sell_avoid_candidates: [],
    }));
    const { container } = render(<BreakingTab flashes={flashes} onTrace={vi.fn()} />);
    expect(container.querySelector(".breaking-grid")).toBeInTheDocument();
    expect(screen.getAllByRole("article")).toHaveLength(4);
    nextPage("속보 페이지");
    expect(screen.getByText("속보 4")).toBeInTheDocument();
    expect(screen.queryByText("속보 0")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "매수 선별" }));
    fireEvent.click(screen.getByRole("button", { name: "전체" }));
    expect(screen.getByText("속보 0")).toBeInTheDocument();
    expect(container.querySelector("form, input, [role=dialog]")).toBeNull();
  });

  it("상황을 온도계와 섹터 막대로 표시한다", () => {
    const result = render(<SituationTab situation={demoHourlySituation("hourly_regime_shift")} />);
    expect(result.container.querySelector(".viz-thermometer")).toBeInTheDocument();
    expect(result.container.querySelectorAll(".viz-sector-row")).toHaveLength(10);
  });

  it("채점은 다섯 행, 커넥터 헬스는 여섯 행씩 보여 준다", () => {
    const score = demoScorecardFallback();
    const record = score.daily_records[0];
    const scoreView = render(<ScorecardTab scorecard={{
      ...score, daily_records: Array.from({ length: 7 }, (_, i) => ({ ...record, date: `2026110${i + 1}` })),
    }} />);
    expect(screen.getAllByRole("row")).toHaveLength(6);
    expect(screen.getByTestId("kpi-hit-rate")).toBeInTheDocument();
    nextPage("일별 채점 페이지");
    expect(screen.getAllByRole("row")).toHaveLength(3);
    scoreView.unmount();

    const health = demoConnectorsFallback();
    render(<HealthTab health={{
      ...health, connectors: Array.from({ length: 8 }, (_, i) => ({ ...health.connectors[0], site_id: `connector-${i}` })),
    }} counts={{ normal: 100, error: 0, unavailable: 0 }} presentations={new Map()} onOpenEvidence={vi.fn()} />);
    expect(screen.getAllByRole("row")).toHaveLength(7);
    expect(screen.getByTestId("tab-health").querySelector(".viz-conn-ribbon")).toBeInTheDocument();
    nextPage("커넥터 페이지");
    expect(screen.getAllByRole("row")).toHaveLength(3);
  });
});
