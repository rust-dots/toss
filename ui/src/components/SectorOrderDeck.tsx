import { useEffect, useState, type ReactNode } from "react";
import type { DeskSellAlertItem, HoldingPlaybook, PromisingSectorDeskReport, RecommendedPickView, SectorStockDeskItem, SessionOrder, TossOrderReadiness } from "../api/types";
import { WINDOWS } from "../data/cells";
import { ManualOrderWindow, krxTickKrw, type OrderActions, type OrderSelection, type OrderSessionLedger } from "./ManualOrderWindow";
import { CompactPager, formatSignedPct, pageWindow, PriceRangeGauge } from "./VizWidgets";

const SECTORS = WINDOWS.filter(({ windowId }) => windowId !== "C10");
const TIER_LABEL = {
  PRIME_VALUE_VOLUME: "매수 적격 PRIME",
  SECTOR_LEADER: "섹터 주도",
  WAIT_PULLBACK: "추격금지 · 눌림 대기",
  MINE_BLOCKED: "절대 매수 금지 · 지뢰",
};
const TIER_RANK = { PRIME_VALUE_VOLUME: 0, SECTOR_LEADER: 1, WAIT_PULLBACK: 2, MINE_BLOCKED: 3 };
const URGENCY_RANK: Record<string, number> = { CRITICAL: 0, HIGH: 1, MEDIUM: 2, LOW: 3 };
const priceText = (price: number) => price > 0 ? `${price.toLocaleString("ko-KR")}원` : "—";

interface SectorOrderDeckProps {
  desk?: PromisingSectorDeskReport;
  selectedSectorId?: string;
  onSelectSector?: (sector: string) => void;
  status?: string;
  offline: boolean;
  actions?: OrderActions;
  orders: SessionOrder[];
  ledger?: OrderSessionLedger;
  onOrdersChange: (update: (previous: SessionOrder[]) => SessionOrder[]) => void;
  playbooks: HoldingPlaybook[];
  renderPicks: (select: (pick: RecommendedPickView) => void) => ReactNode;
}

function toSelection(desk: PromisingSectorDeskReport | undefined, stock: SectorStockDeskItem): OrderSelection {
  const plan = stock.downside_shield;
  const buyBlocked = stock.highlight_tier === "MINE_BLOCKED" || plan?.entry_blocked;
  return {
    ticker: stock.ticker, name: stock.name_ko, side: "BUY", isEtf: stock.is_etf,
    entry: plan?.safe_entry_price_krw ?? 0, stop: plan?.stop_loss_price_krw ?? 0,
    lastPrice: stock.last_price, target: plan?.target_price_krw ?? 0, stretch: plan?.secondary_target_price_krw ?? 0,
    tickSize: plan?.tick_size_krw ?? 0, suggestedQuantity: plan?.suggested_qty_for_100k_risk ?? 0,
    buyBlock: buyBlocked ? stock.mine_block_reason_ko || "DART 지뢰 · 신규 매수 차단"
      : !desk?.entry_allowed ? desk?.entry_block_reason_ko || "신규 진입 제한" : undefined,
  };
}

function CandidateCard({ stock, active, onSelect }: {
  stock: SectorStockDeskItem;
  active: boolean;
  onSelect: () => void;
}): JSX.Element {
  const plan = stock.downside_shield;
  const tierTitle = stock.highlight_tier === "PRIME_VALUE_VOLUME"
    ? `거래량+저평가 PRIME · ${stock.highlight_reason_ko}`
    : stock.mine_block_reason_ko || stock.highlight_reason_ko;
  return (
    <article className={`sector-candidate tier-${stock.highlight_tier}${active ? " selected" : ""}`}
      data-testid={`sector-candidate-${stock.ticker}`}>
      <div className="candidate-head">
        <button type="button" aria-pressed={active} onClick={onSelect} title={stock.name_ko}>
          <b>{stock.name_ko}</b> <span>{stock.ticker}</span>
        </button>
        <span className="tier-pill" title={tierTitle}>{TIER_LABEL[stock.highlight_tier]}</span>
        <span className="candidate-volume">거래량 {stock.volume_ratio_20d > 0 ? `${stock.volume_ratio_20d.toFixed(1)}배` : "—"}</span>
      </div>
      <div className="candidate-metrics">
        <span>52주 고점 대비 {stock.fifty_two_week_high > 0 ? formatSignedPct(-stock.fifty_two_week_discount_pct) : "—"}</span>
        <span>SMA20 {stock.sma_20 > 0 ? formatSignedPct(stock.sma20_gap_pct) : "—"}</span>
        <PriceRangeGauge compact stop={plan?.stop_loss_price_krw ?? null} entry={plan?.safe_entry_price_krw ?? null}
          current={stock.last_price} target={plan?.target_price_krw ?? null} stretch={plan?.secondary_target_price_krw} />
      </div>
      <div className="shield-capsule" title={plan?.shield_strategy_ko}>
        <span>안전매수가 <b>{priceText(plan?.safe_entry_price_krw ?? 0)}</b></span>
        <span className={plan ? "signal-risk" : undefined}>칼손절 <b>{plan ? `-${plan.max_loss_pct.toFixed(2)}%` : "—"}</b></span>
        <span><span className={plan ? "signal-good" : undefined}>목표가 <b>{priceText(plan?.target_price_krw ?? 0)}</b></span> · R:R {plan ? `${plan.risk_reward_ratio.toFixed(2)}x` : "—"}</span>
      </div>
    </article>
  );
}

