/**
 * 외곽 히트맵 창 1개 (C01..C10) — 2×5 = 10개 레이더 센서 셀.
 * 이 컴포넌트의 루트가 `.window-frame` (blur 11개 프레임 중 1개).
 */

import type { CSSProperties } from "react";
import type { CellCatalogEntry } from "../data/cells";
import type { CellView } from "../api/types";

export interface RadialWindowProps {
  windowId: string;
  titleKo: string;
  gridArea: string;
  cells: CellCatalogEntry[];
  cellState: Map<string, CellView>;
  riskCells: ReadonlySet<string>;
  traceLitCells: ReadonlySet<string>;
  traceMode: boolean;
  onCellClick: (cellId: string) => void;
  onCellHover: (cellId: string | null) => void;
  onSelectSector?: (sector: string) => void;
}

type CellTone = "bull" | "bear" | "amber" | "idle";

export function RadialWindow(props: RadialWindowProps): JSX.Element {
  const {
    windowId,
    titleKo,
    gridArea,
    cells,
    cellState,
    riskCells,
    traceLitCells,
    traceMode,
    onCellClick,
    onCellHover,
    onSelectSector,
  } = props;

  return (
    <section
      className="window-frame"
      style={{ gridArea }}
      data-window-id={windowId}
    >
      <header className="window-title">
        {onSelectSector && /^C0[1-9]$/.test(windowId) ? (
          <button type="button" className="window-sector-link" onClick={() => onSelectSector(windowId)}
            title={`${windowId} ${titleKo} 중앙에서 보기`}>
            <span className="win-id">{windowId}</span><span>{titleKo}</span>
          </button>
        ) : <><span className="win-id">{windowId}</span><span>{titleKo}</span></>}
      </header>
      <div className="cell-grid">
        {cells.map((c) => (
          <HeatmapCell
            key={c.cellId}
            entry={c}
            view={cellState.get(c.cellId)}
            isRisk={riskCells.has(c.cellId)}
            traceLit={traceLitCells.has(c.cellId)}
            traceMode={traceMode}
            onClick={onCellClick}
            onHover={onCellHover}
          />
        ))}
      </div>
    </section>
  );
}

/**
 * 셀 1개 — backdrop-filter 없음(불변식).
 * 색은 설계서 §3.1: polarity ≥ +0.25 에메랄드 / ≤ −0.25 크림슨 /
 * attention ≥ 0.30 노랑·주황 / 미만 어두운 유리.
 */
function HeatmapCell(props: {
  entry: CellCatalogEntry;
  view?: CellView;
  isRisk: boolean;
  traceLit: boolean;
  traceMode: boolean;
  onClick: (cellId: string) => void;
  onHover: (cellId: string | null) => void;
}): JSX.Element {
  const { entry, view, isRisk, traceLit, traceMode, onClick, onHover } = props;
  const pin = view?.w_pin ?? 1.0;
  const u = view?.u ?? 0;
  const k = view?.k ?? 0;
  const v5m = view?.v5m ?? 0;
  const polarity = view?.polarity ?? 0;
  const score = view?.attention_score ?? 0;

  const s = Number.isFinite(score) ? Math.min(1, Math.max(0, score)) : 0;
  const meterPct = Number.isFinite(score) ? Math.min(100, Math.max(0, Math.round(score * 100))) : 0;

  const classes = ["heatmap-cell"];
  const style: CSSProperties = {};
  let tone: CellTone = "idle";

  if (polarity >= 0.25) {
    tone = "bull";
    const a = (0.12 + s * 0.5).toFixed(3);
    style.background = `linear-gradient(200deg, rgba(47, 212, 138, ${a}) 0%, rgba(8, 16, 28, 0.24) 74%)`;
    style.borderColor = `rgba(47, 212, 138, ${(0.35 + s * 0.5).toFixed(3)})`;
    style.color = "#d8ffee";
  } else if (polarity <= -0.25) {
    tone = "bear";
    const a = (0.12 + s * 0.5).toFixed(3);
    style.background = `linear-gradient(20deg, rgba(255, 84, 112, ${a}) 0%, rgba(18, 8, 12, 0.24) 74%)`;
    style.borderColor = `rgba(255, 84, 112, ${(0.35 + s * 0.5).toFixed(3)})`;
    style.color = "#ffdae2";
  } else if (s >= 0.3) {
    tone = "amber";
    const a = (0.1 + s * 0.45).toFixed(3);
    style.background = `linear-gradient(90deg, rgba(255, 180, 84, ${a}) 0%, rgba(20, 16, 10, 0.20) 76%)`;
    style.borderColor = `rgba(255, 180, 84, ${(0.3 + s * 0.45).toFixed(3)})`;
    style.color = "#fff3e0";
  }

  if (pin === 2.0) classes.push("pin-2");
  if (pin === 0.0) classes.push("muted");
  if (isRisk) classes.push("risk-cell");
  if (traceMode && traceLit) classes.push("trace-lit");
  if (traceMode && !traceLit) classes.push("trace-dim");
  if (entry.isMineShield) classes.push("mine-shield");

  const tooltip = `${entry.titleKo} · U=${u} K=${k} V5m=${v5m} · polarity ${polarity >= 0 ? "+" : ""}${polarity.toFixed(2)} · attention ${score.toFixed(2)}`;
  const isStandby = u === 0 && k === 0 && v5m === 0 && meterPct === 0;

  return (
    <button
      type="button"
      className={classes.join(" ")}
      style={style}
      data-cell-id={entry.cellId}
      data-tone={tone}
      data-mine={entry.isMineShield || undefined}
      data-pin={pin}
      title={tooltip}
      aria-label={tooltip}
      onClick={() => onClick(entry.cellId)}
      onMouseEnter={() => onHover(entry.cellId)}
      onMouseLeave={() => onHover(null)}
    >
      <span className="cell-name">{entry.titleKo}</span>
      <span className="cell-meta">
        {isStandby ? (
          <span className="cell-standby">{entry.windowId === "C10" ? "수급 대기" : "감시 대기"}</span>
        ) : (
          <>
            <span>U{u}·K{k}·V{v5m}</span>
            <span className="attn-pill">{meterPct}%</span>
          </>
        )}
      </span>
      {entry.isMineShield ? <span className="cell-badge mine">지뢰</span> : null}
      {pin === 2.0 ? <span className="cell-badge pin" title="Pin (2.0x)">2.0x</span> : null}
      {pin === 0.0 ? <span className="cell-badge mute" title="Mute (0.0x)">0.0x</span> : null}
      <span className="cell-meter" style={{ width: `${meterPct}%` }} aria-hidden="true" />
    </button>
  );
}
