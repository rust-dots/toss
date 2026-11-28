import { useState } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { ApiClient, EMPTY_ACCOUNT, JARVIS_READ_ONLY_NOTICE, deriveJarvisBriefing, normalizeSnapshot, normalizeTick } from "../api/client";
import type { BreakingFlashesResponse, BreakingFlashVerdict, FlashStockSelection, JarvisCommandBriefing, TickMessage, TraceResponse } from "../api/types";
import { BreakingTab } from "../components/HubTabs";
import { HubModeSwitcher, type HubMode } from "../components/JarvisCommandBar";
import { deriveGlobalMoneyFlow, GlobalMoneyFlowStrip } from "../components/GlobalMoneyFlowStrip";
import { demoHourlySituation, demoSectorDesk } from "../api/demo";

vi.mock("../components/FlowCanvas", () => ({
  FlowCanvas: ({ trace }: { trace?: TraceResponse | null }) => <canvas data-testid="flows" data-ticker={trace?.ticker} />,
}));

afterEach(() => vi.restoreAllMocks());

const briefing: JarvisCommandBriefing = {
  generated_at: "2026-11-27T01:00:00Z", kst_phase: "ACTIVE", market_data_mode: "PUBLIC_KRX",
  regime: "CAUTION", world_headline_ko: "반도체 수요 강세와 환율 변동성 확대",
  buy_directive_ko: "삼성전자 70,000원 진입 참고", sell_directive_ko: "보유한 카카오 대응책 확인",
  top_buy_ticker: "005930", urgent_sell_tickers: ["035720"], active_flash_count: 3,
  read_only_notice_ko: JARVIS_READ_ONLY_NOTICE,
};

const buy: FlashStockSelection = {
  ticker: "005930", name_ko: "삼성전자", action: "BUY_CANDIDATE", is_direct_mention: true,
  is_held: false, is_mine: false, current_price: 71_000, entry_guide: 70_000,
  take_profit_guide: 75_000, stop_loss_guide: 67_000, reason_ko: "반도체 수요 증가",
  matched_cells: ["C03-02", "C03-03"],
};
const held: FlashStockSelection = {
  ...buy, ticker: "035720", name_ko: "카카오", action: "SELL_HELD", is_held: true,
  matched_cells: ["C09-02"], stop_loss_guide: 38_000, reason_ko: "실적 전망 하향",
};
const mine: FlashStockSelection = {
  ...held, ticker: "000000", name_ko: "검토 종목", action: "AVOID_ENTRY", is_held: false, is_mine: true,
  reason_ko: "희석 위험", stop_loss_guide: null,
};

const positive: BreakingFlashVerdict = {
  flash_id: "positive", published_at: briefing.generated_at, site_id: "c03_test",
  source_domain: "news.example", category: "C03", title: "반도체 수요 개선", url: "https://news.example/positive",
  polarity: 0.9, quality_grade: "A", quality_score: 95, matched_cells: ["C03-01", "C03-02"],
  urgency: "HIGH", jarvis_verdict_ko: "진입 참고가와 근거를 확인하세요.",
  buy_candidates: [buy], sell_avoid_candidates: [],
};
const flashes: BreakingFlashVerdict[] = [
  positive,
  { ...positive, flash_id: "held", title: "카카오 실적 전망 하향", polarity: -0.8, urgency: "CRITICAL",
    buy_candidates: [], sell_avoid_candidates: [held, mine] },
  { ...positive, flash_id: "info", title: "시장 참고 속보", urgency: "MEDIUM", buy_candidates: [] },
];

describe("상시 정세와 모드 전환", () => {
  it("국면과 헤드라인을 한 번만 표시하고 시그널과 순수급을 구분한다", () => {
    const onOpenSituation = vi.fn();
    const model = deriveGlobalMoneyFlow("20261127", demoSectorDesk(), demoHourlySituation("hourly_regime_shift").latest, briefing);
    render(<GlobalMoneyFlowStrip model={model} onOpenSituation={onOpenSituation} />);
    expect(screen.getByTestId("global-money-flow-strip")).toHaveAttribute("data-basis", "signal");
    expect(screen.getAllByText(briefing.world_headline_ko)).toHaveLength(1);
    expect(screen.getByText("경계")).toBeInTheDocument();
    expect(screen.getByTestId("global-flow-inflow")).toHaveClass("signal-good");
    expect(screen.getByTestId("global-flow-outflow")).toHaveClass("signal-risk");
    expect(screen.getByText("오늘 수급 미확인")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("global-macro-regime"));
    expect(onOpenSituation).toHaveBeenCalledOnce();
  });

  it("여섯 모드에서 화살표, Home, End로 탭과 포커스를 이동한다", () => {
    function Modes() {
      const [mode, setMode] = useState<HubMode>("cockpit");
      return <HubModeSwitcher mode={mode} onChange={setMode} />;
    }
    render(<Modes />);
    const tabs = screen.getAllByRole("tab");
    expect(tabs).toHaveLength(6);
    fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
    const holdings = screen.getByTestId("hub-tab-holdings");
    expect(holdings).toHaveFocus();
    expect(holdings).toHaveAttribute("aria-selected", "true");
    expect(holdings).toHaveAttribute("aria-controls", "hub-panel-holdings");
    fireEvent.keyDown(holdings, { key: "Home" });
    expect(tabs[0]).toHaveFocus();
    fireEvent.keyDown(tabs[0], { key: "End" });
    expect(holdings).toHaveFocus();
    fireEvent.keyDown(holdings, { key: "ArrowRight" });
    expect(tabs[0]).toHaveFocus();
  });
});

