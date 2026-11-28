import { useEffect, useState } from "react";
import type { AccountStatus, HoldingPlaybook, SessionOrder, TossOrderReadiness } from "../api/types";
import { KospiPrimePicks, type KospiPrimePick } from "./KospiPrimePicks";
import { ManualOrderWindow, krxTickKrw, type OrderActions, type OrderSelection, type OrderSessionLedger } from "./ManualOrderWindow";

export interface DirectOrderTarget {
  ticker: string;
  name: string;
  lastPrice: number;
  entry: number;
  stop: number;
  target: number;
  side: "BUY" | "SELL";
  buyBlock?: string;
}

interface DecisionDeskProps {
  picks: readonly KospiPrimePick[];
  chosenTicker?: string;
  direct?: DirectOrderTarget;
  onChooseTicker: (ticker: string) => void;
  emptyReason: string;
  pickMode: "actionable" | "reference" | "blocked";
  keysConfigured?: boolean;
  needsSetup?: boolean;
  accountBusy?: boolean;
  ipBlocked?: boolean;
  onRecheckToss?: () => void;
  traceTicker: string | null;
  sellReview: { ticker: string; request: number } | null;
  playbooks: HoldingPlaybook[];
  dartReady: boolean;
  regularSessionOpen?: boolean;
  accountStatus: AccountStatus;
  accountRevision: number;
  actions: OrderActions;
  offline: boolean;
  orders: SessionOrder[];
  ledger: OrderSessionLedger;
  onOrdersChange: (update: (previous: SessionOrder[]) => SessionOrder[]) => void;
  onTrace: (ticker: string) => void;
  onEvidence: (cellId: string) => void;
  onOpenTossConnect: () => void;
}

