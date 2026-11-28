import { useRef, useState } from "react";
import type { ApiClient } from "../api/client";
import type { ManualOrderConfirmation, OrderSide, OrderType, SessionOrder, TossOrderReadiness } from "../api/types";
import { CompactPager, pageWindow } from "./VizWidgets";

export interface OrderSelection {
  ticker: string;
  name: string;
  side: OrderSide;
  lastPrice: number;
  entry: number;
  stop: number;
  target: number;
  stretch: number;
  tickSize: number;
  isEtf: boolean;
  suggestedQuantity: number;
  buyBlock?: string;
}

export type OrderActions = Pick<ApiClient,
  "getTossOrderReadiness" | "getBuyingPower" | "getSellableQuantity" | "submitManualOrder" | "cancelManualOrder">
  & Partial<Pick<ApiClient, "transport">>;

export interface OrderSessionLedger {
  pending: boolean;
  uncertain: Set<string>;
}

const HIGH_VALUE_KRW = 100_000_000;
const MAX_ORDER_KRW = 3_000_000_000;
const won = (value: number) => `${value.toLocaleString("ko-KR")}원`;

export function krxTickKrw(price: number, isEtf: boolean): number {
  if (price < 2_000) return 1;
  if (isEtf || price < 5_000) return 5;
  if (price < 20_000) return 10;
  if (price < 50_000) return 50;
  if (price < 200_000) return 100;
  if (price < 500_000) return 500;
  return 1_000;
}

function positiveInteger(input: string): number {
  const value = Number(input);
  return /^[1-9][0-9]*$/.test(input) && Number.isSafeInteger(value) ? value : 0;
}

function stepPrice(price: number, direction: -1 | 1, isEtf: boolean): number {
  if (price <= 0) return 1;
  const tick = krxTickKrw(direction === -1 ? price - 1 : price, isEtf);
  if (direction === -1) return Math.max(1, Math.floor((price - 1) / tick) * tick);
  return (Math.floor(price / tick) + 1) * tick;
}

function isUncertain(error: unknown): boolean {
  return /outcome_unknown|invalid_(?:toss_response|order_receipt)|toss_(?:transport_error|invalid_response)|failed to fetch|network|timeout|HTTP 5\d{2}/i.test(String(error));
}

interface ManualOrderWindowProps {
  selection: OrderSelection | null;
  readiness?: TossOrderReadiness;
  readinessMessage?: string;
  actions?: OrderActions;
  offline: boolean;
  orders: SessionOrder[];
  ledger?: OrderSessionLedger;
  onOrdersChange: (update: (previous: SessionOrder[]) => SessionOrder[]) => void;
}

