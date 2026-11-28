import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { normalizeCell } from "../api/client";
import type { BreakingFlashVerdict, FlashStockSelection } from "../api/types";
import { SignalConvergenceCore } from "../components/SignalConvergenceCore";

it("검증된 셀과 출처만 수렴시키고 TRACE와 원천 클릭을 전달한다", () => {
  const cells = new Map([
    normalizeCell({ cell_id: "C03-01", collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
      u: 2, active: true, attention_score: 0.8, polarity: 0.7 }),
    normalizeCell({ cell_id: "C09-06", collection_status: "VERIFIED_LIVE", verified_sources: ["c09_opendart_list"],
      u: 1, active: true, attention_score: 0.8, polarity: 0.7 }),
    normalizeCell({ cell_id: "C05-01", collection_status: "ERROR", u: 2, active: true, polarity: 0.9 }),
    normalizeCell({ cell_id: "C10-06", collection_status: "VERIFIED_LIVE", verified_sources: ["c10_shadow_feed"],
      u: 1, active: true, polarity: -0.8 }),
  ].map((cell) => [cell.cell_id, cell]));
  const stock: FlashStockSelection = {
    ticker: "005930", name_ko: "삼성전자", action: "BUY_CANDIDATE", is_direct_mention: true,
    is_held: false, is_mine: false, current_price: null, entry_guide: null, take_profit_guide: null,
    stop_loss_guide: null, reason_ko: "", matched_cells: ["C03-01"],
  };
  const flash: BreakingFlashVerdict = {
    flash_id: "fred", published_at: "2026-11-27T01:00:00Z", site_id: "c01_fred_api",
    source_domain: "fred.stlouisfed.org", category: "C01", title: "금리 관측", url: "https://fred.stlouisfed.org/series/DGS10",
    polarity: 0.5, quality_grade: "A", quality_score: 90, matched_cells: ["C03-01", "C05-01"],
    urgency: "HIGH", jarvis_verdict_ko: "", buy_candidates: [stock], sell_avoid_candidates: [],
  };
  const onTraceTicker = vi.fn();
  const onSelectCell = vi.fn();
  const { container } = render(<SignalConvergenceCore cells={cells} errorCellCount={98} verifiedConnectorsCount={2}
    breakingFlashes={[flash, { ...flash, flash_id: "shadow", title: "그림자 헤드라인", site_id: "c10_shadow_feed" }]}
    onTraceTicker={onTraceTicker} onSelectCell={onSelectCell} />);
  expect(container.querySelectorAll("[data-signal-rail]")).toHaveLength(2);
  const bullish = screen.getByTestId("scc-bull-intake");
  expect(bullish).toHaveTextContent("FRED");
  expect(bullish).not.toHaveTextContent("C05-01");
  expect(bullish).not.toHaveTextContent("그림자 헤드라인");
  const bearish = screen.getByTestId("scc-bear-intake");
  expect(bearish).toHaveTextContent("DART");
  expect(bearish).toHaveTextContent("C09-06");
  expect(bearish).not.toHaveTextContent("C10-06");
  expect(screen.getByTestId("scc-net-momentum")).toHaveTextContent("호재 1 : 악재 1");
  expect(screen.getByTestId("signal-bullish").querySelector('[data-evidence-cell-id="C03-01"]')).toHaveAttribute("data-flow-mask", "text");
  expect(screen.getByTestId("convergence-orb-readout")).toContainElement(screen.getByTestId("signal-evidence-content"));
  fireEvent.click(within(bullish).getByRole("button", { name: /TRACE FLOW/ }));
  expect(onTraceTicker).toHaveBeenCalledWith("005930");
  fireEvent.click(screen.getByTestId("signal-evidence-open"));
  expect(onSelectCell).toHaveBeenCalledWith("C03-01");
});