describe("속보 대응", () => {
  it("전체, 매수 선별, 매도·회피, 내 보유 직결로 뉴스와 후보를 필터링한다", () => {
    render(<BreakingTab flashes={flashes} onTrace={vi.fn()} />);
    expect(screen.getAllByRole("article")).toHaveLength(3);
    expect(screen.getByRole("link", { name: positive.title })).toHaveAttribute("href", positive.url);
    expect(screen.getByText("71,000원")).toBeInTheDocument();
    expect(screen.getByText("70,000원")).toBeInTheDocument();
    expect(screen.getByText("[보유중 즉시 대응]")).toBeInTheDocument();
    expect(screen.getByText("[지뢰 진입금지]")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "매수 선별" }));
    expect(screen.getAllByRole("article")).toHaveLength(1);
    expect(screen.getByRole("link", { name: positive.title })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "매도·회피" }));
    expect(screen.getAllByRole("article")).toHaveLength(1);
    expect(screen.getByText(mine.reason_ko)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "내 보유 직결" }));
    expect(screen.getByText(held.reason_ko)).toBeInTheDocument();
    expect(screen.queryByText(mine.reason_ko)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "전체" }));
    expect(screen.getAllByRole("article")).toHaveLength(3);
  });

  it("TRACE FLOW에 속보, 종목, 중복 제거된 근거 셀을 전달한다", () => {
    const onTrace = vi.fn();
    render(<BreakingTab flashes={[positive]} onTrace={onTrace} />);
    fireEvent.click(screen.getByRole("button", { name: /삼성전자.*TRACE FLOW/ }));
    expect(onTrace).toHaveBeenCalledWith(positive, buy, ["C03-01", "C03-02", "C03-03"]);
  });

  it("모드 스위처와 속보 판단에 주문 실행 버튼, 모달, 입력을 노출하지 않는다", () => {
    const { container } = render(<>
      <HubModeSwitcher mode="breaking" onChange={vi.fn()} />
      <BreakingTab flashes={flashes} onTrace={vi.fn()} />
    </>);
    expect(within(container).queryByRole("button", { name: /매수하기|매도하기|주문 실행|체결|buy now|sell now/i })).toBeNull();
    expect(within(container).queryByRole("dialog")).toBeNull();
    expect(container.querySelector("form, input")).toBeNull();
    expect(within(container).getByText(JARVIS_READ_ONLY_NOTICE)).toBeInTheDocument();
  });
});