export function ManualOrderWindow({
  selection, readiness, readinessMessage, actions, offline, orders, ledger, onOrdersChange,
}: ManualOrderWindowProps): JSX.Element {
  const [side, setSide] = useState<OrderSide>(selection?.side ?? "BUY");
  const [kind, setKind] = useState<OrderType>("LIMIT");
  const [priceInput, setPrice] = useState(() => selection?.entry ? String(selection.entry) : "");
  const [quantityInput, setQuantity] = useState(() => String(selection?.suggestedQuantity || 1));
  const [confirmed, setConfirmed] = useState<string>();
  const [downsideAck, setDownsideAck] = useState<string>();
  const [highValueAck, setHighValueAck] = useState<string>();
  const [capacity, setCapacity] = useState<{ cash?: string; sellable?: string; unavailable?: boolean }>();
  const [refreshing, setRefreshing] = useState(false);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const [orderPage, setOrderPage] = useState(1);
  const localLedger = useRef<OrderSessionLedger>({ pending: false, uncertain: new Set() });
  const session = ledger ?? localLedger.current;

  const live = !!actions && !offline && readiness?.enabled === true &&
    readiness.has_trading_scope && readiness.account_bound && !capacity?.unavailable;
  const cash = capacity ? capacity.cash : readiness?.cash_buying_power;
  const sellable = capacity ? capacity.sellable : readiness?.sellable_quantity;
  const limit = positiveInteger(priceInput);
  const quantity = positiveInteger(quantityInput);
  const lastPrice = Math.round(selection?.lastPrice ?? 0);
  const price = kind === "MARKET" ? lastPrice : limit;
  const isEtf = selection?.isEtf ?? false;
  const tick = limit && limit === selection?.entry && selection.tickSize > 0
    ? selection.tickSize : krxTickKrw(limit, isEtf);
  const notional = price * quantity;
  const stop = selection?.stop ?? 0;
  const target = selection?.target ?? 0;
  const stretch = selection?.stretch ?? 0;
  const risk = stop > 0 && price > stop ? price - stop : 0;
  const lossPct = risk && price ? risk / price * 100 : 0;
  const ratio = risk && target > price ? (target - price) / risk : 0;
  const reward = (level: number) => level > price && price > 0 && quantity > 0 ? `+${won((level - price) * quantity)}` : "—";
  const isBuy = side === "BUY";
  const capOk = risk > 0 && lossPct <= 3 && ratio >= 1.8;
  const limitAboveCap = isBuy && kind === "LIMIT" && !!selection && selection.entry > 0 && limit > selection.entry;
  const chasing = isBuy && !!selection && selection.entry > 0 && lastPrice > selection.entry;
  const needsDownsideAck = isBuy && !!selection && (price > selection.entry || lastPrice < stop || !capOk);
  const highValue = notional >= HIGH_VALUE_KRW;
  const draftKey = JSON.stringify([selection?.ticker, selection?.entry, selection?.buyBlock, side, kind, price, quantity, stop, target, stretch, lastPrice]);
  const orderKey = JSON.stringify([selection?.ticker, side, kind, kind === "LIMIT" ? price : null, quantity]);
  const capacityOk = isBuy ? cash == null || notional <= Number(cash) : sellable == null || quantity <= Number(sellable);
  const canSubmit = live && !!selection && !pending && !refreshing && quantity > 0 && price > 0 &&
    (kind === "MARKET" || limit % tick === 0) && Number.isSafeInteger(notional) && notional <= MAX_ORDER_KRW &&
    capacityOk && (!isBuy || (!selection.buyBlock && capOk && !limitAboveCap)) &&
    (!needsDownsideAck || downsideAck === draftKey) && (!highValue || highValueAck === draftKey) &&
    confirmed === draftKey && !session.uncertain.has(orderKey);
  const page = pageWindow(orders.length, 1, orderPage);
  const sessionOrder = orders[page.rangeStart - 1];

  function reviseDraft(): void {
    setConfirmed(undefined);
    setDownsideAck(undefined);
    setHighValueAck(undefined);
    setMessage("");
  }

  async function refreshCapacity(): Promise<void> {
    if (!actions || !live || !selection || refreshing || session.pending) return;
    setRefreshing(true);
    setCapacity({});
    reviseDraft();
    if (actions.transport === "tauri") {
      try {
        const data = await actions.getTossOrderReadiness(selection.ticker);
        setCapacity({
          cash: data.cash_buying_power, sellable: data.sellable_quantity,
          unavailable: !data.enabled || !data.account_bound || !data.has_trading_scope,
        });
        if (!data.enabled) setMessage("계좌 연결 상태를 다시 확인하세요.");
      } catch {
        setMessage("계좌 정보를 확인하지 못했습니다.");
      } finally {
        setRefreshing(false);
      }
      return;
    }
    const [buy, sell] = await Promise.allSettled([actions.getBuyingPower(), actions.getSellableQuantity(selection.ticker)]);
    setCapacity({
      cash: buy.status === "fulfilled" ? buy.value : undefined,
      sellable: sell.status === "fulfilled" ? sell.value : undefined,
    });
    if (buy.status === "rejected" || sell.status === "rejected") setMessage("일부 계좌 정보를 확인하지 못했습니다.");
    setRefreshing(false);
  }

  async function handleManualConfirmClick(): Promise<void> {
    if (!actions || !selection || !canSubmit || session.pending) return;
    session.pending = true;
    setPending(true);
    setConfirmed(undefined);
    setMessage("");
    try {
      const confirmation: ManualOrderConfirmation = {
        user_confirmed: true, confirmed_at_ms: Date.now(), client_order_id: globalThis.crypto.randomUUID(),
      };
      const receipt = await actions.submitManualOrder({
        ...confirmation,
        symbol: selection.ticker,
        side,
        order_type: kind,
        time_in_force: "DAY",
        quantity: String(quantity),
        ...(kind === "LIMIT" ? { price: String(limit) } : {}),
        high_value_acknowledged: highValue && highValueAck === draftKey,
        downside_acknowledged: needsDownsideAck && downsideAck === draftKey,
      });
      onOrdersChange((previous) => previous.some((order) => order.order_id === receipt.order_id)
        ? previous : [{ ...receipt, symbol: selection.ticker, side, quantity: String(quantity) }, ...previous]);
      setOrderPage(1);
      reviseDraft();
      setMessage("주문 접수 응답을 받았습니다.");
    } catch (error) {
      if (isUncertain(error)) session.uncertain.add(orderKey);
      else setMessage(`주문 거부 · ${String(error)}`);
    } finally {
      session.pending = false;
      setPending(false);
    }
  }

  async function handleCancelClick(order: SessionOrder): Promise<void> {
    const key = `cancel:${order.order_id}`;
    if (!actions || !live || order.cancelled || session.pending || session.uncertain.has(key)) return;
    session.pending = true;
    setPending(true);
    setMessage("");
    try {
      await actions.cancelManualOrder(order.order_id, {
        user_confirmed: true, confirmed_at_ms: Date.now(), client_order_id: globalThis.crypto.randomUUID(),
      });
      onOrdersChange((previous) => previous.map((row) => row.order_id === order.order_id ? { ...row, cancelled: true } : row));
      setMessage("취소 접수 응답을 받았습니다.");
    } catch (error) {
      if (isUncertain(error)) session.uncertain.add(key);
      else setMessage(`취소 거부 · ${String(error)}`);
    } finally {
      session.pending = false;
      setPending(false);
    }
  }

  return (
    <section className="manual-desk" aria-label="토스 수동 주문" data-testid="manual-order-window">
      <header className="order-head">
        <span className="order-desk-pill">실전 매매 데스크</span>
        <h3>토스 수동 주문</h3>
        <span className={live ? "order-ready" : "order-guidance"} title={readinessMessage || readiness?.reason}>
          {live ? "LIVE TOSS READY" : "키 미설정 · 수동 가이드 모드"}
        </span>
        <button type="button" className="tb-btn" onClick={refreshCapacity} disabled={!live || !selection || refreshing || pending}>
          {refreshing ? "조회 중" : "계좌 조회"}
        </button>
      </header>
      <div className="order-context">
        <b title={selection?.name}>{selection ? `${selection.name} · ${selection.ticker}` : "종목을 선택하세요"}</b>
        <span>매수 가능 {cash == null ? "—" : won(Number(cash))} · 매도 가능 {sellable == null ? "—" : `${sellable}주`}</span>
      </div>
      <fieldset className="order-inputs" disabled={!selection || pending}>
        <div className="order-row">
          <div role="group" aria-label="매매 방향">
            {(["BUY", "SELL"] as const).map((value) => <button type="button" key={value} data-side={value} aria-pressed={side === value}
              onClick={() => { setSide(value); reviseDraft(); }}>{value === "BUY" ? "매수 BUY" : "매도 SELL"}</button>)}
          </div>
          <div role="group" aria-label="가격 유형">
            {(["LIMIT", "MARKET"] as const).map((value) => <button type="button" key={value} aria-pressed={kind === value}
              onClick={() => { setKind(value); reviseDraft(); }}>{value === "LIMIT" ? "지정가 LIMIT" : "시장가 MARKET"}</button>)}
          </div>
        </div>
        <div className="order-row order-amounts">
          <div className="price-stepper">
            <label htmlFor="desk-price">호가</label>
            <button type="button" aria-label="호가 한 틱 내리기" disabled={kind === "MARKET" || limit <= 1}
              onClick={() => { setPrice(String(stepPrice(limit, -1, isEtf))); reviseDraft(); }}>−</button>
            <input id="desk-price" inputMode="numeric" value={kind === "MARKET" ? lastPrice || "" : priceInput}
              disabled={kind === "MARKET"} onChange={(event) => { setPrice(event.target.value); reviseDraft(); }} />
            <button type="button" aria-label="호가 한 틱 올리기" disabled={kind === "MARKET"}
              onClick={() => { setPrice(String(stepPrice(limit, 1, isEtf))); reviseDraft(); }}>+</button>
            <span title="KRX 호가 단위">{kind === "MARKET" ? "시세 추정" : won(tick)}</span>
          </div>
          <label>주식 수 <input inputMode="numeric" value={quantityInput}
            onChange={(event) => { setQuantity(event.target.value); reviseDraft(); }} /></label>
        </div>
        <div className="order-presets" aria-label="수량 선택">
          {[
            { label: "1주", value: 1 },
            { label: "손실10만 권장", value: selection?.suggestedQuantity ?? 0, recommended: true },
            { label: "50만", value: price ? Math.floor(500_000 / price) : 0 },
            { label: "100만", value: price ? Math.floor(1_000_000 / price) : 0 },
          ].map(({ label, value, recommended }) => <button key={label} type="button" disabled={!value}
            className={recommended ? "order-recommended" : undefined}
            aria-label={recommended ? label : undefined}
            onClick={() => { setQuantity(String(value)); reviseDraft(); }}>
            {label}{recommended && value > 0 ? ` (${value.toLocaleString("ko-KR")}주)` : ""}
          </button>)}
        </div>
      </fieldset>
      <section className="order-shield" aria-label="돈 안 잃는 3대 방어선">
        <h4>돈 안 잃는 3대 방어선</h4>
        <div className="order-defense">
          <span>안전매수가 이하 지정가 · 상한 {selection?.entry ? won(selection.entry) : "—"}</span>
          <strong className="order-notional">예상 주문금액 {price && quantity ? won(notional) : "—"}</strong>
          {chasing && !limitAboveCap && <b className="signal-risk">현재가 상한 초과 · 추격금지</b>}
        </div>
        <div className="order-defense">
          <span>칼손절 생명선 (-3.0% 이내)</span>
          <strong className={risk ? "order-max-loss signal-risk" : "order-max-loss"}>
            손절가 {stop ? won(stop) : "—"} · 최대 예상 손실 {risk && quantity ? `-${won(risk * quantity)} (-${lossPct.toFixed(2)}%)` : "—"}
          </strong>
          <small>손절가 체결 가정 · 비용 제외</small>
        </div>
        <div className="order-defense">
          <span>목표수익 &amp; 손익비 (R:R ≥ 1.80x)</span>
          <strong className={ratio ? "signal-good" : undefined}>
            1차 {reward(target)} · 2차 {reward(stretch)} · 손익비 R:R {ratio ? `${ratio.toFixed(2)}x` : "—"}
          </strong>
        </div>
      </section>
      <div className="order-validation" role="status">
        {message || (session.uncertain.has(orderKey) && "접수 응답 미확인 · 토스 앱/WTS에서 주문 상태를 확인하세요.") ||
          (limitAboveCap && <strong className="signal-risk">호가가 안전매수가를 초과했습니다 · 매수 차단</strong>) ||
          (isBuy && selection?.buyBlock && <strong className="signal-risk">{selection.buyBlock}</strong>) ||
          (kind === "LIMIT" && limit % tick !== 0 && "KRX 호가 단위를 확인하세요.") ||
          (!capacityOk && "계좌의 가용 한도를 초과했습니다.") || (notional > MAX_ORDER_KRW && "30억 원 한도를 초과했습니다.") ||
          (isBuy && selection && !capOk && "매수 기준 · 손실 3% 이하 / R:R 1.80x 이상")}
      </div>
      <div className="order-confirm">
        <label><input type="checkbox" checked={confirmed === draftKey} disabled={!live || !selection || pending || refreshing}
          onChange={(event) => setConfirmed(event.target.checked ? draftKey : undefined)} />
          위 종목·호가·최대손실({risk ? `-${lossPct.toFixed(2)}%` : "미확인"})을 직접 확인했습니다
        </label>
        {needsDownsideAck && <label><input type="checkbox" checked={downsideAck === draftKey} disabled={!live || pending}
          onChange={(event) => { setDownsideAck(event.target.checked ? draftKey : undefined); setConfirmed(undefined); }} />하방 경고 확인</label>}
        {highValue && <label><input type="checkbox" checked={highValueAck === draftKey} disabled={!live || pending}
          onChange={(event) => { setHighValueAck(event.target.checked ? draftKey : undefined); setConfirmed(undefined); }} />1억 원 이상 확인</label>}
        <button type="button" className="order-submit" disabled={!canSubmit} onClick={handleManualConfirmClick}>
          {pending ? "응답 대기" : `토스 ${isBuy ? "매수" : "매도"} 주문 확정`}
        </button>
      </div>
      {sessionOrder && <div className="order-session">
        <span title={sessionOrder.order_id}>{sessionOrder.symbol} {sessionOrder.side} {sessionOrder.quantity}주 · {
          sessionOrder.cancelled ? "취소 접수" : session.uncertain.has(`cancel:${sessionOrder.order_id}`) ? "취소 응답 미확인" : "접수"
        }</span>
        {!sessionOrder.cancelled && <button type="button" className="tb-btn"
          disabled={!live || pending || session.uncertain.has(`cancel:${sessionOrder.order_id}`)}
          onClick={() => handleCancelClick(sessionOrder)}>취소</button>}
        {orders.length > 1 && <CompactPager {...page} label="세션 접수 주문" onPage={setOrderPage} />}
      </div>}
      <p className="order-notice">사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.</p>
    </section>
  );
}
