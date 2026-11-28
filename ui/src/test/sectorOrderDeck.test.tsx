import { fireEvent, render, screen, within } from "@testing-library/react";
import { useRef, useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { ApiClient, normalizeSnapshot } from "../api/client";
import { demoHoldingPlaybooks, demoSectorDesk } from "../api/demo";
import type { ManualOrderRequest, SessionOrder } from "../api/types";
import { krxTickKrw, type OrderActions } from "../components/ManualOrderWindow";
import { DecisionDesk } from "../components/SectorOrderDeck";
import { RadialWindow } from "../components/RadialWindow";
import { CELL_CATALOG } from "../data/cells";

function mockActions() {
  const actions = {
    getTossOrderReadiness: vi.fn(async () => ({
      enabled: true, has_trading_scope: true, account_bound: true, reason: "ready", missing_env_keys: [],
      cash_buying_power: "500000000", sellable_quantity: "1000",
    })),
    getBuyingPower: vi.fn(async () => "500000000"),
    getSellableQuantity: vi.fn(async () => "1000"),
    submitManualOrder: vi.fn(async () => ({ order_id: "example-1" })),
    cancelManualOrder: vi.fn(async () => ({ order_id: "example-cancel" })),
  } satisfies OrderActions;
  return actions;
}

function Fixture({ actions, offline = false, mine = false, sessionOpen = true, sell = false }: {
  actions: OrderActions; offline?: boolean; mine?: boolean; sessionOpen?: boolean; sell?: boolean;
}) {
  const [selected, setSelected] = useState<string>();
  const [sector, setSector] = useState("");
  const [orders, setOrders] = useState<SessionOrder[]>([]);
  const ledger = useRef({ pending: false, uncertain: new Set<string>() });
  const stocks = demoSectorDesk("C03").active_sector_stocks;
  const picks = [stocks[0], stocks[1], demoSectorDesk("C04").active_sector_stocks[0]]
    .map((stock) => ({ stock, evidence: [{ cellId: "C03-02", sources: ["SEC"], asOf: null }] }));
  return <>
    <RadialWindow windowId="C04" titleKo="전력망" gridArea="C04"
      cellPresentation={new Map()} counts={{ normal: 0, error: 0, unavailable: 0 }}
      cells={CELL_CATALOG.filter((cell) => cell.windowId === "C04")} cellState={new Map()}
      riskCells={new Set()} traceLitCells={new Set()} traceMode={false}
      onCellClick={vi.fn()} onCellHover={vi.fn()} onSelectSector={setSector} />
    <span data-testid="sector-evidence">{sector}</span>
    <DecisionDesk picks={picks} chosenTicker={selected} onChooseTicker={setSelected} emptyReason="관망" pickMode={sessionOpen ? "actionable" : "reference"}
      traceTicker={null} sellReview={sell ? { ticker: "005930", request: 1 } : null} playbooks={demoHoldingPlaybooks()}
      dartReady={!mine} regularSessionOpen={sessionOpen} accountStatus={offline ? "offline" : "connected"} accountRevision={0}
      offline={offline} actions={actions} orders={orders} ledger={ledger.current} onOrdersChange={setOrders}
      onTrace={vi.fn()} onEvidence={vi.fn()} onOpenTossConnect={vi.fn()} />
  </>;
}

describe("KOSPI 대형주와 토스 수동 주문", () => {
  it("후보를 두 종목만 표시하고 외곽 제목은 원천 근거를 연다", async () => {
    const actions = mockActions();
    render(<Fixture actions={actions} />);
    const desk = screen.getByTestId("decision-desk");
    expect(within(desk).getAllByRole("article").map((row) => row.dataset.testid)).toEqual(["pick-005930", "pick-000660"]);
    expect(desk.querySelector("[data-sector-chip]")).toBeNull();
    expect(within(desk).getByTestId("prime-pick-select-005930")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "C04 전력망" }));
    expect(screen.getByTestId("sector-evidence")).toHaveTextContent("C04");
    fireEvent.click(within(desk).getByTestId("prime-pick-select-000660"));
    await within(desk).findByText("토스 주문 권한 확인");
    expect(actions.getTossOrderReadiness).toHaveBeenLastCalledWith("000660");
    expect(actions.submitManualOrder).not.toHaveBeenCalled();
  });

  it("사람이 체크한 뒤 확정 버튼을 눌러야 제출하고 접수 내역의 별도 클릭으로만 취소한다", async () => {
    const actions = mockActions();
    render(<Fixture actions={actions} />);
    const pane = within(screen.getByTestId("manual-order-window"));
    await pane.findByText("토스 주문 권한 확인");
    const submit = pane.getByRole("button", { name: "토스 매수 주문 확정" });
    expect(submit).toBeDisabled();
    expect(actions.submitManualOrder).not.toHaveBeenCalled();
    expect(actions.getBuyingPower).not.toHaveBeenCalled();
    expect(pane.getByLabelText("호가")).toHaveValue("71500");
    expect(pane.getByLabelText("주식 수")).toHaveValue("100");
    expect(pane.getByRole("button", { name: "손실10만 권장" })).toHaveTextContent("100주");
    expect(pane.getByText("예상 주문금액 7,150,000원")).toBeInTheDocument();
    expect(pane.getByText(/최대 예상 손실 -100,000원/)).toBeInTheDocument();
    fireEvent.click(pane.getByRole("button", { name: "계좌 조회" }));
    await pane.findByText(/매수 가능 500,000,000원/);
    expect(actions.getTossOrderReadiness).toHaveBeenCalledTimes(2);

    const confirmation = pane.getByRole("checkbox", { name: /직접 확인했습니다/ });
    fireEvent.click(confirmation);
    expect(actions.submitManualOrder).not.toHaveBeenCalled();
    fireEvent.click(pane.getByRole("button", { name: "1주" }));
    expect(submit).toBeDisabled();
    fireEvent.click(confirmation);
    fireEvent.click(submit);
    const cancel = await pane.findByRole("button", { name: "취소" });
    expect(actions.submitManualOrder).toHaveBeenCalledTimes(1);
    expect(actions.submitManualOrder).toHaveBeenCalledWith(expect.objectContaining({
      symbol: "005930", side: "BUY", order_type: "LIMIT", quantity: "1", price: "71500",
      user_confirmed: true, confirmed_at_ms: expect.any(Number), client_order_id: expect.any(String),
    }));
    expect(actions.cancelManualOrder).not.toHaveBeenCalled();
    fireEvent.click(cancel);
    await pane.findByText(/취소 접수$/);
    expect(actions.cancelManualOrder).toHaveBeenCalledTimes(1);
    expect(actions.cancelManualOrder).toHaveBeenCalledWith("example-1", expect.objectContaining({ user_confirmed: true }));
  });

  it("계좌 준비 조회에서 정규장 종료를 확인하면 후보를 참고로 전환하고 BUY 초안을 비운다", async () => {
    const actions = mockActions();
    actions.getTossOrderReadiness.mockResolvedValue({ ...(await actions.getTossOrderReadiness()), regular_session_open: false } as
      Awaited<ReturnType<typeof actions.getTossOrderReadiness>>);
    render(<Fixture actions={actions} />);
    await screen.findByText("토스 주문 권한 확인");
    expect(screen.getByTestId("kospi-prime-picks")).toHaveAttribute("data-pick-mode", "reference");
    expect(within(screen.getByTestId("manual-order-window")).getByText(/삼성전자/)).toBeInTheDocument();
    expect(screen.getByTestId("manual-order-confirm")).toBeDisabled();
    expect(actions.submitManualOrder).not.toHaveBeenCalled();
  });

  it("오프라인은 계좌 조회와 제출을 잠그고 매도 알림으로 SELL을 열 수 있다", () => {
    const actions = mockActions();
    render(<Fixture actions={actions} offline sell />);
    expect(screen.getByText("계좌 연결 확인 필요")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "매도" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "토스 매도 주문 확정" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "계좌 조회" })).toBeDisabled();
    expect(actions.getTossOrderReadiness).not.toHaveBeenCalled();
  });

  it("DART 지뢰 매수와 하방 상한을 넘긴 매수를 차단한다", async () => {
    const actions = mockActions();
    const { rerender } = render(<Fixture actions={actions} />);
    await screen.findByText("토스 주문 권한 확인");
    // One tick over the cap still satisfies the loss and R:R limits.
    fireEvent.change(screen.getByLabelText("호가"), { target: { value: "71600" } });
    expect(screen.getByTestId("order-block-reason")).toHaveTextContent("호가가 안전매수가를 초과했습니다 · 매수 차단");
    fireEvent.click(screen.getByRole("checkbox", { name: "하방 경고 확인" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /직접 확인했습니다/ }));
    expect(screen.getByRole("button", { name: "토스 매수 주문 확정" })).toBeDisabled();
    rerender(<Fixture key="mine" actions={actions} mine />);
    await screen.findByText("토스 주문 권한 확인");
    expect(screen.getByTestId("order-block-reason")).toHaveTextContent("DART 공시 신선도 확인 중");
    expect(actions.submitManualOrder).not.toHaveBeenCalled();
  });

  it("KRX 호가가 경계에서 바뀌고 1억 원 확인을 별도로 받는다", async () => {
    expect(krxTickKrw(1999, false)).toBe(1);
    expect(krxTickKrw(2000, false)).toBe(5);
    expect(krxTickKrw(50_000, false)).toBe(100);
    expect(krxTickKrw(50_000, true)).toBe(5);
    render(<Fixture actions={mockActions()} />);
    await screen.findByText("토스 주문 권한 확인");
    const price = screen.getByLabelText("호가");
    fireEvent.change(price, { target: { value: "50000" } });
    fireEvent.click(screen.getByRole("button", { name: "호가 한 틱 내리기" }));
    expect(price).toHaveValue("49950");
    fireEvent.click(screen.getByRole("button", { name: "호가 한 틱 올리기" }));
    expect(price).toHaveValue("50000");
    fireEvent.change(price, { target: { value: "71500" } });
    fireEvent.change(screen.getByLabelText("주식 수"), { target: { value: "1400" } });
    fireEvent.click(screen.getByRole("checkbox", { name: /직접 확인했습니다/ }));
    expect(screen.getByRole("button", { name: "토스 매수 주문 확정" })).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: "1억 원 이상 확인" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /직접 확인했습니다/ }));
    expect(screen.getByRole("button", { name: "토스 매수 주문 확정" })).toBeEnabled();
  });

  it("응답이 불확실한 주문은 같은 초안에서 다시 전송하지 않는다", async () => {
    const actions = mockActions();
    actions.submitManualOrder.mockRejectedValueOnce(new Error("order_outcome_unknown"));
    render(<Fixture actions={actions} />);
    await screen.findByText("토스 주문 권한 확인");
    const confirm = screen.getByRole("checkbox", { name: /직접 확인했습니다/ });
    const submit = screen.getByRole("button", { name: "토스 매수 주문 확정" });
    fireEvent.click(confirm);
    fireEvent.click(submit);
    await screen.findByText(/토스 앱\/WTS에서 주문 상태를 확인하세요/);
    fireEvent.click(confirm);
    expect(submit).toBeDisabled();
    expect(actions.submitManualOrder).toHaveBeenCalledTimes(1);
  });
  it("정규장 외에는 별도 확인을 요구하고, 브로커 종료 거부 후 확인을 다시 요구한다", async () => {
    const actions = mockActions();
    actions.submitManualOrder.mockRejectedValueOnce(new Error("regular_session_closed"));
    render(<Fixture actions={actions} sessionOpen={false} sell />);
    await screen.findByText("토스 주문 권한 확인");
    const confirm = screen.getByRole("checkbox", { name: /위 종목/ });
    const submit = screen.getByTestId("manual-order-confirm");
    fireEvent.click(confirm);
    expect(submit).toBeDisabled();
    fireEvent.click(screen.getByRole("checkbox", { name: /정규장 외 토스 접수/ }));
    expect(confirm).not.toBeChecked();
    fireEvent.click(confirm);
    expect(submit).toBeEnabled();
    fireEvent.click(submit);
    expect(await screen.findByText(/토스 주문 접수 종료/)).toBeVisible();
    expect(submit).toBeDisabled();
    expect(actions.submitManualOrder).toHaveBeenCalledOnce();
  });

  it.each(["mine_blocked", "mine_shield_buy_blocked"])("서버의 지뢰 거부 %s를 표시하고 재전송을 막는다", async (code) => {
    const actions = mockActions();
    actions.submitManualOrder.mockRejectedValueOnce(new Error(code));
    render(<Fixture actions={actions} />);
    await screen.findByText("토스 주문 권한 확인");
    fireEvent.click(screen.getByRole("checkbox", { name: /위 종목/ }));
    const submit = screen.getByTestId("manual-order-confirm");
    fireEvent.click(submit);
    expect(await screen.findByText(/이 종목의 매수 주문이 거부/)).toBeVisible();
    expect(submit).toBeDisabled();
  });
});