type DeskSelection = { ticker: string; alert?: DeskSellAlertItem; pick?: RecommendedPickView } | undefined;

function SectorWorkspace({ desk, sector, status, offline, actions, orders, ledger, onOrdersChange, playbooks, renderPicks }: SectorOrderDeckProps & { sector: string }): JSX.Element {
  const [pageNumber, setPage] = useState(1);
  const [sellPageNumber, setSellPage] = useState(1);
  const [chosen, setChosen] = useState<DeskSelection>();
  const stocks = (desk?.active_sector_id === sector ? [...desk.active_sector_stocks] : [])
    .sort((a, b) => TIER_RANK[a.highlight_tier] - TIER_RANK[b.highlight_tier] ||
      b.value_volume_score - a.value_volume_score);
  const alerts = [...(desk?.sell_desk_alerts ?? [])]
    .sort((a, b) => (URGENCY_RANK[a.urgency] ?? 4) - (URGENCY_RANK[b.urgency] ?? 4));
  const page = pageWindow(stocks.length, 3, pageNumber);
  const sellPage = pageWindow(alerts.length, 2, sellPageNumber);
  const candidates = [...stocks, ...(desk?.prime_value_volume_picks ?? [])];
  const stock = chosen ? candidates.find((row) => row.ticker === chosen.ticker) : stocks[0];
  let selection = stock ? toSelection(desk, stock) : null;
  if (!selection && chosen?.pick) {
    const pick = chosen.pick;
    selection = {
      ticker: pick.ticker, name: pick.name_ko, side: "BUY", isEtf: false,
      entry: Math.round(pick.ref_entry ?? 0), stop: pick.ref_stop ?? 0,
      lastPrice: 0, target: pick.ref_target ?? 0, stretch: 0, tickSize: 0, suggestedQuantity: 0,
      buyBlock: "신규 매수 전 해당 섹터에서 하방방어 계획을 확인하세요.",
    };
  }
  if (chosen?.alert) {
    const alert = alerts.find((row) => row.ticker === chosen.ticker) ?? chosen.alert;
    const held = playbooks.find((row) => row.ticker === chosen.ticker);
    const lastPrice = selection?.lastPrice || held?.current_price_ref || 0;
    const isEtf = selection?.isEtf ?? false;
    const tick = krxTickKrw(lastPrice, isEtf);
    selection = {
      ticker: alert.ticker, name: alert.name_ko, side: "SELL", isEtf,
      entry: Math.floor(lastPrice / tick) * tick, tickSize: tick,
      lastPrice, stop: alert.stop_loss_ref ?? selection?.stop ?? 0,
      target: alert.take_profit_1_ref ?? selection?.target ?? 0, stretch: held?.take_profit_2_ref ?? selection?.stretch ?? 0,
      suggestedQuantity: 1, buyBlock: selection?.buyBlock ?? "섹터 후보에서 매수 근거를 확인하세요.",
    };
  }
  const symbol = selection?.ticker;
  const checkAccountWithoutSymbol = !symbol && orders.length > 0;
  const [readinessResult, setReadinessResult] = useState<{ symbol?: string; data?: TossOrderReadiness; error?: string }>();
  useEffect(() => {
    if (!actions || offline || (!symbol && !checkAccountWithoutSymbol)) return;
    let current = true;
    void actions.getTossOrderReadiness(symbol).then((data) => {
      if (current) setReadinessResult({ symbol, data });
    }).catch((error) => {
      if (current) setReadinessResult({ symbol, error: String(error) });
    });
    return () => { current = false; };
  }, [actions, offline, symbol, checkAccountWithoutSymbol]);
  const readiness = readinessResult?.symbol === symbol ? readinessResult : undefined;

  function selectPick(pick: RecommendedPickView): void {
    const index = stocks.findIndex((row) => row.ticker === pick.ticker);
    if (index >= 0) setPage(Math.floor(index / 3) + 1);
    setChosen({ ticker: pick.ticker, pick });
  }

  return (
    <div className="sector-workspace">
        <section className="sector-candidates" aria-label="유망 섹터 종목">
          {renderPicks(selectPick)}
          <div className="sector-list-head">
            <h3>{sector} 유망 섹터 종목</h3>
            {stocks.length > 3 && <CompactPager {...page} label="섹터 종목" onPage={setPage} />}
          </div>
          <div className="sector-candidate-list">
            {stocks.length ? stocks.slice(page.rangeStart - 1, page.rangeEnd).map((row) =>
              <CandidateCard key={row.ticker} stock={row} active={selection?.ticker === row.ticker && selection.side === "BUY"}
                onSelect={() => setChosen({ ticker: row.ticker })} />)
              : <p className="empty-hint" aria-live="polite">{status || "선별 종목 없음"}</p>}
          </div>
          <div className="sell-alert-strip" aria-label="보유 매도 알림">
            <b>보유 매도 알림</b>
            {alerts.length ? alerts.slice(sellPage.rangeStart - 1, sellPage.rangeEnd).map((alert) => (
              <button className="tb-btn sell-alert" key={alert.ticker} type="button"
                aria-pressed={chosen?.alert?.ticker === alert.ticker} title={alert.reason_ko}
                onClick={() => setChosen({ ticker: alert.ticker, alert })}>
                {alert.urgency} · {alert.name_ko}
              </button>
            )) : <span>알림 없음</span>}
            {alerts.length > 2 && <CompactPager {...sellPage} label="보유 매도 알림" onPage={setSellPage} />}
          </div>
        </section>
        <ManualOrderWindow key={`${symbol ?? "none"}:${selection?.side}:${offline}`} selection={selection}
          actions={actions} offline={offline} readiness={readiness?.data} readinessMessage={readiness?.error}
          orders={orders} ledger={ledger} onOrdersChange={onOrdersChange} />
    </div>
  );
}

