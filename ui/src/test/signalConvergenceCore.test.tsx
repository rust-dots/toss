import { fireEvent, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { normalizeCell } from "../api/client";
import type { BreakingFlashVerdict, FlashStockSelection } from "../api/types";
import { SignalConvergenceCore } from "../components/SignalConvergenceCore";
import { deriveCellPresentation } from "../App";

it("검증된 셀과 출처만 수렴시키고 TRACE와 원천 클릭을 전달한다", () => {
  const cells = new Map([
    normalizeCell({ cell_id: "C03-01", collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar", "c01_fred_api"],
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
  const cellPresentation = new Map([...cells].map(([id, cell]) => [id, deriveCellPresentation(cell)]));
  const { container } = render(<SignalConvergenceCore cells={cells} cellPresentation={cellPresentation}
    cellCounts={{ normal: 70, error: 20, unavailable: 10 }} verifiedConnectorsCount={2}
    breakingFlashes={[flash, { ...flash, flash_id: "shadow", title: "그림자 헤드라인", site_id: "c10_shadow_feed" }, { ...flash, flash_id: "google", title: "미검증 뉴스", site_id: "c02_google_news_geo_rss" }]}
    onTraceTicker={onTraceTicker} onSelectCell={onSelectCell} />);
  const header = container.querySelector(".scc-header");
  expect(header).toHaveAttribute("data-error-count", "20");
  expect(header).toHaveTextContent("수집 오류 20칸");
  expect(header?.nextElementSibling).toHaveAttribute("data-flow-crossbar");
  expect(container.querySelector(".scc-grid > [data-flow-aperture]")).toBeInTheDocument();
  const bullish = screen.getByTestId("scc-bull-intake");
  expect(bullish).toHaveTextContent("FRED");
  expect(bullish).toHaveAttribute("data-flow-mask", "text");
  expect(bullish).not.toHaveTextContent("C05-01");
  expect(bullish).not.toHaveTextContent("그림자 헤드라인");
  expect(bullish).not.toHaveTextContent("미검증 뉴스");
  const bearish = screen.getByTestId("scc-bear-intake");
  expect(bearish).toHaveTextContent("DART");
  expect(bearish).toHaveAttribute("data-flow-mask", "text");
  expect(bearish).toHaveTextContent("유증·CB·BW");
  expect(bearish).not.toHaveTextContent("C10-06");
  expect(screen.getByTestId("scc-net-momentum")).toHaveTextContent("호재 1 악재 1");
  expect(screen.getByTestId("scc-card-fred:C03-01")).toHaveAttribute("data-flow-mask", "text");
  expect(screen.getByTestId("convergence-orb-readout")).toHaveTextContent("수집 70/100");
  expect(screen.getByTestId("flow-verdict")).toHaveTextContent("호재와 악재가 비슷합니다. 지금 볼 종목은 삼성전자입니다.");
  expect(screen.getByTestId("convergence-orb-readout")).toContainElement(screen.getByTestId("signal-evidence-content"));
  expect(screen.getByRole("button", { name: "근거 보기" })).toBeEnabled();
  fireEvent.click(within(bullish).getByRole("button", { name: /이 종목 고르기/ }));
  expect(onTraceTicker).toHaveBeenCalledWith("005930");
  fireEvent.click(screen.getByTestId("signal-evidence-open"));
  expect(onSelectCell).toHaveBeenCalledWith("C03-01");
});

it("호재와 악재 목록을 기본 2장, 넓은 화면 3장으로 제한한다", () => {
  const cells = new Map(Array.from({ length: 8 }, (_, index) => {
    const id = `C03-0${index + 1}`;
    return [id, normalizeCell({
      cell_id: id, collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
      u: 1, active: true, attention_score: 0.6, polarity: index < 4 ? 0.6 : -0.6,
    })];
  }));
  const props = {
    cells, cellPresentation: new Map([...cells].map(([id, cell]) => [id, deriveCellPresentation(cell)])),
    cellCounts: { normal: 100, error: 0, unavailable: 0 }, verifiedConnectorsCount: 1,
    onTraceTicker: vi.fn(), onSelectCell: vi.fn(),
  };
  const countCards = () => ["bull", "bear"].map((side) =>
    within(screen.getByTestId(`scc-${side}-intake`)).getAllByRole("listitem").length);
  const compact = render(<SignalConvergenceCore {...props} />);
  expect(countCards()).toEqual([2, 2]);
  expect(screen.getByTestId("flow-verdict")).toHaveTextContent("호재와 악재가 비슷합니다. 살 종목은 없습니다.");
  expect(screen.getByTestId("signal-convergence-core")).not.toHaveTextContent("수집 오류");
  compact.unmount();
  const initialMatchMedia = window.matchMedia;
  const media = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
    ...initialMatchMedia(query), matches: true,
  }));
  const wide = render(<SignalConvergenceCore {...props} />);
  expect(countCards()).toEqual([3, 3]);
  wide.unmount();
  media.mockRestore();
});
