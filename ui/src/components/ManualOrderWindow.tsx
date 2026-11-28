import { useRef, useState } from "react";
import type { ApiClient } from "../api/client";
import type { AccountStatus, ManualOrderConfirmation, OrderSide, OrderType, SessionOrder, TossOrderReadiness } from "../api/types";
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
  & Partial<Pick<ApiClient, "transport" | "getTossQuoteBoard">>;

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
  accountStatus?: AccountStatus;
  keysConfigured?: boolean;
  needsSetup?: boolean;
  accountBusy?: boolean;
  ipBlocked?: boolean;
  onRecheckToss?: () => void;
  regularSessionOpen?: boolean;
  refreshingAccount?: boolean;
  onRefreshAccount?: () => void;
  onOpenTossConnect?: () => void;
  actions?: OrderActions;
  quoteBoard?: { bids: { price: string; volume: string }[]; asks: { price: string; volume: string }[]; notice: string };
  offline: boolean;
  orders: SessionOrder[];
  ledger?: OrderSessionLedger;
  onOrdersChange: (update: (previous: SessionOrder[]) => SessionOrder[]) => void;
}

export function ManualOrderWindow({
  selection, readiness, readinessMessage, accountStatus, regularSessionOpen, refreshingAccount,
  onRefreshAccount, onOpenTossConnect, keysConfigured, needsSetup, accountBusy, ipBlocked, onRecheckToss, actions, quoteBoard, offline, orders, ledger, onOrdersChange,
}: ManualOrderWindowProps): JSX.Element {
  const [side, setSide] = useState<OrderSide>(selection?.side ?? "BUY");
  const [kind, setKind] = useState<OrderType>("LIMIT");
  const [priceInput, setPrice] = useState(() => selection?.entry ? String(selection.entry) : "");
  const [quantityInput, setQuantity] = useState(() => String(selection?.suggestedQuantity || 1));
  const [confirmed, setConfirmed] = useState<string>();
  const [downsideAck, setDownsideAck] = useState<string>();
  const [sessionAck, setSessionAck] = useState<string>();
  const [rejection, setRejection] = useState<"mine" | "session">();
  const [highValueAck, setHighValueAck] = useState<string>();
  const [capacity, setCapacity] = useState<{ cash?: string; sellable?: string; unavailable?: boolean }>();
  const [refreshing, setRefreshing] = useState(false);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const [orderPage, setOrderPage] = useState(1);
  const localLedger = useRef<OrderSessionLedger>({ pending: false, uncertain: new Set() });
  const session = ledger ?? localLedger.current;

  const sessionOpen = regularSessionOpen ?? readiness?.regular_session_open;
  const checkingAccount = refreshing || refreshingAccount;
  const live = !!actions && !offline && !["unconfigured", "checking", "error", "offline"].includes(accountStatus ?? "") &&
    readiness?.enabled === true &&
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
  const draftKey = JSON.stringify([selection?.ticker, selection?.entry, selection?.buyBlock, side, kind, price, quantity, stop, target, stretch, lastPrice, cash, sellable, sessionOpen, live]);
  const [previousDraft, setPreviousDraft] = useState(draftKey);
  if (previousDraft !== draftKey) {
    setPreviousDraft(draftKey);
    setConfirmed(undefined);
    setDownsideAck(undefined);
    setHighValueAck(undefined);
    setSessionAck(undefined);
  }
  const orderKey = JSON.stringify([selection?.ticker, side, kind, kind === "LIMIT" ? price : null, quantity]);
  const capacityKnown = isBuy ? cash != null : sellable != null;
  const capacityOk = capacityKnown && (isBuy ? notional <= Number(cash) : quantity <= Number(sellable));
  const sessionAllowed = sessionOpen === true || (sessionOpen === false && sessionAck === draftKey);
  const brokerBlock = rejection === "session" ? "토스 주문 접수 종료 · 접수 상태를 다시 확인하세요."
    : rejection === "mine" && isBuy ? "DART 지뢰 차단 · 이 종목의 매수 주문이 거부되었습니다." : undefined;
  const canSubmit = live && !!selection && !pending && !session.pending && !checkingAccount && !brokerBlock && sessionAllowed && quantity > 0 && price > 0 &&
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
    setSessionAck(undefined);
    setMessage("");
  }

  async function refreshCapacity(): Promise<void> {
    if (!actions || !selection || checkingAccount || session.pending) return;
    reviseDraft();
    if (onRefreshAccount) {
      setRejection(undefined);
      onRefreshAccount();
      return;
    }
    if (!live) return;
    setRefreshing(true);
    setRejection(undefined);
    setCapacity({});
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
      else if (/mine_shield_buy_blocked|mine_blocked/.test(String(error))) setRejection("mine");
      else if (/regular_session_closed/.test(String(error))) setRejection("session");
      else if (/dart_fail_closed/.test(String(error))) setMessage("DART 신선도 확인 필요 · 매수 차단");
      else if (/buying_power|sellable_quantity/.test(String(error))) setMessage("계좌의 가용 한도를 확인하세요.");
      else setMessage("주문이 거부되었습니다. 계좌와 주문 조건을 확인하세요.");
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
      else setMessage("취소가 거부되었습니다. 토스에서 접수 상태를 확인하세요.");
    } finally {
      session.pending = false;
      setPending(false);
    }
  }

  return (
    <section tabIndex={-1} className="manual-desk" aria-label="토스 수동 주문" data-testid="manual-order-window" data-flow-mask="text">
      <header className="order-head">
        <h3>이 종목 주문</h3>
        <span className={live ? "order-ready" : "order-guidance"} title={readinessMessage}>
          {live ? "토스 주문 권한 확인" : ipBlocked ? "허용 IP 확인" : checkingAccount || accountBusy ? "계좌 확인 중" : accountStatus === "error" ? "계좌 조회 실패" : accountStatus === "connected" ? "연결됨 · 권한 대기" : "계좌 연결 확인 필요"}
        </span>
        {(keysConfigured ?? readiness?.keys_configured) === true && <>
          <span className="saved-key-badge" data-testid="toss-keys-auto-linked">API 키 자동연동됨</span>
          <button type="button" data-testid="toss-recheck-inline" onClick={onRecheckToss}
            disabled={offline || pending || accountBusy || !onRecheckToss}>연결 재확인</button>
        </>}
        {onOpenTossConnect && (keysConfigured ?? readiness?.keys_configured) !== true && needsSetup && !live && <button type="button" className="toss-connect-cta" data-testid="toss-connect-cta"
          onClick={onOpenTossConnect} disabled={pending}>토스 API 바로 연결</button>}
        <button type="button" className="tb-btn" onClick={refreshCapacity}
          disabled={offline || !selection || checkingAccount || pending || (!live && !onRefreshAccount)}>
          {checkingAccount ? "조회 중" : "계좌 조회"}
        </button>
      </header>
      <div className="order-context">
        <b title={selection?.name}>{selection ? `${selection.name} · ${selection.ticker}` : "종목을 선택하세요"}</b>
        <span>매수 가능 {cash == null ? "—" : won(Number(cash))} · 매도 가능 {sellable == null ? "—" : `${sellable}주`} · {quoteBoard?.notice ?? (selection ? "호가창은 토스 시세 연결 후 보입니다." : "종목을 고르면 호가가 열립니다.")}</span>
      </div>
      <div className="quote-board" data-testid="quote-board" aria-label="호가창">
        <div>
          <span>매도 호가</span>
          {(quoteBoard?.asks ?? []).slice(0, 3).reverse().map((level) => (
            <button type="button" key={`ask-${level.price}`} className="quote-ask" onClick={() => { setKind("LIMIT"); setPrice(level.price); reviseDraft(); }}>
              <b>{Number(level.price).toLocaleString("ko-KR")}</b><span>{Number(level.volume).toLocaleString("ko-KR")}</span>
            </button>
          ))}
        </div>
        <div>
          <span>매수 호가</span>
          {(quoteBoard?.bids ?? []).slice(0, 3).map((level) => (
            <button type="button" key={`bid-${level.price}`} className="quote-bid" onClick={() => { setKind("LIMIT"); setPrice(level.price); reviseDraft(); }}>
              <b>{Number(level.price).toLocaleString("ko-KR")}</b><span>{Number(level.volume).toLocaleString("ko-KR")}</span>
            </button>
          ))}
        </div>
        <p>{quoteBoard?.notice ?? (selection ? "호가창은 토스 시세 연결 후 보입니다." : "종목을 고르면 호가가 열립니다.")}</p>
      </div>
      <p className="order-market-status" data-testid="order-market-status" data-regular-session-open={sessionOpen}>
        {sessionOpen === true ? "정규장 접수 시간 · 09:00–15:30 KST"
          : sessionOpen === false ? "정규장 외 · 토스 접수 가능 여부 확인" : "주문 가능 세션 미확인"}
      </p>
      <fieldset className="order-inputs" disabled={!selection || pending}>
        <div className="order-row">
          <div role="group" aria-label="매매 방향">
            {(["BUY", "SELL"] as const).map((value) => <button type="button" key={value} data-side={value} aria-pressed={side === value}
              onClick={() => { setSide(value); reviseDraft(); }}>{value === "BUY" ? "매수" : "매도"}</button>)}
          </div>
          <div role="group" aria-label="가격 유형">
            {(["LIMIT", "MARKET"] as const).map((value) => <button type="button" key={value} aria-pressed={kind === value}
              onClick={() => { setKind(value); reviseDraft(); }}>{value === "LIMIT" ? "지정가" : "시장가"}</button>)}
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
      <section className="order-shield" aria-label="주문 금액과 하방 계획">
        <h4>주문 금액과 하방 계획</h4>
        <div className="order-defense">
          <span>안전매수가 이하 지정가 · 상한 {selection?.entry ? won(selection.entry) : "—"}</span>
          <strong className="order-notional">예상 주문금액 {price && quantity ? won(notional) : "—"}</strong>
          {chasing && !limitAboveCap && <b className="signal-risk">현재가 상한 초과 · 추격금지</b>}
        </div>
        <div className="order-defense">
          <span>계획 손실 한도 3.0%</span>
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
      <div className="order-validation" data-testid="order-block-reason" role="status">
        {message || brokerBlock || readinessMessage || (session.uncertain.has(orderKey) && "접수 응답 미확인 · 토스 앱/WTS에서 주문 상태를 확인하세요.") ||
          (limitAboveCap && <strong className="signal-risk">호가가 안전매수가를 초과했습니다 · 매수 차단</strong>) ||
          (isBuy && selection?.buyBlock && <strong className="signal-risk">{selection.buyBlock}</strong>) ||
          (kind === "LIMIT" && limit % tick !== 0 && "KRX 호가 단위를 확인하세요.") ||
          (live && !capacityKnown && "계좌 가용량 미확인 · 계좌 조회가 필요합니다.") ||
          (capacityKnown && !capacityOk && "계좌의 가용 한도를 초과했습니다.") || (notional > MAX_ORDER_KRW && "30억 원 한도를 초과했습니다.") ||
          (isBuy && selection && !capOk && "매수 기준 · 손실 3% 이하 / R:R 1.80x 이상")}
      </div>
      <div className="order-confirm">
        <label><input type="checkbox" checked={confirmed === draftKey} disabled={!live || !selection || pending || checkingAccount || !!brokerBlock}
          onChange={(event) => setConfirmed(event.target.checked ? draftKey : undefined)} />
          위 종목·호가·최대손실({risk ? `-${lossPct.toFixed(2)}%` : "미확인"})을 직접 확인했습니다
        </label>
        {needsDownsideAck && <label><input type="checkbox" checked={downsideAck === draftKey} disabled={!live || pending}
          onChange={(event) => { setDownsideAck(event.target.checked ? draftKey : undefined); setConfirmed(undefined); }} />하방 경고 확인</label>}
        {highValue && <label><input type="checkbox" checked={highValueAck === draftKey} disabled={!live || pending}
          onChange={(event) => { setHighValueAck(event.target.checked ? draftKey : undefined); setConfirmed(undefined); }} />1억 원 이상 확인</label>}
        {sessionOpen === false && <label><input type="checkbox" checked={sessionAck === draftKey} disabled={!live || pending || checkingAccount}
          onChange={(event) => { setSessionAck(event.target.checked ? draftKey : undefined); setConfirmed(undefined); }} />
          정규장 외 토스 접수 가능 여부를 직접 확인했습니다
        </label>}
        <button type="button" className="order-submit" data-testid="manual-order-confirm" disabled={!canSubmit} onClick={handleManualConfirmClick}>
          {pending ? "응답 대기" : `토스 ${isBuy ? "매수" : "매도"} 주문 확정`}
        </button>
      </div>
      {sessionOrder && <div className="order-session" data-testid="manual-order-receipt">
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
