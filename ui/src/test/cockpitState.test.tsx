import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { ApiClient, EMPTY_ACCOUNT, normalizeConnectorSummary, normalizePlaybook, normalizeScorecard, normalizeSituationSnapshot, normalizeSnapshot, normalizeTick } from "../api/client";
import type { EvidenceHeadline, TickMessage } from "../api/types";
import { demoSectorDesk } from "../api/demo";
import type { FlowCanvasProps } from "../components/FlowCanvas";
import { CELL_CATALOG } from "../data/cells";

const flowsRendered = vi.hoisted(() => vi.fn<(props: FlowCanvasProps) => void>());
vi.mock("../components/FlowCanvas", () => ({
  FlowCanvas: (props: FlowCanvasProps) => {
    flowsRendered(props);
    return null;
  },
}));

const picks = [
  { rank: 1, ticker: "005930", name_ko: "삼성전자", jev_action: "BUY" },
  { rank: 2, ticker: "000660", name_ko: "SK하이닉스", jev_action: "SELL" },
  { rank: 3, ticker: "267260", name_ko: "HD현대일렉트릭", jev_action: "ROTATE" },
];
const holdings = [
  { id: 3, ticker: "005930", name_ko: "삼성전자", kind: "HOLDING", quantity: 10, avg_price: 71000, notes: "이전 메모",
    is_focus: true, risk_cells: ["C01-03"] },
  { id: 4, ticker: "000660", name_ko: "SK하이닉스", kind: "HOLDING", quantity: 2, avg_price: 150000,
    is_focus: false, risk_cells: ["C02-03"] },
];
const latest = normalizeSituationSnapshot({
  checked_at: "2026-11-27T01:00:00Z", regime: "CAUTION", summary_ko: "갱신된 정세",
  polarity_flipped: [{ cell_id: "C03-02", prev_polarity: 0.41, curr_polarity: -0.35 }],
});
const deskFixture = { ...demoSectorDesk(), dart_fresh: true, entry_allowed: true, sell_desk_alerts: [] };
const primeFixture = deskFixture.active_sector_stocks.map((row) => ({
  ...row, market: "KOSPI", is_kospi200: true, is_common_stock: true, quote_is_live: true,
  lit_bullish_cells: ["C03-02"],
}));
const initial = normalizeSnapshot({
  kospi_prime_picks: primeFixture, kst_phase: "active", regular_session_open: true,
  cells: [{ cell_id: "C03-02", w_pin: 2, attention_score: 0.7, polarity: 0.4, u: 3, verified_sources: ["c03_sec_edgar"], collection_status: "VERIFIED_LIVE" }],
  picks,
  holdings,
  market_data_mode: "PUBLIC_DELAYED",
  dart_fail_closed: false, dart_fresh: true,
  dart_age_sec: 22,
});
const playbook = normalizePlaybook({
  holding_id: 3, ticker: "005930", name_ko: "삼성전자", urgency: "CRITICAL", alert_level: "SELL",
  avg_entry_price: 71000,
  replace_candidate: { ticker: "000660", name_ko: "SK하이닉스", confidence: 0.64 },
  evidence_headlines: [{
    title: "공개 근거", site_id: "dart", route_tier: "T0_OFFICIAL_REST", published_at: "2026-11-27T00:55:00Z", polarity: -0.7,
  }],
  read_only_notice_ko: "실제 매매는 토스에서 직접 수행",
});
let notifyTick: (tick: TickMessage) => void;
let notifyOffline: () => void;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => { resolve = resolvePromise; });
  return { promise, resolve };
}

function cell(id: string): HTMLElement {
  return screen.getByTestId("radial-root").querySelector(`[data-cell-id="${id}"]`)!;
}

