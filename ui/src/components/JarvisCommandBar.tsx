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
  onTrace: (ticker: string) => void;
  onViewPlaybooks: () => void;
  activeTicker?: string | null;
}

export function JarvisCommandBar({
  briefing,
  onTrace,
  onViewPlaybooks,
  activeTicker,
}: JarvisCommandBarProps): JSX.Element {
  const regime = Object.hasOwn(REGIME_LABEL, briefing.regime)
    ? (briefing.regime as MarketRegime)
    : "NEUTRAL";
  const ticker = briefing.top_buy_ticker;
  const tracing = ticker !== null && ticker === activeTicker;

  return (
    <section className="jarvis-hud" aria-label="JARVIS 전술 지휘 HUD" data-jarvis-hud>
      <div className="jarvis-grid">
        <article className="jarvis-card jarvis-world">
          <div className="jarvis-card-head">
            <h2>WORLD &amp; REGIME</h2>
            <div className="jarvis-card-meta">
              <span className={`regime-badge regime-${regime}`}>{REGIME_LABEL[regime]}</span>
              <span className="jarvis-flash-count">속보 {briefing.active_flash_count}건</span>
            </div>
          </div>
          <p className="jarvis-line" title={briefing.world_headline_ko}>
            {briefing.world_headline_ko}
          </p>
        </article>

        <article className="jarvis-card jarvis-buy">
          <div className="jarvis-card-head">
            <h2>BUY VERDICT</h2>
            {ticker && (
              <button
                type="button"
                className={`trace-toggle${tracing ? " on" : ""}`}
                aria-pressed={tracing}
                title={`${ticker} 근거 셀 역추적`}
                onClick={() => onTrace(ticker)}
              >
                [TRACE FLOW]
              </button>
            )}
          </div>
          <p className="jarvis-line" title={briefing.buy_directive_ko}>
            {briefing.buy_directive_ko}
          </p>
        </article>

        <article
          className={`jarvis-card jarvis-sell${briefing.urgent_sell_tickers.length > 0 ? " jarvis-urgent" : ""}`}
        >
          <div className="jarvis-card-head">
            <h2>SELL / HOLD VERDICT</h2>
            <button type="button" className="tb-btn" onClick={onViewPlaybooks}>
              [대응책 보기]
            </button>
          </div>
          <p className="jarvis-line" title={briefing.sell_directive_ko}>
            {briefing.sell_directive_ko}
          </p>
        </article>
      </div>

      <div className="jarvis-footer">
        <span className="jarvis-pulse dart-dot" aria-hidden="true" />
        <p className="jarvis-notice" title={briefing.read_only_notice_ko}>
          {briefing.read_only_notice_ko}
        </p>
      </div>
    </section>
  );
}
