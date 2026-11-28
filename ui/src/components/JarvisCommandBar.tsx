/**
 * JARVIS 상단 전술 지휘 리본 — 3열 컴팩트 HUD (100% 읽기 전용, Zero Order Surface).
 */

import type { JarvisCommandBriefing, MarketRegime } from "../api/types";

const REGIME_LABEL: Record<MarketRegime, string> = {
  RISK_ON: "공격 매수",
  CAUTION: "선별 주의",
  RISK_OFF: "방어·현금화",
  NEUTRAL: "중립",
};

export interface JarvisCommandBarProps {
  briefing: JarvisCommandBriefing;
  decisionModel?: JarvisDecisionModel;
  onTrace: (ticker: string) => void;
  onViewPlaybooks: () => void;
  activeTicker?: string | null;
}

export interface JarvisDecisionModel {
  operation: string;
  buy?: { ticker: string; name: string; entry: number; target: number };
  buyReason?: string;
  blocked?: string;
  avoid?: string;
  sell?: string;
}

const won = (price: number) => `${price.toLocaleString("ko-KR")}원`;

export function JarvisCommandBar({
  briefing,
  decisionModel,
  onTrace,
  onViewPlaybooks,
  activeTicker,
}: JarvisCommandBarProps): JSX.Element {
  const regime = Object.hasOwn(REGIME_LABEL, briefing.regime)
    ? (briefing.regime as MarketRegime)
    : "NEUTRAL";
  const ticker = decisionModel?.buy?.ticker ?? briefing.top_buy_ticker;
  const tracing = ticker !== null && ticker === activeTicker;
  const buy = decisionModel?.buy;
  const defense = [
    decisionModel?.blocked && `절대 매수 금지 ${decisionModel.blocked}`,
    decisionModel?.avoid && `추격금지 ${decisionModel.avoid}`,
    decisionModel?.sell && `보유 매도 ${decisionModel.sell}`,
  ].filter(Boolean).join(" · ");

  return (
    <section className="jarvis-hud" aria-label="JARVIS 전술 지휘 HUD" data-jarvis-hud>
      <div className="jarvis-grid">
        <article className="jarvis-card jarvis-world" aria-label="WORLD & REGIME">
          <div className="jarvis-card-head">
            <h2>지금 장세 · 앱 동작 상태</h2>
          </div>
          <div className="jarvis-card-meta">
            <strong>{decisionModel?.operation ?? (briefing.kst_phase.toUpperCase() === "ACTIVE" ? "실시간 감시" : "장 마감 · 익일 준비")}</strong>
            <span className={`regime-badge regime-${regime}`}>{REGIME_LABEL[regime]}</span>
            <span className="jarvis-flash-count">속보 {briefing.active_flash_count}건</span>
          </div>
          <p className="jarvis-line" title={briefing.world_headline_ko}>
            {briefing.world_headline_ko}
          </p>
        </article>

        <article className="jarvis-card jarvis-buy">
          <div className="jarvis-card-head">
            <h2>지금 뭘 사야 하나</h2>
            {(ticker || decisionModel) && (
              <button
                type="button"
                className={`trace-toggle${tracing ? " on" : ""}`}
                aria-pressed={tracing}
                title={ticker ? `${ticker} 근거 셀 역추적` : "추적할 매수 후보 없음"}
                disabled={!ticker}
                onClick={() => { if (ticker) onTrace(ticker); }}
              >
                [TRACE FLOW]
              </button>
            )}
          </div>
          {decisionModel ? (
            <div className={buy ? "jarvis-answer signal-good" : "jarvis-answer signal-risk"}
              title={decisionModel.buyReason ?? briefing.buy_directive_ko}>
              <strong>{buy ? buy.name : "지금 신규 매수 중지 · 관망"}</strong>
              {buy && <span>안전매수가 ≤ {won(buy.entry)} · 목표가 {won(buy.target)}</span>}
              {!buy && decisionModel.buyReason && <span className="jarvis-reason">{decisionModel.buyReason}</span>}
            </div>
          ) : <p className="jarvis-line" title={briefing.buy_directive_ko}>{briefing.buy_directive_ko}</p>}
        </article>

        <article className="jarvis-card jarvis-sell">
          <div className="jarvis-card-head">
            <h2>뭘 안 사고 어떻게 지킬까</h2>
            <button type="button" className="tb-btn" onClick={onViewPlaybooks}>
              [대응책 보기]
            </button>
          </div>
          <p className={`jarvis-line${defense ? " signal-risk" : ""}`} title={defense || briefing.sell_directive_ko}>
            {defense || briefing.sell_directive_ko}
          </p>
          <strong className="jarvis-rules" title="돈 안 잃는 3대 원칙">안전매수가 이하 지정가 · -3% 칼손절 · 손익비 1.8배↑</strong>
        </article>
      </div>

      <div className="jarvis-footer">
        <p className="jarvis-notice" title={briefing.read_only_notice_ko}>
          {briefing.read_only_notice_ko}
        </p>
      </div>
    </section>
  );
}
