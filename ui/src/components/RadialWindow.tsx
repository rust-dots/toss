import type { CSSProperties } from "react";
import type { CellCounts, CellPresentation, CellView } from "../api/types";
import type { CellCatalogEntry } from "../data/cells";

type MeterStyle = CSSProperties & { "--cell-meter-pct": string };

interface RadialWindowProps {
  windowId: string;
  titleKo: string;
  gridArea: string;
  cells: CellCatalogEntry[];
  cellState: ReadonlyMap<string, CellView>;
  cellPresentation: ReadonlyMap<string, CellPresentation>;
  counts: CellCounts;
  riskCells: ReadonlySet<string>;
  traceLitCells: ReadonlySet<string>;
  traceMode: boolean;
  offline?: boolean;
  onCellClick: (cellId: string) => void;
  onCellHover: (cellId: string | null) => void;
  onSelectSector?: (sector: string) => void;
}

export function cellPresentationLabel(presentation: CellPresentation): string {
  switch (presentation.kind) {
    case "live-active": return `${presentation.view.u}곳 · ${presentation.meterPct}%`;
    case "live-quiet": return "0곳 · 정상";
    case "error": return `오류 · ${presentation.keyword}`;
    case "unavailable": return presentation.label;
  }
}

export function RadialWindow({
  windowId, titleKo, gridArea, cells, cellState, cellPresentation, counts, riskCells, traceLitCells,
  traceMode, offline, onCellClick, onCellHover, onSelectSector,
}: RadialWindowProps): JSX.Element {
  const { normal, error, unavailable } = counts;
  const status = error > 0 ? "error" : unavailable > 0 ? "pending" : "verified";
  const title = <><span className="win-id window-id">{windowId}</span><span className="window-name">{titleKo}</span></>;
  return <section className={"window-frame " + (["C01", "C10", "C09", "C08", "C07"].includes(windowId) ? "rail-left" : "rail-right")} style={{ gridArea }} data-window-id={windowId}>
    <header className="window-title">
      {onSelectSector && windowId !== "C10"
        ? <button type="button" className="window-sector-link" onClick={() => onSelectSector(windowId)}
            title={`${windowId} ${titleKo} 중앙에서 보기`}>{title}</button>
        : title}
      <span className="window-health" data-testid={`window-health-${windowId}`} data-status={status}
        data-normal-count={normal} data-error-count={error} data-unavailable-count={unavailable}>
        {normal > 0 && <span className="is-normal"><span aria-hidden="true">● </span>{normal} 정상</span>}
        {error > 0 && <span className="is-error">오류 {error}</span>}
        {unavailable > 0 && <span className="is-pending">{offline ? "연결 대기" : `대기 ${unavailable}`}</span>}
      </span>
    </header>
    <div className="cell-grid">
      {cells.map((entry) => {
        const { cellId, titleKo, isMineShield } = entry;
        const presentation = cellPresentation.get(cellId);
        if (!presentation) return null;
        const pin = cellState.get(cellId)?.w_pin ?? 1;
        const status = presentation.kind === "error" ? "error" : presentation.kind === "unavailable" ? "pending" : "verified";
        const polarity = presentation.kind === "live-active" ? presentation.view.polarity : 0;
        const tone = polarity >= 0.25 ? "bull" : polarity <= -0.25 ? "bear" : "neutral";
        const label = cellPresentationLabel(presentation);
        const title = [titleKo, label, "detailKo" in presentation ? presentation.detailKo : null].filter(Boolean).join(" · ");
        const meter: MeterStyle | undefined = presentation.kind === "live-active"
          ? { "--cell-meter-pct": `${presentation.meterPct}%` } : undefined;
        const classes = ["heatmap-cell"];
        if (isMineShield) classes.push("mine-shield");
        if (pin === 2) classes.push("pin-2");
        if (pin === 0) classes.push("muted");
        if (riskCells.has(cellId)) classes.push("risk-cell");
        if (traceMode) classes.push(traceLitCells.has(cellId) ? "trace-lit" : "trace-dim");

        return <button type="button" className={classes.join(" ")} key={cellId}
          data-cell-id={cellId} data-cell-state={presentation.kind} data-cell-status={status} data-tone={tone}
          data-mine={isMineShield || undefined} data-pin={pin} title={title} aria-label={title}
          onClick={() => onCellClick(cellId)} onMouseEnter={() => onCellHover(cellId)} onMouseLeave={() => onCellHover(null)}>
          <span className="cell-name">{titleKo}</span>
          <span className="cell-badges">
            {isMineShield && <span className="cell-badge mine">지뢰</span>}
            {pin === 2 && <span className="cell-badge pin">2.0x</span>}
            {pin === 0 && <span className="cell-badge mute">0.0x</span>}
          </span>
          <span className="cell-state-line">{label}</span>
          {meter && <span className="cell-meter" style={meter} aria-hidden="true" />}
        </button>;
      })}
    </div>
  </section>;
}
