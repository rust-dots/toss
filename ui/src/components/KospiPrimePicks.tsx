import { useState } from "react";
import { HubDetails } from "./HubTabs";
import { PriceRangeGauge } from "./VizWidgets";
import type { RecommendedPickView, SectorStockDeskItem } from "../api/types";

export interface KospiPrimePick {
  stock: SectorStockDeskItem;
  recommendation?: RecommendedPickView;
  evidence: Array<{ cellId: string; sources: string[]; asOf: string | null }>;
}

const won = (price: number) => price.toLocaleString("ko-KR") + "원";

export function KospiPrimePicks({ picks, selectedTicker, traceTicker, emptyReason, pickMode, regularSessionOpen, onSelect, onTrace, onEvidence }: {
  picks: readonly KospiPrimePick[];
  selectedTicker?: string;
  traceTicker?: string | null;
  emptyReason: string;
  pickMode: "actionable" | "reference" | "blocked";
  regularSessionOpen?: boolean;
  onSelect: (ticker: string) => void;
  onTrace: (ticker: string) => void;
  onEvidence: (cellId: string) => void;
}): JSX.Element {
  const [detailTicker, setDetailTicker] = useState<string>();
  const detail = picks.find(({ stock }) => stock.ticker === detailTicker);
  const detailPlan = detail?.stock.downside_shield;
  const asOf = picks.flatMap((pick) => pick.evidence.map((e) => e.asOf)).filter((s): s is string => !!s && Number.isFinite(Date.parse(s)))
    .sort((a,b) => Date.parse(b) - Date.parse(a))[0];
  return <div className="zone3-picks" data-testid="zone3-picks">
    <section className="kospi-prime-picks" data-testid="kospi-prime-picks" data-flow-mask="text" data-pick-mode={pickMode} aria-label="KOSPI 대형주 후보">
      <h2 title={pickMode === "reference" ? "참고 · 당일 신규 진입 추천 잠금" : "참고 가이드 · 토스 주문은 직접 확인 · 손절가 체결 가정 · 비용 제외"}>KOSPI 대형주 후보 <small>{pickMode === "reference" ?
        regularSessionOpen ? "신규 진입 잠금 · 참고" : "장외 참고" : ""} · {Math.min(picks.length, 2)}종목{pickMode === "reference" && <> · {asOf ?
          new Date(asOf).toLocaleTimeString("ko-KR", { timeZone: "Asia/Seoul", hour: "2-digit", minute: "2-digit", hour12: false }) + " KST" : "관측시각 미확인"}</>}</small></h2>
      {picks.length === 0 && <p className="empty-hint" data-testid="kospi-prime-picks-empty">{emptyReason}</p>}
      {picks.slice(0, 2).map(({ stock, recommendation, evidence }) => {
        const { ticker, name_ko: name, downside_shield: plan } = stock;
        if (!plan) return null;
        const { quality_grade: grade, quality_score: score } = recommendation ?? {};
        const thesis = stock.highlight_reason_ko || recommendation?.reasoning_ko;
        return <article className="prime-pick" data-testid={`pick-${ticker}`} key={ticker} data-selected={selectedTicker === ticker}>
          <header>
            <button type="button" className="prime-pick-name" data-testid={`prime-pick-select-${ticker}`}
              aria-pressed={selectedTicker === ticker} onClick={() => pickMode === "actionable" ? onSelect(ticker) : setDetailTicker(ticker)} title={`${name} ${ticker}`}>
              <strong>{name}</strong> <span>{ticker}</span>
            </button>
            {(grade === "A" || grade === "B") && score !== undefined &&
              <span className="quality-badge" data-testid={`quality-badge-${ticker}`}>품질 {grade} {Math.round(score)}점{recommendation?.independent_sources_u != null ? ` · U${recommendation.independent_sources_u}` : ""}
                {recommendation?.cross_window_k != null ? ` · K${recommendation.cross_window_k}` : ""}
                {recommendation?.official_source_backed ? " · 공식근거" : ""}</span>}
          </header>
          {thesis && <p className="prime-thesis" title={thesis}>{thesis}</p>}
          <div className="prime-prices">
            <span>진입 상한 <b>{won(plan.safe_entry_price_krw)}</b></span>
            <span className="signal-risk">손절 <b>{won(plan.stop_loss_price_krw)} · -{plan.max_loss_pct.toFixed(2)}%</b></span>
            <span>목표 <b>{won(plan.target_price_krw)}</b></span>
            <span>손익비 <b>{plan.risk_reward_ratio.toFixed(2)}x</b></span>
          </div>
          <div className="prime-evidence">
            <button type="button" className="tb-btn" onClick={() => setDetailTicker(ticker)} aria-label={name + " 후보 근거"}>
              근거 {evidence.length}</button>
            <button type="button" className="tb-btn" data-testid={`trace-toggle-${ticker}`}
              aria-pressed={traceTicker === ticker} onClick={() => onTrace(ticker)}>TRACE FLOW</button>
          </div>
        </article>;
      })}
    </section>
    {detail && detailPlan && <HubDetails title={detail.stock.name_ko + " · 후보 근거"} onClose={() => setDetailTicker(undefined)}>
      <p>{detail.stock.highlight_reason_ko || detail.recommendation?.reasoning_ko}</p>
      <PriceRangeGauge entry={detailPlan.safe_entry_price_krw} stop={detailPlan.stop_loss_price_krw}
        target={detailPlan.target_price_krw} current={detail.stock.last_price} compact />
      {detail.evidence.map(({ cellId, sources, asOf: observed }) => <p key={cellId}>
        <button type="button" className="tb-btn" onClick={() => onEvidence(cellId)}>{cellId} 원천 근거</button>
        {" "}{[...sources, observed].filter(Boolean).join(" · ")}
      </p>)}
      <p>{pickMode === "reference" ? "참고 · 당일 신규 진입 추천 잠금" : "참고 가이드 · 토스 주문은 직접 확인"} · 손절가 체결 가정 · 비용 제외</p>
    </HubDetails>}
  </div>;
}