beforeEach(() => {
  flowsRendered.mockClear();
  vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-11-27T02:00:00Z"));
  vi.spyOn(ApiClient.prototype, "getInitialSnapshot").mockResolvedValue(initial);
  vi.spyOn(ApiClient.prototype, "getSectorDesk").mockResolvedValue(deskFixture);
  vi.spyOn(ApiClient.prototype, "getAccountSummary").mockResolvedValue({ ...EMPTY_ACCOUNT, status: "unconfigured", keysConfigured: false });
  vi.spyOn(ApiClient.prototype, "getHourlySituation").mockResolvedValue({ ok: true, latest: null, history: [] });
  vi.spyOn(ApiClient.prototype, "getHoldingPlaybooks").mockResolvedValue([]);
  vi.spyOn(ApiClient.prototype, "subscribeTick").mockImplementation((onTick, onOffline) => {
    notifyTick = onTick;
    notifyOffline = onOffline;
    return () => undefined;
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("조종석 인터랙션", () => {
  it("서버 pin 복원 후 StrictMode에서 한 번만 요청하고 0픽과 새 셀 점수를 표시한다", async () => {
    const getPicks = vi.spyOn(ApiClient.prototype, "getRecommendedPicks")
      .mockResolvedValue({ ok: true, pick_date: "20261127", picks: [] });
    const pin = vi.spyOn(ApiClient.prototype, "setCellPin").mockResolvedValue({
      ok: true, cell_id: "C03-02", w_pin: 0, recalculated_picks_count: 0,
    });
    vi.spyOn(ApiClient.prototype, "getCellEvidence").mockResolvedValue([]);
    render(<StrictMode><App /></StrictMode>);
    await screen.findByTestId("pick-005930");
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue(normalizeSnapshot({
      cells: [{ cell_id: "C03-02", w_pin: 0, attention_score: 0.15, polarity: -0.25 }],
    }));
    expect(cell("C03-02")).toHaveTextContent("2.0x");
    fireEvent.click(cell("C03-02"));
    await screen.findByTestId("kospi-prime-picks-empty");
    expect(pin.mock.calls).toEqual([["C03-02", 0]]);
    expect(getPicks).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(cell("C03-02")).toHaveAttribute("data-cell-state", "unavailable"));
    expect(cell("C03-02")).toHaveTextContent("0.0x");
  });

  it("선택한 2·1위 픽으로 추적하고 서버 흐름을 전달하며 실패를 표시한다", async () => {
    const flows = [{ from_cell: "C04-01", weight: 3.5, speed_ms: 712, polarity: -0.6 }];
    const trace = vi.spyOn(ApiClient.prototype, "traceTicker")
      .mockResolvedValueOnce({ ok: true, ticker: "000660", name_ko: "SK하이닉스", cause_cells: ["C04-01"], risk_cells: [], flows })
      .mockRejectedValueOnce(new Error("trace_backend_unavailable"));
    render(<App />);
    fireEvent.click(await screen.findByTestId("trace-toggle-000660"));
    await waitFor(() => expect(flowsRendered).toHaveBeenLastCalledWith(expect.objectContaining({
      trace: expect.objectContaining({ ticker: "000660", flows }),
    })));
    expect(cell("C04-01")).toHaveClass("trace-lit");
    expect(screen.queryByTestId("trace-toggle-267260")).toBeNull();
    fireEvent.click(screen.getByTestId("trace-toggle-005930"));
    expect(await screen.findByRole("alert")).toHaveTextContent("trace_backend_unavailable");
    expect(cell("C04-01")).not.toHaveClass("trace-lit");
    expect(trace.mock.calls).toEqual([["000660"], ["005930"]]);
  });

  it("늦은 셀 근거가 새 셀을 덮지 않고 IPC 실패도 그대로 표시한다", async () => {
    const previous = deferred<EvidenceHeadline[]>();
    const evidence = vi.spyOn(ApiClient.prototype, "getCellEvidence")
      .mockReturnValueOnce(previous.promise)
      .mockRejectedValueOnce(new Error("cell_evidence_unavailable"));
    vi.spyOn(ApiClient.prototype, "setCellPin").mockResolvedValue({
      ok: true, cell_id: "C03-02", w_pin: 2, recalculated_picks_count: 0, cells: [], picks: [],
    });
    render(<App />);
    await screen.findByTestId("pick-005930");
    fireEvent.click(cell("C03-02"));
    fireEvent.click(cell("C04-01"));
    const strip = screen.getByTestId("evidence-strip");
    expect(await within(strip).findByRole("alert")).toHaveTextContent("cell_evidence_unavailable");
    await act(async () => previous.resolve([{ site_id: "dart", title: "이전 헤드라인", url: "https://example.com/news",
      route_tier: "T0", published_at: null, quality_score: 95, polarity: 0.4 }]));
    expect(strip).toHaveTextContent("C04-01");
    expect(strip).not.toHaveTextContent("이전 헤드라인");
    expect(evidence.mock.calls).toEqual([["C03-02"], ["C04-01"]]);
  });

  it("정상 연결의 빈 1H 상태를 유지하고 수동 체크의 이력과 극성 전후를 보여 준다", async () => {
    const history = [{ checked_at: "2026-11-27T00:00:00Z", kst_hour_bucket: "09:00",
      regime: "NEUTRAL" as const, regime_changed: false, summary_ko: "이전 시간 이력" }];
    const check = vi.spyOn(ApiClient.prototype, "triggerHourlyCheck")
      .mockResolvedValueOnce({ ok: true, situation: latest, history })
      .mockResolvedValueOnce({ ok: true, situation: latest });
    render(<App />);
    fireEvent.click(screen.getByTestId("global-macro-regime"));
    expect(await screen.findByText(/아직 1H 정세 체크 결과가 없습니다/)).toBeVisible();
    fireEvent.click(screen.getByTestId("hourly-check"));
    expect(await screen.findByTestId("situation-timeline")).toHaveTextContent("이전 시간 이력");
    expect(screen.getByText(/극성 \+0\.41 → -0\.35/)).toBeVisible();
    await waitFor(() => expect(screen.getByTestId("hourly-check")).toBeEnabled());
    fireEvent.click(screen.getByTestId("hourly-check"));
    await waitFor(() => expect(check).toHaveBeenCalledTimes(2));
    expect(screen.getByTestId("situation-timeline")).toHaveTextContent("이전 시간 이력");
  });

  it("보유 기록 검증·수정과 감시 등록을 분리하고 삭제 성공 시 기존 플레이북을 즉시 제거한다", async () => {
    const refresh = deferred<typeof playbook[]>();
    const getPlaybooks = vi.mocked(ApiClient.prototype.getHoldingPlaybooks);
    getPlaybooks.mockResolvedValueOnce([playbook]).mockResolvedValueOnce([playbook])
      .mockResolvedValueOnce([playbook]).mockReturnValueOnce(refresh.promise);
    const upsert = vi.spyOn(ApiClient.prototype, "upsertWatchlistHolding")
      .mockResolvedValueOnce({ ok: true, id: "3", ticker: "005930", alert_level: "WARN", risk_cells: ["C01-03"] })
      .mockResolvedValueOnce({ ok: true, id: "7", ticker: "005930", alert_level: "WATCH", risk_cells: [] });
    const remove = vi.spyOn(ApiClient.prototype, "removeWatchlistHolding")
      .mockRejectedValueOnce(new Error("remove_failed"))
      .mockResolvedValueOnce({ ok: true, id: "3", active: false });
    render(<App />);
    fireEvent.click(screen.getByTestId("holdings-details"));
    const row = await screen.findByTestId("watch-005930");
    const card = await screen.findByTestId("playbook-005930");
    expect(card).toHaveTextContent("실제 매매는 토스에서 직접 수행");
    expect(card).toHaveTextContent("CRITICALSELL");
    fireEvent.click(within(card).getByRole("button"));
    for (const text of ["71,000원", "신뢰도 64%", "T0_OFFICIAL_REST", "2026-11-27T00:55:00Z", "극성 -0.70"]) {
      expect(card).toHaveTextContent(text);
    }

    fireEvent.click(within(row).getByRole("button", { name: "수정" }));
    expect(within(row).getByLabelText("평균매수가(원)")).toHaveValue("71000");
    fireEvent.change(within(row).getByLabelText("수량"), { target: { value: "1.2" } });
    fireEvent.click(within(row).getByRole("button", { name: "수정 저장" }));
    expect(await within(row).findByRole("alert")).toHaveTextContent("양의 정수");
    expect(upsert).not.toHaveBeenCalled();
    fireEvent.change(within(row).getByLabelText("수량"), { target: { value: "12" } });
    fireEvent.change(within(row).getByLabelText("메모"), { target: { value: "새 메모" } });
    fireEvent.click(within(row).getByRole("button", { name: "수정 저장" }));
    await within(row).findByText("새 메모");
    expect(upsert).toHaveBeenNthCalledWith(1, expect.objectContaining({
      kind: "HOLDING", avg_price: 71000, quantity: 12, notes: "새 메모",
    }));
    expect(row).toHaveTextContent("WARN");

    fireEvent.change(screen.getByLabelText("종목코드"), { target: { value: "005930" } });
    fireEvent.click(screen.getByRole("button", { name: "감시 등록" }));
    await waitFor(() => expect(screen.getAllByTestId("watch-005930")).toHaveLength(2));
    expect(upsert).toHaveBeenNthCalledWith(2, { ticker: "005930", kind: "WATCH", name_ko: "005930" });
    expect(row).toHaveTextContent("12주");

    fireEvent.click(within(row).getByTitle("삭제"));
    expect(await screen.findByRole("alert")).toHaveTextContent("remove_failed");
    expect(row).toBeInTheDocument();
    expect(card).toBeInTheDocument();
    fireEvent.click(within(row).getByTitle("삭제"));
    await waitFor(() => expect(card).not.toBeInTheDocument());
    expect(row).not.toBeInTheDocument();
    expect(remove.mock.calls).toEqual([["3"], ["3"]]);
    await act(async () => refresh.resolve([]));
  });

  it("포커스를 바꾸면 기존 보유 행과 위험 셀 테두리가 함께 해제된다", async () => {
    vi.spyOn(ApiClient.prototype, "setFocusHolding").mockResolvedValue({ ok: true, ticker: "000660", risk_cells: ["C02-03"] });
    render(<App />);
    fireEvent.click(screen.getByTestId("holdings-details"));
    const first = within(await screen.findByTestId("watch-005930")).getByTitle("포커스 감시");
    const second = within(screen.getByTestId("watch-000660")).getByTitle("포커스 감시");
    expect(first).toHaveAttribute("aria-pressed", "true");
    expect(cell("C01-03")).toHaveClass("risk-cell");
    fireEvent.click(second);
    await waitFor(() => expect(second).toHaveAttribute("aria-pressed", "true"));
    expect(first).toHaveAttribute("aria-pressed", "false");
    expect(cell("C01-03")).not.toHaveClass("risk-cell");
    expect(cell("C02-03")).toHaveClass("risk-cell");
  });

  it("틱 수신으로 재연결하고 모드·DART·픽·플레이북·헬스를 다시 동기화한다", async () => {
    const getPicks = vi.spyOn(ApiClient.prototype, "getRecommendedPicks")
      .mockResolvedValue({ ok: true, pick_date: "20261127", picks: [] });
    const getPlaybooks = vi.mocked(ApiClient.prototype.getHoldingPlaybooks);
    const getHealth = vi.spyOn(ApiClient.prototype, "getConnectorHealth")
      .mockResolvedValue({ ok: true, dart_last_ok_at: null, dart_fail_closed: false, connectors: [] });
    render(<App />);
    await screen.findByTestId("pick-005930");
    expect(screen.getByTestId("market-mode")).toHaveTextContent("C10 호가 · PUBLIC 시세");
    fireEvent.click(screen.getByTestId("telemetry-health"));
    await screen.findByTestId("tab-health");
    act(() => notifyOffline());
    expect(screen.getByTestId("market-mode")).toHaveTextContent("연결 끊김");
    const tick = normalizeTick({
      type: "cockpit:tick", tick_seq: 1, market_data_mode: "LIVE_TOSS", picks_revision: 5, dart_fresh: false,
      dart_fail_closed: true, dart_age_sec: 78, ingested_count: 30,
      watchlist_alert: { ticker: "005930", level: "WARN", message_ko: "공시 확인" },
    })!;
    act(() => notifyTick(tick));
    expect(screen.getByTestId("market-mode")).toHaveTextContent("C10 호가 · LIVE");
    expect(screen.getByTestId("dart-status")).toHaveTextContent("FAIL-CLOSED · 78초");
    await waitFor(() => expect(getHealth).toHaveBeenCalledTimes(2));
    act(() => notifyTick({ ...tick, tick_seq: 2, picks_revision: 6 }));
    await waitFor(() => expect(getHealth).toHaveBeenCalledTimes(3));
    expect(getPicks).toHaveBeenCalledTimes(2);
    expect(getPlaybooks).toHaveBeenCalledTimes(3);
    fireEvent.click(screen.getByTestId("holdings-details"));
    expect(screen.getByTestId("rotate-banner")).toHaveTextContent("WARN 경보");
  });

  it("무수신 구간에도 수신 실증을 갱신하고 늦은 조회가 새 틱의 에러를 덮지 않는다", async () => {
    vi.useFakeTimers();
    try {
      const byWindow = {
        C01: { total: 3, waiting_key: 1, verified_live_ok: 2 },
        C10: { total: 4, waiting_key: 0, verified_live_ok: 0 },
      };
      const healthy = normalizeConnectorSummary({ by_window: byWindow, error_count: 0 });
      const slow = deferred<typeof healthy>();
      const getSummary = vi.spyOn(ApiClient.prototype, "getConnectorSummary")
        .mockResolvedValueOnce(healthy).mockReturnValueOnce(slow.promise);
      const getPicks = vi.spyOn(ApiClient.prototype, "getRecommendedPicks")
        .mockResolvedValue({ ok: true, picks: [], pick_date: "20261127" });
      vi.spyOn(ApiClient.prototype, "getConnectorHealth")
        .mockResolvedValue({ ok: true, connectors: [], dart_last_ok_at: null, dart_fail_closed: false });
      render(<App />);
      await act(async () => {});
      const badge = screen.getByTestId("data-integrity-badge");
      expect(badge).toHaveTextContent("정상 1 · 대기 99");
      expect(badge).toHaveAttribute("data-tone", "neutral");
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(badge).toHaveTextContent("정상 1 · 대기 99");
      expect(badge).toHaveAttribute("data-tone", "neutral");
      expect(getPicks).not.toHaveBeenCalled();
      fireEvent.click(badge);
      expect(screen.getByRole("dialog", { name: "커넥터 헬스" })).toBeVisible();
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      await act(async () => {
        notifyTick(normalizeTick({
          type: "cockpit:tick", connectors_summary: { by_window: byWindow, error_count: 1, error_sites: [{ site_id: "c10_toss" }] },
        })!);
        slow.resolve(healthy);
      });
      expect(badge).toHaveTextContent("커넥터 오류 1건");
      expect(badge).toHaveAttribute("data-tone", "error");
      expect(badge).toHaveAttribute("title", "셀 오류 0칸 · 커넥터 오류 1건");
      expect(screen.getByTestId("tab-health")).toHaveTextContent("c10_toss");
      act(() => notifyOffline());
      expect(badge).toHaveTextContent("수신 끊김");
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(getSummary).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("일곱 행을 동시에 표시하고 외곽 흐름과 버스트를 유지한다", async () => {
    const cells = Array.from({ length: 10 }, (_, index) => `C${String(index + 1).padStart(2, "0")}`)
      .flatMap((windowId) => [1, 2, 3].map((index) => ({
        cell_id: `${windowId}-0${index}`, active: true, attention_score: 0.4, u: 1, polarity: 0.4,
        collection_status: "VERIFIED_LIVE", verified_sources: ["c03_sec_edgar"],
      })));
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue(normalizeSnapshot({ ...initial, cells }));
    vi.spyOn(ApiClient.prototype, "getRecommendedPicks").mockResolvedValue({ ok: true, picks: [], pick_date: "20261127" });
    vi.spyOn(ApiClient.prototype, "getConnectorHealth")
      .mockResolvedValue({ ok: true, connectors: [], dart_last_ok_at: null, dart_fail_closed: false });
    vi.spyOn(ApiClient.prototype, "getForwardScorecard").mockResolvedValue(normalizeScorecard({}));
    render(<App />);
    await screen.findByTestId("pick-005930");
    await act(async () => {
      notifyTick(normalizeTick({ type: "cockpit:tick", dirty_cells: ["C10-03"] })!);
    });
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByRole("tabpanel")).toBeNull();
    for (const region of ["account-summary-strip", "command-telemetry-bar", "signal-convergence-core", "breaking-news-strip",
      "kospi-prime-picks", "manual-order-window", "holdings-playbook-strip"]) {
      expect(screen.getByTestId(region)).toBeVisible();
    }
    expect(screen.getByTestId("global-money-flow-strip")).toBeVisible();
    const arcs = flowsRendered.mock.lastCall?.[0].arcs ?? [];
    expect(arcs).toHaveLength(30);
    expect(new Set(arcs.map(({ fromCellId }) => fromCellId.slice(0, 3))).size).toBe(10);
    expect(arcs).toContainEqual(expect.objectContaining({ fromCellId: "C10-03", burst: true }));
  });

  it("계좌 표시를 모드 전환 후 유지하고 연결 폼을 한 번 제출해 입력을 지운다", async () => {
    const getAccount = vi.mocked(ApiClient.prototype.getAccountSummary);
    getAccount.mockResolvedValueOnce({ ...EMPTY_ACCOUNT, status: "unconfigured", missingNames: ["TOSS_CLIENT_ID"] });
    getAccount.mockResolvedValue({
      ...EMPTY_ACCOUNT, status: "connected", cashBalanceKrw: "0",
      totalValuationKrw: "1500000", unrealizedPnlKrw: "-25000", returnPct: "-1.25",
    });
    vi.spyOn(ApiClient.prototype, "canConfigureTossSession", "get").mockReturnValue(true);
    const save = vi.spyOn(ApiClient.prototype, "saveTossCredentials").mockResolvedValue(undefined);
    render(<App />);
    await waitFor(() => expect(screen.getByTestId("toss-connection-status")).toHaveAttribute("data-status", "unconfigured"));
    expect(screen.getByTestId("account-cash-balance")).toHaveTextContent("—");
    await act(async () => {});
    const opener = screen.getByTestId("toss-connect-settings");
    opener.focus();
    fireEvent.click(opener);
    const dialog = within(screen.getByTestId("toss-connect-modal"));
    expect(dialog.getByTestId("toss-connect-verify")).toHaveFocus();
    const secret = dialog.getByLabelText("Client Secret");
    fireEvent.change(dialog.getByLabelText("Client ID"), { target: { value: "fixture-id" } });
    fireEvent.change(secret, { target: { value: "fixture-value" } });
    expect(dialog.getByLabelText("계좌 식별 번호")).not.toBeRequired();
    fireEvent.click(dialog.getByTestId("toss-connect-submit"));
    expect(secret).toHaveValue("");
    await waitFor(() => expect(screen.queryByTestId("toss-connect-modal")).toBeNull());
    expect(save).toHaveBeenCalledOnce();
    expect(save).toHaveBeenCalledWith({ client_id: "fixture-id", client_secret: "fixture-value" });
    expect(opener).toHaveFocus();
    expect(screen.getByTestId("account-cash-balance")).toHaveTextContent("0원");
    expect(screen.getByTestId("account-total-valuation")).toHaveTextContent("150만원");
    expect(screen.getByTestId("account-total-valuation")).toHaveAttribute("title", "1,500,000원");
    expect(screen.getByTestId("account-unrealized-pnl")).toHaveClass("signal-risk");
    expect(screen.getByTestId("account-return-pct")).toHaveTextContent("-1.25%");
  });

  it("35개 셀 오류를 상단, 창 헤더, 수렴 헤더와 정확히 맞추고 근거에서 상세를 보여 준다", async () => {
    const cells = CELL_CATALOG.map(({ cellId }, index) => ({
      cell_id: cellId,
      collection_status: index < 35 || index === 70 ? "ERROR" : "VERIFIED_LIVE",
      error_reason_code: index < 35 ? "FETCH_FAILED" : index === 70 ? "UNOFFICIAL_ONLY" : undefined,
      error_detail_ko: index === 0 ? "공식 원천 서버에서 요청 응답을 받지 못했습니다." : undefined,
      verified_sources: index > 70 ? ["c10_shadow_feed"] : ["c01_fred_api"],
      u: index === 36 ? 1 : 0,
    }));
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue(normalizeSnapshot({
      ...initial, cells, connectors_summary: { error_count: 0, cells_error_count: 35 },
    }));
    vi.spyOn(ApiClient.prototype, "getConnectorHealth")
      .mockResolvedValue({ ok: true, connectors: [], dart_last_ok_at: null, dart_fail_closed: false });
    vi.spyOn(ApiClient.prototype, "getCellEvidence").mockResolvedValue([]);
    render(<App />);
    const root = screen.getByTestId("radial-root");
    const badge = screen.getByTestId("data-integrity-badge");
    const header = root.querySelector(".scc-header");
    const expectCount = (count: number) => {
      expect(root.querySelectorAll('.heatmap-cell[data-cell-status="error"]')).toHaveLength(count);
      const windows = [...root.querySelectorAll("[data-testid^='window-health-']")];
      expect(windows).toHaveLength(10);
      expect(windows.reduce((total, window) => total + Number(window.getAttribute("data-error-count")), 0)).toBe(count);
      expect(badge).toHaveAttribute("data-cell-error-count", String(count));
      expect(header).toHaveAttribute("data-error-count", String(count));
    };
    await waitFor(() => expectCount(35));
    expect(badge).toHaveTextContent("오류 35칸 · 정상 35");
    expect(header).toHaveTextContent("수집 오류 35칸");
    expect(root.querySelectorAll("[data-cell-state^='live-']")).toHaveLength(35);
    expect(badge).toHaveAttribute("data-cell-unavailable-count", "30");
    fireEvent.click(badge);
    fireEvent.click(screen.getByRole("button", { name: "오류 셀" }));
    expect(screen.getByTestId("cell-health-summary")).toHaveTextContent("오류 35칸");
    const first = screen.getByRole("button", { name: new RegExp(`^${cells[0].cell_id} `) });
    first.focus();
    fireEvent.click(first);
    expect(await screen.findByTestId("cell-evidence-status")).toHaveTextContent(cells[0].error_detail_ko ?? "");
    fireEvent.click(screen.getByRole("button", { name: "원천 근거 닫기" }));
    expect(first).toHaveFocus();
    await act(async () => {
      notifyTick(normalizeTick({ type: "cockpit:tick", dirty_cells: [
        { cell_id: cells[0].cell_id, u: 0, active: false, collection_status: "VERIFIED_LIVE" },
      ] })!);
    });
    expectCount(34);
    expect(cell(cells[0].cell_id)).toHaveTextContent("0곳 · 정상");
  });

  it("전칸이 조용히 검증된 경우에도 정상 100칸을 표시한다", async () => {
    const cells = CELL_CATALOG.map(({ cellId }) => ({ cell_id: cellId, u: 0, collection_status: "VERIFIED_LIVE" }));
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue(normalizeSnapshot({ ...initial, cells }));
    render(<App />);
    await waitFor(() => expect(screen.getByTestId("data-integrity-badge")).toHaveTextContent("정상 100칸"));
    expect(screen.getByTestId("signal-convergence-core")).not.toHaveTextContent("수집 오류");
  });

  it.each(["0", "-3", "abc"])("계좌 번호 %s는 제출 전에 거부한다", async (seq) => {
    vi.spyOn(ApiClient.prototype, "canConfigureTossSession", "get").mockReturnValue(true);
    const save = vi.spyOn(ApiClient.prototype, "saveTossCredentials");
    render(<App />);
    await act(async () => {});
    fireEvent.click(screen.getByTestId("toss-connect-settings"));
    const dialog = within(screen.getByTestId("toss-connect-modal"));
    fireEvent.change(dialog.getByLabelText("Client ID"), { target: { value: "fixture-id" } });
    fireEvent.change(dialog.getByLabelText("Client Secret"), { target: { value: "fixture-secret" } });
    fireEvent.change(dialog.getByLabelText("계좌 식별 번호"), { target: { value: seq } });
    fireEvent.click(dialog.getByTestId("toss-connect-submit"));
    expect(dialog.getByTestId("toss-connect-result")).toHaveTextContent("올바른 계좌 식별 번호");
    expect(save).not.toHaveBeenCalled();
  });

  it.each([
    ["toss_ip_not_allowed", "허용 IP 확인", "토스증권 WTS > 설정 > Open API > 허용 IP 관리에서 현재 PC 공인 IP를 등록한 후 [연결 재확인]을 클릭하세요"],
    ["toss_auth_failed", "API 키 확인", "토스 API 인증에 실패했습니다."],
    ["toss_account_not_found", "계좌 확인", "이 키로 조회할 수 있는 토스 계좌를 찾지 못했습니다."],
  ])("%s를 스트립과 모달에 같은 안내로 표시한다", async (code, label, detail) => {
    vi.spyOn(ApiClient.prototype, "canConfigureTossSession", "get").mockReturnValue(true);
    vi.spyOn(ApiClient.prototype, "saveTossCredentials").mockRejectedValue(new Error(code));
    render(<App />);
    await act(async () => {});
    const opener = screen.getByTestId("toss-connect-settings");
    opener.focus();
    fireEvent.click(opener);
    const modal = screen.getByTestId("toss-connect-modal");
    vi.mocked(ApiClient.prototype.getAccountSummary).mockResolvedValue({ ...EMPTY_ACCOUNT, status: "error", keysConfigured: false,
      connectionIssue: code as "toss_auth_failed" });
    const dialog = within(modal);
    fireEvent.change(dialog.getByLabelText("Client ID"), { target: { value: "fixture-id" } });
    fireEvent.change(dialog.getByLabelText("Client Secret"), { target: { value: "fixture-secret" } });
    fireEvent.click(dialog.getByTestId("toss-connect-submit"));
    await waitFor(() => expect(dialog.getByTestId("toss-connect-result")).toHaveTextContent(detail));
    expect(screen.getByTestId("toss-connection-status")).toHaveTextContent(label);
    expect(modal).not.toHaveTextContent("fixture-secret");
    expect(dialog.getByLabelText("Client Secret")).toHaveValue("");
    fireEvent.keyDown(modal, { key: "Escape" });
    expect(opener).toHaveFocus();
    expect(screen.queryByTestId("toss-connect-modal")).toBeNull();
  });

  it("전진채점 합계가 0이면 적중률과 행을 채점 대기로 보여 준다", async () => {
    vi.spyOn(ApiClient.prototype, "getForwardScorecard").mockResolvedValue(normalizeScorecard({
      summary: { scored_count: 0 },
      daily_records: [{ pick_date: "20261127", ticker: "005930", hit: false }],
    }));
    render(<App />);
    fireEvent.click(screen.getByTestId("telemetry-scorecard"));
    expect(await screen.findByTestId("kpi-hit-rate")).toHaveTextContent("채점 대기");
    expect(screen.getByRole("row", { name: /20261127/ })).toHaveTextContent("채점 대기");
  });
  it("C10 대기 10칸에 들어온 실시간 진실과 IP 오류를 네 위치에 함께 반영한다", async () => {
    const ids = CELL_CATALOG.filter((c) => c.windowId === "C10").map((c) => c.cellId);
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue(normalizeSnapshot({ ...initial,
      cells: ids.map((cell_id) => ({ cell_id, collection_status: "ERROR", error_reason_code: "NO_VERIFIED_RECORDS" })) }));
    render(<App />);
    await waitFor(() => expect(cell("C10-01")).toHaveTextContent("검증 대기"));
    const quote = ["C10-01", "C10-02", "C10-07", "C10-09"];
    const dirty_cells = ids.filter((id) => id !== "C10-08").map((cell_id) => quote.includes(cell_id)
      ? { cell_id, u: 0, active: false, collection_status: "VERIFIED_LIVE", verified_sources: ["public_krx"], last_verified_at: "2026-11-28T12:00:00Z" }
      : { cell_id, collection_status: "ERROR", collection_reason_code: "TOSS_IP_NOT_ALLOWED", collection_reason_ko: "허용 IP 미등록" });
    await act(async () => notifyTick(normalizeTick({ type: "cockpit:tick", dirty_cells })!));
    expect(cell("C10-01")).toHaveTextContent("0곳 · 정상");
    expect(cell("C10-03")).toHaveTextContent("오류 · IP");
    expect(cell("C10-03").title).toContain("허용 IP 미등록");
    expect(cell("C10-08")).toHaveTextContent("검증 대기");
    expect(screen.getByTestId("window-health-C10")).toHaveAttribute("data-normal-count", "4");
    expect(screen.getByTestId("window-health-C10")).toHaveAttribute("data-error-count", "5");
    expect(screen.getByTestId("data-integrity-badge")).toHaveAttribute("data-cell-error-count", "5");
    expect(document.querySelector(".scc-header")).toHaveAttribute("data-error-count", "5");
  });

  it("저장된 키를 유지하고 세 곳에서 명시적 재확인만 수행한다", async () => {
    vi.spyOn(ApiClient.prototype, "canConfigureTossSession", "get").mockReturnValue(true);
    const initialAccount = { ...EMPTY_ACCOUNT, status: "error" as const, keysConfigured: true, connectionIssue: "toss_ip_not_allowed" as const };
    const readAccount = vi.mocked(ApiClient.prototype.getAccountSummary).mockResolvedValue(initialAccount);
    const save = vi.spyOn(ApiClient.prototype, "saveTossCredentials");
    const submit = vi.spyOn(ApiClient.prototype, "submitManualOrder");
    render(<App />);
    await screen.findByTestId("toss-keys-auto-linked");
    expect(screen.queryByTestId("toss-connect-cta")).toBeNull();
    const settings = screen.getByTestId("toss-connect-settings");
    expect(settings).toHaveTextContent("허용 IP 상태");
    const pending = deferred<typeof initialAccount>();
    readAccount.mockClear().mockReturnValueOnce(pending.promise);
    const inline = screen.getByTestId("toss-recheck-inline");
    fireEvent.click(inline);
    fireEvent.click(inline);
    expect(readAccount.mock.calls).toEqual([[true]]);
    await act(async () => pending.resolve(initialAccount));
    await act(async () => { fireEvent.click(settings); });
    expect(readAccount.mock.calls).toEqual([[true], [true]]);
    const dialog = within(screen.getByTestId("toss-connect-modal"));
    expect(dialog.getByTestId("toss-keys-saved-banner")).toHaveTextContent("로컬 .env 라이브 API 키 자동연동됨");
    expect(dialog.getByTestId("toss-connect-verify")).toHaveFocus();
    expect(dialog.getByTestId("toss-connect-result")).toHaveTextContent("허용 IP 관리");
    expect(dialog.queryByLabelText("Client Secret")).toBeNull();
    fireEvent.click(dialog.getByTestId("toss-replace-keys-toggle"));
    expect(dialog.getByLabelText("Client Secret")).toHaveValue("");
    fireEvent.click(dialog.getByTestId("toss-replace-keys-toggle"));
    expect(dialog.queryByTestId("toss-connect-submit")).toBeNull();
    readAccount.mockResolvedValue({ ...EMPTY_ACCOUNT, status: "connected" }); // A legacy result can omit the bit.
    await act(async () => { fireEvent.click(dialog.getByTestId("toss-connect-verify")); });
    expect(dialog.getByTestId("toss-keys-saved-banner")).toBeVisible();
    expect(readAccount.mock.calls).toEqual([[true], [true], [true]]);
    fireEvent.click(dialog.getByTestId("toss-connect-close"));
    expect(settings).toHaveTextContent("연결 재확인");
    await act(async () => { fireEvent.click(settings); });
    expect(readAccount.mock.calls).toEqual([[true], [true], [true], [true]]);
    expect(screen.queryByLabelText("Client ID")).toBeNull();
    expect(save).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
  });

  it("정규장 종료 틱이 들어오면 기존 BUY 초안과 직접 확인을 폐기한다", async () => {
    vi.mocked(ApiClient.prototype.getAccountSummary).mockResolvedValue({ ...EMPTY_ACCOUNT, status: "connected", regularSessionOpen: true });
    vi.spyOn(ApiClient.prototype, "getTossOrderReadiness").mockResolvedValue({ enabled: true, has_trading_scope: true,
      account_bound: true, reason: "ready", cash_buying_power: "500000000", missing_env_keys: [] });
    vi.spyOn(ApiClient.prototype, "getRecommendedPicks").mockResolvedValue({ ok: true, pick_date: "20261127", picks: initial.picks });
    const submit = vi.spyOn(ApiClient.prototype, "submitManualOrder");
    render(<App />);
    await screen.findByText("토스 주문 권한 확인");
    const form = within(screen.getByTestId("manual-order-window"));
    fireEvent.click(form.getByLabelText(/위 종목·호가/));
    expect(form.getByTestId("manual-order-confirm")).toBeEnabled();
    await act(async () => notifyTick(normalizeTick({ type: "cockpit:tick", kst_phase: "scored", regular_session_open: false })!));
    expect(screen.getByTestId("kospi-prime-picks")).toHaveAttribute("data-pick-mode", "reference");
    const closedForm = within(screen.getByTestId("manual-order-window"));
    expect(closedForm.getByLabelText(/위 종목·호가/)).not.toBeChecked();
    expect(closedForm.getByTestId("manual-order-confirm")).toBeDisabled();
    expect(closedForm.getByText("종목을 선택하세요")).toBeInTheDocument();
    expect(submit).not.toHaveBeenCalled();
  });

  it.each([
    ["마감", "NEUTRAL", 60, false, "reference", 2],
    ["위험회피", "RISK_OFF", 10, false, "blocked", 0],
    ["DART 지연", "NEUTRAL", 61, false, "blocked", 0],
    ["지뢰", "NEUTRAL", 12, true, "reference", 0],
    ["복합 사유", "NEUTRAL", 12, false, "blocked", 0],
  ] as const)("장외 후보와 BUY 초안 분리 · %s", async (caseName, regime, age, mine, mode, count) => {
    vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-11-27T09:00:00Z"));
    const shortlist = primeFixture.map((row) => ({ ...row, quote_is_live: undefined, mine_block_reason_ko: mine ? "지뢰 차단" : null }));
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockResolvedValue({ ...initial, kospi_prime_picks: shortlist,
      dart_fresh_sec: age, market_data_mode: "PUBLIC_KRX", phase: "SCORED", regular_session_open: false });
    vi.mocked(ApiClient.prototype.getSectorDesk).mockResolvedValue({ ...deskFixture,
      kst_phase: "scored", regime, entry_allowed: false, entry_block_reason_ko: "15:35 이후 장 마감 채점(SCORED) — 익일 장전 대기" + (caseName === "복합 사유" ? " · 추가 차단" : "") });
    const readiness = vi.spyOn(ApiClient.prototype, "getTossOrderReadiness");
    const submit = vi.spyOn(ApiClient.prototype, "submitManualOrder");
    render(<App />);
    await act(async () => {});
    const board = screen.getByTestId("kospi-prime-picks");
    expect(board).toHaveAttribute("data-pick-mode", mode);
    expect(within(board).queryAllByRole("article")).toHaveLength(count);
    if (count) {
      expect(board).toHaveTextContent("장외 참고");
      fireEvent.click(within(board).getByTestId("prime-pick-select-005930"));
      expect(screen.getByTestId("manual-order-window")).toHaveTextContent("005930");
    } else {
      expect(screen.getByTestId("manual-order-window")).toHaveTextContent("종목을 선택하세요");
    }
    expect(screen.getByTestId("manual-order-confirm")).toBeDisabled();
    expect(readiness).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
  });

  it("초기 스냅샷이 늦게 도착해도 더 최신인 C10/IP 판정과 DART 차단을 보존한다", async () => {
    const slow = deferred<typeof initial>();
    vi.mocked(ApiClient.prototype.getInitialSnapshot).mockReturnValue(slow.promise);
    render(<App />);
    await act(async () => notifyTick(normalizeTick({ type: "cockpit:tick", dart_fail_closed: true,
      dirty_cells: [{ cell_id: "C10-03", collection_status: "ERROR", collection_reason_code: "TOSS_IP_NOT_ALLOWED" }] })!));
    await act(async () => slow.resolve({ ...initial, cells: [...initial.cells, { ...initial.cells[0], cell_id: "C10-03" }] }));
    expect(cell("C10-03")).toHaveTextContent("오류 · IP");
    expect(screen.getByTestId("dart-status")).toHaveTextContent("FAIL-CLOSED");
    expect(screen.getByTestId("market-mode")).toHaveTextContent("PUBLIC 시세");
    expect(screen.getByTestId("kospi-prime-picks")).toHaveAttribute("data-pick-mode", "blocked");
  });

});
