import { useEffect, useSyncExternalStore } from "react";
import type { BreakingFlashVerdict, CellCounts, CellPresentation, CellView, FlashStockSelection } from "../api/types";
import { CELL_BY_ID } from "../data/cells";

const SOURCE_LABEL: Record<string, string> = {
  c01_fred_api: "FRED", c01_fred_csv: "FRED", c01_bok_ecos: "BOK", c01_koreaexim_fx: "EXIM",
  c01_binance_ws: "BINANCE", c01_upbit_ws: "UPBIT", c01_investing_kr_rss: "INVESTING", c01_fed_press: "FED",
  c01_ecb_rss: "ECB", c01_boj_rss: "BOJ",
  c02_gdelt_v2_bulk: "GDELT", c02_ustr_rss: "USTR", c02_whitehouse_rss: "WH.GOV", c02_bis_rss: "BIS",
  c02_bbc_world_rss: "BBC", c02_aljazeera_rss: "ALJAZEERA",
  c03_sec_edgar: "SEC", c03_sec_8k_atom: "SEC 8-K",
  c04_eia_api: "EIA", c04_eia_rss: "EIA",
  c05_customs_10d: "관세청", c05_customs_hs_monthly: "관세청", c05_fiscal_data: "TREASURY",
  c07_openfda: "FDA", c07_fda_press_rss: "FDA", c07_clinicaltrials_v2: "NIH", c08_fsc_stock_price: "금융위",
  c08_opendart_financials: "DART", c09_opendart_list: "DART",
  c09_naver_news_api: "NAVER", c09_einfomax_rss: "연합인포맥스",
  c09_edaily_rss: "이데일리", c09_hankyung_rss: "한경", c09_mk_rss: "매경",
  c10_toss_openapi_rest: "TOSS", c10_toss_openapi_ws: "TOSS",
};

interface IntakeEntry {
  id: string;
  side: "bull" | "bear";
  source: string;
  cellId: string;
  headline: string;
  strength: number;
  stock?: FlashStockSelection;
  flash?: BreakingFlashVerdict;
}

export interface SignalConvergenceCoreProps {
  cells: ReadonlyMap<string, CellView>;
  cellPresentation: ReadonlyMap<string, CellPresentation>;
  breakingFlashes?: readonly BreakingFlashVerdict[];
  verifiedConnectorsCount: number;
  cellCounts: CellCounts;
  activeTraceTicker?: string | null;
  onSelectCell: (cellId: string) => void;
  onTraceTicker: (ticker: string) => void;
  onChooseStock?: (stock: FlashStockSelection) => void;
  onLeadingStock?: (stock: FlashStockSelection | undefined) => void;
  hasCandidates?: boolean;
  onTraceFlash?: (flash: BreakingFlashVerdict, stock: FlashStockSelection, cells: string[]) => void;
}

export function isVerifiedSignal(cell: CellView): boolean {
  return cell.active && cell.u > 0 && cell.collection_status === "VERIFIED_LIVE" &&
    !!cell.verified_sources?.some(usableSource);
}

function usableSource(id: string): boolean {
  return !!id && id !== "c02_google_news_geo_rss" && id !== "c10_shadow_feed";
}

export function verifiedFlashCells(flash: BreakingFlashVerdict, ids: readonly string[], cells: ReadonlyMap<string, CellView>): string[] {
  if (!usableSource(flash.site_id) || !["A", "B"].includes(flash.quality_grade)) return [];
  return ids.filter((id) => {
    const cell = cells.get(id);
    return cell && isVerifiedSignal(cell) && cell.verified_sources?.includes(flash.site_id);
  });
}