describe("Wave 8 API 정규화", () => {
  it("스냅샷의 섹터와 REST 쿼리 및 계좌 수량을 보존한다", async () => {
    const desk = demoSectorDesk("C04");
    expect(normalizeSnapshot({ sector_desk: desk }).sector_desk).toEqual(desk);
    const fetchFn = vi.fn(async (url: string | URL | Request) => {
      if (String(url).includes("sellable-quantity")) return new Response(JSON.stringify({ sellableQuantity: "11" }));
      return new Response(JSON.stringify({ ok: true, sector_desk: desk }));
    });
    const client = new ApiClient({ fetchFn, hasTauri: () => false });
    expect(await client.getSectorDesk("C04")).toEqual(desk);
    expect(fetchFn).toHaveBeenCalledWith(expect.stringMatching(/\/api\/sector-desk\?sector=C04$/), expect.anything());
    expect(await client.getSellableQuantity("005930")).toBe("11");
    expect(fetchFn).toHaveBeenCalledWith(expect.stringMatching(/sellable-quantity\?symbol=005930$/), expect.anything());
  });

  it("IPC 응답이 불확실하면 주문을 REST로 재전송하지 않는다", async () => {
    const request: ManualOrderRequest = {
      symbol: "005930", side: "BUY", order_type: "LIMIT", time_in_force: "DAY", price: "71500", quantity: "1",
      high_value_acknowledged: false, downside_acknowledged: false,
      user_confirmed: true, confirmed_at_ms: 1, client_order_id: "example",
    };
    const tauriInvoke = vi.fn().mockRejectedValue(new Error("timeout"));
    const fetchFn = vi.fn();
    const client = new ApiClient({ fetchFn, tauriInvoke, hasTauri: () => true });
    await expect(client.submitManualOrder(request)).rejects.toThrow("timeout");
    expect(tauriInvoke).toHaveBeenCalledTimes(1);
    expect(tauriInvoke).toHaveBeenCalledWith("submit_manual_order", { request });
    expect(fetchFn).not.toHaveBeenCalled();
  });

  it("제출과 취소에 서버가 받는 평면 증표를 보낸다", async () => {
    const confirmation = { user_confirmed: true, confirmed_at_ms: 123, client_order_id: "example" } as const;
    const request: ManualOrderRequest = {
      ...confirmation, symbol: "005930", side: "SELL", order_type: "MARKET", time_in_force: "DAY", quantity: "2",
      high_value_acknowledged: false, downside_acknowledged: false,
    };
    const fetchFn = vi.fn(async () => Response.json({ order_id: "reply" }));
    const rest = new ApiClient({ fetchFn, hasTauri: () => false });
    await rest.submitManualOrder(request);
    await rest.cancelManualOrder("id", confirmation);
    expect(fetchFn).toHaveBeenNthCalledWith(1, expect.stringMatching(/manual-orders$/), expect.objectContaining({
      method: "POST", body: JSON.stringify(request),
    }));
    expect(fetchFn).toHaveBeenNthCalledWith(2, expect.stringMatching(/manual-orders\/id\/cancel$/), expect.objectContaining({
      method: "POST", body: JSON.stringify(confirmation),
    }));
    const tauriInvoke = vi.fn().mockResolvedValue({ order_id: "reply" });
    const tauri = new ApiClient({ fetchFn, tauriInvoke, hasTauri: () => true });
    await tauri.cancelManualOrder("id", confirmation);
    expect(tauriInvoke).toHaveBeenCalledWith("cancel_manual_order", { order_id: "id", ...confirmation });
  });
});