export function DecisionDesk({
  picks, chosenTicker, direct, onChooseTicker, emptyReason, pickMode, traceTicker, sellReview, playbooks, dartReady, regularSessionOpen,
  keysConfigured, needsSetup, accountBusy, ipBlocked, onRecheckToss,
  accountStatus, accountRevision, actions, offline, orders, ledger, onOrdersChange, onTrace, onEvidence, onOpenTossConnect,
}: DecisionDeskProps): JSX.Element {
  const [refresh, setRefresh] = useState(0);
  const [readinessResult, setReadinessResult] = useState<{ key: string; data?: TossOrderReadiness; error?: string }>();
  const [quote, setQuote] = useState<{ symbol: string; bids: { price: string; volume: string }[]; asks: { price: string; volume: string }[]; notice: string }>();

  const held = sellReview
    ? playbooks.find((row) => row.ticker === sellReview.ticker && row.kind === "HOLDING")
    : undefined;
  const matched = picks.find(({ stock }) => stock.ticker === chosenTicker);
  const pick = matched ?? (pickMode === "actionable" ? picks[0] : undefined);
  const named = !held && direct && direct.ticker === chosenTicker ? direct : undefined;
  const symbol = held?.ticker ?? pick?.stock.ticker ?? named?.ticker;
  const shouldRead = !offline && !["unconfigured", "checking", "error", "offline"].includes(accountStatus) && (symbol !== undefined || orders.length > 0);
  const key = JSON.stringify([symbol, accountRevision, refresh, shouldRead]);
  useEffect(() => {
    if (!shouldRead) return;
    let current = true;
    void actions.getTossOrderReadiness(symbol).then((data) => {
      if (current) setReadinessResult({ key, data });
    }).catch(() => {
      if (current) setReadinessResult({ key, error: "계좌 정보를 확인하지 못했습니다." });
    });
    return () => { current = false; };
  }, [actions, key, shouldRead, symbol]);
  useEffect(() => {
    if (!symbol || !shouldRead || !actions.getTossQuoteBoard) {
      setQuote(undefined);
      return;
    }
    let current = true;
    const load = () => {
      void actions.getTossQuoteBoard!(symbol).then((data) => {
        if (current) setQuote({ symbol, ...data });
      }).catch(() => {
        if (current) setQuote({ symbol, bids: [], asks: [], notice: "토스 호가를 지금 가져오지 못했습니다." });
      });
    };
    load();
    const timer = window.setInterval(load, 3000);
    return () => { current = false; window.clearInterval(timer); };
  }, [actions, shouldRead, symbol]);
  const readiness = readinessResult?.key === key ? readinessResult : undefined;
  const sessionOpen = regularSessionOpen === false || readiness?.data?.regular_session_open === false
    ? false : readiness?.data?.regular_session_open ?? regularSessionOpen;

  const boardMode = pickMode === "actionable" && sessionOpen === false ? "reference" : pickMode;
  const stock = held ? undefined : pick?.stock;
  const plan = stock?.downside_shield;

  let selection: OrderSelection | null = null;
  if (held) {
    const lastPrice = held.current_price_ref ?? 0;
    const tickSize = krxTickKrw(lastPrice, false);
    selection = {
      ticker: held.ticker, name: held.name_ko, side: "SELL", lastPrice, tickSize, isEtf: false,
      entry: Math.floor(lastPrice / tickSize) * tickSize, stop: held.stop_loss_ref ?? 0,
      target: held.take_profit_1_ref ?? 0, stretch: held.take_profit_2_ref ?? 0, suggestedQuantity: 1,
      buyBlock: "매수하려면 KOSPI 후보에서 별도로 선택하세요.",
    };
  } else if (stock && plan) {
    selection = {
      ticker: stock.ticker, name: stock.name_ko, side: "BUY", lastPrice: stock.last_price,
      entry: plan.safe_entry_price_krw, stop: plan.stop_loss_price_krw, target: plan.target_price_krw,
      stretch: plan.secondary_target_price_krw, tickSize: plan.tick_size_krw, isEtf: false,
      suggestedQuantity: plan.suggested_qty_for_100k_risk,
      buyBlock: pickMode === "blocked"
        ? "이 종목은 지금 사지 않습니다."
        : !dartReady ? "DART 공시 신선도 확인 중 · 신규 매수 차단" : undefined,
    };
  } else if (named) {
    const lastPrice = named.lastPrice;
    const tickSize = krxTickKrw(lastPrice || named.entry, false);
    selection = {
      ticker: named.ticker, name: named.name, side: named.side, lastPrice, tickSize, isEtf: false,
      entry: named.entry || lastPrice, stop: named.stop, target: named.target, stretch: named.target,
      suggestedQuantity: 1,
      buyBlock: named.buyBlock
        ?? (pickMode === "blocked" ? "이 종목은 지금 사지 않습니다."
        : !dartReady ? "DART 공시 신선도 확인 중 · 신규 매수 차단"
        : named.side === "BUY" && (named.stop <= 0 || named.target <= 0) ? "하방 계획이 없어 매수는 잠깁니다. 호가는 볼 수 있습니다." : undefined),
    };
  }
  return (
    <div className="decision-desk" data-testid="decision-desk">
      <KospiPrimePicks picks={picks} selectedTicker={held ? undefined : stock?.ticker}
        traceTicker={traceTicker} pickMode={boardMode} regularSessionOpen={sessionOpen} emptyReason={emptyReason}
        onSelect={onChooseTicker} onTrace={onTrace} onEvidence={onEvidence} />
      <ManualOrderWindow key={JSON.stringify([symbol, selection?.side, offline, accountRevision, held ? sellReview?.request : null])}
        selection={selection} readiness={readiness?.data} readinessMessage={readiness?.error}
        accountStatus={accountStatus} keysConfigured={keysConfigured} needsSetup={needsSetup} accountBusy={accountBusy}
        ipBlocked={ipBlocked} onRecheckToss={onRecheckToss} regularSessionOpen={sessionOpen} offline={offline} actions={actions}
        quoteBoard={quote?.symbol === symbol ? quote : undefined}
        refreshingAccount={shouldRead && !readiness} onRefreshAccount={() => setRefresh((n) => n + 1)}
        onOpenTossConnect={onOpenTossConnect} orders={orders} ledger={ledger} onOrdersChange={onOrdersChange} />
    </div>
  );
}