function intakeEntries(cells: ReadonlyMap<string, CellView>, flashes: readonly BreakingFlashVerdict[]): IntakeEntry[] {
  const verified = new Map([...cells].filter(([, cell]) => isVerifiedSignal(cell)));
  const entries = new Map<string, IntakeEntry>();
  const seenStories = new Set<string>();
  for (const flash of [...flashes].sort((a, b) => b.quality_score - a.quality_score ||
    b.published_at.localeCompare(a.published_at) || a.flash_id.localeCompare(b.flash_id))) {
    const story = flash.url || flash.title;
    if (seenStories.has(story)) continue;
    const candidates = [...flash.buy_candidates, ...flash.sell_avoid_candidates];
    for (const cellId of verifiedFlashCells(flash, [...new Set([...flash.matched_cells, ...candidates.flatMap((stock) => stock.matched_cells)])], cells)) {
      const cell = verified.get(cellId);
      if (!cell) continue;
      const isMine = CELL_BY_ID.get(cellId)?.isMineShield === true || candidates.some((stock) =>
        stock.is_mine && stock.matched_cells.includes(cellId));
      if (!isMine && Math.abs(flash.polarity) < 0.15) continue;
      const side = isMine || flash.polarity < 0 ? "bear" : "bull";
      const stock = (side === "bull" ? flash.buy_candidates : flash.sell_avoid_candidates)
        .find((candidate) => candidate.matched_cells.includes(cellId));
      const id = `${flash.flash_id}:${cellId}`;
      entries.set(id, {
        id, side, cellId, stock, flash, strength: flash.quality_score / 100,
        source: SOURCE_LABEL[flash.site_id] ?? flash.source_domain ?? flash.site_id, headline: flash.title,
      });
      seenStories.add(story);
      break;
    }
  }
  const matched = new Set([...entries.values()].map(({ cellId }) => cellId));
  for (const [cellId, cell] of verified) {
    const catalog = CELL_BY_ID.get(cellId);
    const isMine = catalog?.isMineShield === true;
    if (matched.has(cellId) || (!isMine && Math.abs(cell.polarity) < 0.15)) continue;
    const source = cell.verified_sources?.find(usableSource);
    entries.set(cellId, {
      id: cellId, cellId, side: isMine || cell.polarity < 0 ? "bear" : "bull",
      source: source ? SOURCE_LABEL[source] ?? source : `출처 ${cell.u}`,
      headline: catalog?.titleKo ?? cellId,
      strength: (isMine ? 1 : Math.abs(cell.polarity)) * cell.attention_score,
    });
  }
  return [...entries.values()].sort((a, b) => b.strength - a.strength || a.cellId.localeCompare(b.cellId));
}

const WIDE_QUERY = "(min-width: 2400px) and (min-height: 1366px)";
function subscribeWide(callback: () => void): () => void {
  const media = window.matchMedia?.(WIDE_QUERY);
  media?.addEventListener("change", callback);
  return () => media?.removeEventListener("change", callback);
}