export function SectorOrderDeck(props: SectorOrderDeckProps): JSX.Element {
  const { desk, selectedSectorId, onSelectSector } = props;
  const sector = selectedSectorId ?? desk?.active_sector_id ?? "C01";
  const top = desk?.sectors.find((row) => row.sector_id === desk.top_sector_id);
  return (
    <section className="sector-deck" data-testid="sector-order-deck" aria-label="중앙 유망 섹터">
      <header className="sector-banner">
        <div className="sector-rank">
          <b className={top?.sector_id === sector ? "sector-rank-active" : undefined}>#1 오늘 전망 섹터</b>
          <strong>{top ? `${top.sector_id} ${top.sector_name_ko}` : "집계 대기"}</strong>
          {top && <span className="sector-score">{top.prospect_score.toFixed(1)}점</span>}
          {top?.thesis_ko && <span className="sector-thesis" title={top.thesis_ko}>{top.thesis_ko}</span>}
        </div>
        <nav className="sector-switcher" aria-label="섹터 선택">
          {SECTORS.map(({ windowId, titleKo }) => {
            const summary = desk?.sectors.find((row) => row.sector_id === windowId);
            return (
              <button type="button" key={windowId} data-sector-chip={windowId} aria-pressed={sector === windowId}
                title={`${windowId} ${summary?.sector_name_ko ?? titleKo}`} onClick={() => onSelectSector?.(windowId)}>
                <b>{windowId}</b>
                <span>열기 {summary ? `${Math.round(summary.heat_component * 100)}%` : "—"}</span>
                <span className={summary && summary.prime_value_volume_count > 0 ? "signal-good" : undefined}>
                  PRIME {summary?.prime_value_volume_count ?? "—"}
                </span>
              </button>
            );
          })}
        </nav>
      </header>
      <SectorWorkspace key={sector} {...props} sector={sector} />
    </section>
  );
}