describe("JARVIS 데이터 계약", () => {
  it("스냅샷, 틱과 브라우저 GET 폴백에서 동일한 속보·브리핑을 정규화한다", async () => {
    const payload = { jarvis_briefing: briefing, breaking_flashes: flashes };
    const fetchFn = vi.fn(async () => new Response(JSON.stringify(payload)));
    const client = new ApiClient({ fetchFn, hasTauri: () => false });
    expect(await client.getInitialSnapshot()).toMatchObject(payload);
    expect(normalizeTick({ type: "cockpit:tick", ...payload })).toMatchObject(payload);
    expect(await client.getBreakingFlashes()).toEqual({ ok: true, ...payload });
    expect(fetchFn).toHaveBeenLastCalledWith(expect.stringMatching(/\/api\/breaking$/),
      expect.objectContaining({ headers: { Accept: "application/json" } }));
    expect(normalizeTick({ type: "cockpit:tick" })?.breaking_flashes).toBeUndefined();
    expect(normalizeTick({ type: "cockpit:tick", breaking_flashes: [] })?.breaking_flashes).toEqual([]);
  });

  it("구형 스냅샷의 픽·1H 정세·보유로 요약하고 DART가 지연되면 관망한다", () => {
    const legacy = normalizeSnapshot({
      market_data_mode: "PUBLIC_KRX", kst_phase: "ACTIVE",
      picks: [{ ticker: buy.ticker, name_ko: buy.name_ko, jev_verdict: "BUY", ref_entry: buy.entry_guide }],
      holdings: [
        { id: 1, ticker: held.ticker, name_ko: held.name_ko, alert_level: "ALERT", active: true },
        { id: 2, ticker: "000660", kind: "WATCH", alert_level: "ALERT", active: true },
      ],
    });
    expect(legacy.jarvis_briefing).toBeUndefined();
    const fallback = {
      generatedAt: briefing.generated_at, marketMode: legacy.market_data_mode, phase: legacy.phase,
      offline: false, dartReady: true, picks: legacy.picks, holdings: legacy.holdings, playbooks: [], flashCount: 0,
      hourly: {
        checked_at: briefing.generated_at, kst_hour_bucket: "10:00", regime: "RISK_ON" as const,
        prev_regime: null, regime_changed: false, lit_cells_count: 0, avg_quality_score: 0,
        newly_lit: [], cooled_cells: [], polarity_flipped: [], sector_shifts: [], holding_alerts_ko: [],
        top_evidence: [], summary_ko: briefing.world_headline_ko,
      },
    };
    expect(deriveJarvisBriefing(fallback)).toMatchObject({
      world_headline_ko: briefing.world_headline_ko,
      top_buy_ticker: buy.ticker,
      buy_directive_ko: expect.stringContaining("70,000원"),
      urgent_sell_tickers: [held.ticker],
    });
    expect(deriveJarvisBriefing({ ...fallback, dartReady: false })).toMatchObject({
      buy_directive_ko: expect.stringContaining("관망"), top_buy_ticker: null,
    });
  });

  it("실시간 틱이 느린 HTTP 폴백에 덮이지 않고 캔버스 점등과 보유 모드 전환을 확인한다", async () => {
    let receiveTick!: (tick: TickMessage) => void;
    let resolveFallback!: (result: BreakingFlashesResponse) => void;
    vi.spyOn(ApiClient.prototype, "getInitialSnapshot").mockResolvedValue(normalizeSnapshot({ jarvis_briefing: briefing }));
    vi.spyOn(ApiClient.prototype, "subscribeTick").mockImplementation((onTick) => {
      receiveTick = onTick;
      return () => undefined;
    });
    vi.spyOn(ApiClient.prototype, "getBreakingFlashes").mockReturnValue(new Promise((resolve) => { resolveFallback = resolve; }));
    vi.spyOn(ApiClient.prototype, "getHoldingPlaybooks").mockResolvedValue([]);
    vi.spyOn(ApiClient.prototype, "getAccountSummary").mockResolvedValue({ ...EMPTY_ACCOUNT, status: "unconfigured" });
    vi.spyOn(ApiClient.prototype, "getSectorDesk").mockResolvedValue(demoSectorDesk());
    vi.spyOn(ApiClient.prototype, "getHourlySituation").mockResolvedValue({ ok: true, latest: null, history: [] });
    vi.spyOn(ApiClient.prototype, "getRecommendedPicks").mockResolvedValue({ ok: true, pick_date: "20261127", picks: [] });
    const tickerTrace = vi.spyOn(ApiClient.prototype, "traceTicker");
    const { container } = render(<App />);
    await screen.findByText(briefing.world_headline_ko);
    fireEvent.click(screen.getByTestId("hub-tab-breaking"));
    await act(async () => {
      const tick = normalizeTick({
        type: "cockpit:tick", breaking_flashes: [positive],
        jarvis_briefing: { ...briefing, active_flash_count: 1 },
      });
      receiveTick(tick!);
      resolveFallback({ ok: true, breaking_flashes: [flashes[1]] });
    });
    expect(screen.getByTestId("hub-tab-breaking")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText(positive.title)).toBeInTheDocument();
    expect(screen.queryByText(flashes[1].title)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /삼성전자.*TRACE FLOW/ }));
    expect(screen.getByTestId("flows")).toHaveAttribute("data-ticker", buy.ticker);
    for (const id of ["C03-01", "C03-02", "C03-03"]) {
      expect(container.querySelector(`[data-cell-id="${id}"]`)).toHaveClass("trace-lit");
    }
    expect(tickerTrace).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("hub-tab-holdings"));
    expect(screen.getByRole("heading", { name: "보유·관리 종목 대응책" })).toBeVisible();
  });
});
