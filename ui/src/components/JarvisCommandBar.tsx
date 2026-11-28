import type { JarvisCommandBriefing, MarketRegime } from "../api/types";

const REGIME_LABEL: Record<MarketRegime, string> = {
  RISK_ON: "공격 매수",
  CAUTION: "선별 주의",
  RISK_OFF: "방어·현금화",
  NEUTRAL: "중립",
};

interface JarvisCommandBarProps {
  briefing: JarvisCommandBriefing;
  onTrace: (ticker: string) => void;
  onViewPlaybooks: () => void;
  activeTicker?: string | null;
}

export function JarvisCommandBar({ briefing, onTrace, onViewPlaybooks, activeTicker }: JarvisCommandBarProps): JSX.Element {
  const regime = Object.hasOwn(REGIME_LABEL, briefing.regime) ? briefing.regime as MarketRegime : "NEUTRAL";
  const ticker = briefing.top_buy_ticker;
  const tracing = ticker !== null && ticker === activeTicker;
  return (
    <section className="jarvis-hud" aria-label="JARVIS 전술 지휘 HUD" data-jarvis-hud>
      <div className="jarvis-grid">
        <article className="jarvis-card jarvis-world">
          <h2>WORLD &amp; REGIME</h2>
          <div className="jarvis-card-meta">
            <span className={`regime-badge regime-${regime}`}>{REGIME_LABEL[regime]}</span>
            <span className="jarvis-flash-count">속보 {briefing.active_flash_count}건</span>
          </div>
          <p>{briefing.world_headline_ko}</p>
        </article>
        <article className="jarvis-card jarvis-buy">
          <h2>BUY VERDICT</h2>
          <p>{briefing.buy_directive_ko}</p>
          {ticker && (
            <button type="button" className={`trace-toggle${tracing ? " on" : ""}`}
              aria-pressed={tracing} title={`${ticker} 근거 셀 역추적`} onClick={() => onTrace(ticker)}>
              [TRACE FLOW]
            </button>
          )}
        </article>
        <article className={`jarvis-card jarvis-sell${briefing.urgent_sell_tickers.length > 0 ? " jarvis-urgent" : ""}`}>
          <h2>SELL / HOLD VERDICT</h2>
          <p>{briefing.sell_directive_ko}</p>
          <button type="button" className="tb-btn" onClick={onViewPlaybooks}>[대응책 보기]</button>
        </article>
      </div>
      <p className="jarvis-notice">{briefing.read_only_notice_ko}</p>
    </section>
  );
}