export function SignalConvergenceCore({
  cells, cellPresentation, breakingFlashes = [], verifiedConnectorsCount, cellCounts, activeTraceTicker,
  onSelectCell, onTraceTicker, onChooseStock, onLeadingStock, onTraceFlash, hasCandidates = false,
}: SignalConvergenceCoreProps): JSX.Element {
  const wide = useSyncExternalStore(subscribeWide, () => window.matchMedia?.(WIDE_QUERY).matches ?? false);
  const activeCells = new Map([...cells].filter(([id]) => cellPresentation.get(id)?.kind === "live-active"));
  const entries = intakeEntries(activeCells, breakingFlashes);
  const bullish = entries.filter((item) => item.side === "bull");
  const bearish = entries.filter((item) => item.side === "bear");
  const bullShare = entries.length ? bullish.length / entries.length : 0;
  const bearShare = entries.length ? bearish.length / entries.length : 0;
  const leading = entries[0];
  const tilt = bullish.length - bearish.length;
  const flowLine = tilt > 0
    ? "호재가 더 많습니다."
    : tilt < 0
      ? "악재가 더 많습니다."
      : "호재와 악재가 비슷합니다.";
  const leadStock = leading?.stock;
  const leadTicker = leadStock?.ticker;
  useEffect(() => {
    onLeadingStock?.(leadStock);
  }, [leadStock, leadTicker, onLeadingStock]);
  const leadName = leadStock?.name_ko;
  const leadLine = !leadName
    ? (hasCandidates ? "아래 후보에서 고르십시오." : tilt < 0 ? "오늘은 사지 마십시오." : "살 종목은 없습니다.")
    : leading?.side === "bull"
      ? `지금 볼 종목은 ${leadName}입니다.`
      : `${leadName}은 피하십시오.`;

  function renderIntake(side: "bull" | "bear", items: IntakeEntry[]): JSX.Element {
    const label = side === "bull" ? "호재" : "악재";
    return <div className={`scc-col scc-col-${side}`} data-testid={`scc-${side}-intake`} data-flow-mask="text">
      <div className="scc-col-head" data-flow-mask="text">
        <span className={`scc-dot ${side}`} aria-hidden="true" />
        <strong>{label}</strong><span className="scc-col-count">{items.length}</span>
      </div>
      <ul className="scc-list" data-testid={side === "bull" ? "signal-bullish" : "signal-bearish"}>
        {items.slice(0, wide ? 3 : 2).map((item) => {
          const { stock, flash } = item;
          return <li key={item.id} className={`scc-item scc-item-${side}`} data-flow-mask="text"
            data-testid={`scc-card-${item.id}`} data-evidence-cell-id={item.cellId}>
            <button type="button" className="scc-item-main" onClick={() => onSelectCell(item.cellId)}
              title={`${item.source} · ${item.cellId} · ${item.headline}`}>
              <span className="scc-item-meta">
                <span className="scc-source-tag">{item.source}</span>
              </span>
              <span className="scc-headline">{item.headline}</span>
            </button>
            {stock && <button type="button" className={`scc-trace-btn${activeTraceTicker === stock.ticker ? " on" : ""}`}
              aria-label={`${stock.name_ko} 이 종목 고르기`} aria-pressed={activeTraceTicker === stock.ticker}
              onClick={() => {
                onChooseStock?.(stock);
                if (flash && onTraceFlash) onTraceFlash(flash, stock, [item.cellId]);
                else onTraceTicker(stock.ticker);
              }}>이 종목 고르기</button>}
          </li>;
        })}
        {!items.length && <li className="scc-empty" data-flow-mask="text">검증된 {label} 없음</li>}
      </ul>
    </div>;
  }

  return <section className="signal-convergence-core" data-testid="signal-convergence-core" data-flow-tilt={tilt > 0 ? "bull" : tilt < 0 ? "bear" : "even"} aria-label="검증 신호 수렴">
    <header className="scc-header" data-flow-mask="text" data-error-count={cellCounts.error}>
      <strong title={`검증 커넥터 ${verifiedConnectorsCount}개`}>오늘 판단{cellCounts.error > 0 && <span className="signal-risk"> · 수집 오류 {cellCounts.error}칸</span>}</strong>
      <span className="flow-verdict" data-testid="flow-verdict">{flowLine} {leadLine}</span>
    </header>
    <div data-flow-crossbar aria-hidden="true" />
    <div className="scc-grid">
      <div data-flow-aperture aria-hidden="true" />
      {renderIntake("bull", bullish)}
      <div className="scc-orb-shell" data-testid="convergence-orb">
        <svg className="scc-orb-svg" viewBox="0 0 120 120" aria-hidden="true">
          <circle className="scc-orb-track" cx="60" cy="60" r="52" />
          {bullShare > 0 && <circle className="scc-orb-arc-bull" cx="60" cy="60" r="52" pathLength="100"
            strokeDasharray={`${100 * bullShare} 100`} />}
          {bearShare > 0 && <circle className="scc-orb-arc-bear" cx="60" cy="60" r="52" pathLength="100"
            strokeDasharray={`${100 * bearShare} 100`} strokeDashoffset={-100 * bullShare} />}
        </svg>
        <div className="scc-orb-readout" data-testid="convergence-orb-readout" data-flow-mask="text">
          <span className="scc-orb-kicker">수집 {cellCounts.normal}/100</span>
          <strong className="scc-orb-momentum" data-testid="scc-net-momentum">
            <span className="signal-good">호재 {bullish.length}</span>{" "}<span className="signal-risk">악재 {bearish.length}</span>
          </strong>
          <div data-testid="signal-evidence-content">
            <button type="button" className="scc-trace-btn" data-testid="signal-evidence-open" disabled={!leading}
              onClick={() => { if (leading) onSelectCell(leading.cellId); }}>근거 보기</button>
          </div>
        </div>
      </div>
      {renderIntake("bear", bearish)}
    </div>
  </section>;
}
