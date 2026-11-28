/**
 * 외곽 히트맵 창 1개 (C01..C10) — 2×5 = 10개 레이더 센서 셀.
 * 이 컴포넌트의 루트가 `.window-frame` (blur 11개 프레임 중 1개).
 */

import type { CSSProperties } from "react";
import type { CellCatalogEntry } from "../data/cells";
import type { CellView, MarketDataMode } from "../api/types";

export interface WindowHealthSummary {
  total: number;
  ok: number;
  verified_live_ok: number;
  error_count: number;
  waiting_key: number;
  status: "verified" | "pending" | "error" | "quote";
}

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
  windowHealth?: WindowHealthSummary;
  quoteMode?: MarketDataMode;
  burstCells?: ReadonlySet<string>;
}

type CellTone = "bull" | "bear" | "neutral" | "idle";
type CellImportance = "standby" | "active" | "high" | "critical";
type HealthTone = "green" | "red" | "blue" | "neutral";

interface HeaderTelemetry {
  shortText: string;
  tone: HealthTone;
  dataStatus: string;
  tooltip: string;
}

function resolveHeaderTelemetry(
  windowId: string,
  windowHealth?: WindowHealthSummary,
  quoteMode?: MarketDataMode,
): HeaderTelemetry {
  if (!windowHealth) {
    return {
      shortText: "…",
      tone: "neutral",
      dataStatus: "unknown",
      tooltip: `${windowId} 연결 상태 확인 중`,
    };
  }

  const baseStats = `정상 ${windowHealth.ok}/${windowHealth.total} · 검증 ${windowHealth.verified_live_ok} · 오류 ${windowHealth.error_count} · 키대기 ${windowHealth.waiting_key}`;

  if (windowId === "C10" || windowHealth.status === "quote") {
    if (windowHealth.error_count > 0) {
      return {
        shortText: `✖${windowHealth.error_count}`,
        tone: "red",
        dataStatus: "error",
        tooltip: `${windowId} 시세 오류 ${windowHealth.error_count}건 (${baseStats})`,
      };
    }
    if (quoteMode === "LIVE_TOSS") {
      return {
        shortText: "LIVE",
        tone: "blue",
        dataStatus: "quote",
        tooltip: `${windowId} LIVE 토스 실시간 호가 (${baseStats})`,
      };
    }
    if (quoteMode === "PUBLIC_KRX" || quoteMode === "PUBLIC_DELAYED") {
      return {
        shortText: "시세",
        tone: "neutral",
        dataStatus: "quote",
        tooltip: `${windowId} 공개 KRX 시세 (${baseStats})`,
      };
    }
    if (quoteMode === "SHADOW") {
      return {
        shortText: "모의",
        tone: "neutral",
        dataStatus: "quote",
        tooltip: `${windowId} 모의 시세 (${baseStats})`,
      };
    }
    return {
      shortText: "호가",
      tone: "neutral",
      dataStatus: "quote",
      tooltip: `${windowId} 호가·수급 대기 (${baseStats})`,
    };
  }

  if (windowHealth.error_count > 0 || windowHealth.status === "error") {
    return {
      shortText: `✖${windowHealth.error_count}`,
      tone: "red",
      dataStatus: "error",
      tooltip: `${windowId} 커넥터 오류 ${windowHealth.error_count}건 (${baseStats})`,
    };
  }

  if (windowHealth.status === "verified") {
    return {
      shortText: "●0",
      tone: "green",
      dataStatus: "verified",
      tooltip: `${windowId} 실시간 수집 검증 완료 (${baseStats})`,
    };
  }

  if (windowHealth.total > 0 && windowHealth.waiting_key >= windowHealth.total) {
    return {
      shortText: "키대기",
      tone: "neutral",
      dataStatus: "pending",
      tooltip: `${windowId} API 키 설정 대기 (${baseStats})`,
    };
  }

  return {
    shortText: "대기",
    tone: "neutral",
    dataStatus: "pending",
    tooltip: `${windowId} 첫 수집 대기 (${baseStats})`,
  };
}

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
    windowHealth,
    quoteMode,
    burstCells,
  } = props;

  const badge = resolveHeaderTelemetry(windowId, windowHealth, quoteMode);

  return (
    <section
      className="window-frame"
      style={{ gridArea }}
      data-window-id={windowId}
    >
      <header className="window-title">
        {onSelectSector && /^C0[1-9]$/.test(windowId) ? (
          <button
            type="button"
            className="window-sector-link"
            onClick={() => onSelectSector(windowId)}
            title={`${windowId} ${titleKo} 중앙에서 보기`}
          >
            <span className="win-id window-id">{windowId}</span>
            <span className="window-name">{titleKo}</span>
          </button>
        ) : (
          <>
            <span className="win-id window-id">{windowId}</span>
            <span className="window-name">{titleKo}</span>
          </>
        )}
        <span
          className={`window-health tone-${badge.tone}`}
          data-testid={`window-health-${windowId}`}
          data-status={badge.dataStatus}
          title={badge.tooltip}
        >
          {badge.shortText}
        </span>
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
            isBurst={burstCells?.has(c.cellId) ?? false}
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
 * 엄격한 적/녹/모노크롬 규율: polarity ≥ +0.25 녹색 / ≤ −0.25 적색 /
 * 중립 + attention ≥ 0.30 무채색 화이트·슬레이트 셰인 / 미만 어두운 유리.
 */
function HeatmapCell(props: {
  entry: CellCatalogEntry;
  view?: CellView;
  isRisk: boolean;
  traceLit: boolean;
  traceMode: boolean;
  isBurst: boolean;
  onClick: (cellId: string) => void;
  onHover: (cellId: string | null) => void;
}): JSX.Element {
  const { entry, view, isRisk, traceLit, traceMode, isBurst, onClick, onHover } = props;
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
    const a = (0.14 + s * 0.48).toFixed(3);
    style.background = `linear-gradient(180deg, rgba(47, 212, 138, ${a}) 0%, rgba(8, 16, 24, 0.86) 82%)`;
    style.borderColor = `rgba(47, 212, 138, ${(0.35 + s * 0.5).toFixed(3)})`;
    style.color = "#d8ffee";
  } else if (polarity <= -0.25) {
    tone = "bear";
    const a = (0.14 + s * 0.48).toFixed(3);
    style.background = `linear-gradient(180deg, rgba(255, 84, 112, ${a}) 0%, rgba(18, 8, 12, 0.86) 82%)`;
    style.borderColor = `rgba(255, 84, 112, ${(0.35 + s * 0.5).toFixed(3)})`;
    style.color = "#ffdae2";
  } else if (s >= 0.3) {
    tone = "neutral";
    const a = (0.1 + s * 0.28).toFixed(3);
    style.background = `linear-gradient(180deg, rgba(226, 232, 240, ${a}) 0%, rgba(12, 16, 24, 0.88) 82%)`;
    style.borderColor = `rgba(226, 232, 240, ${(0.24 + s * 0.36).toFixed(3)})`;
    style.color = "#f1f5f9";
  }

  if (pin === 2.0) classes.push("pin-2");
  if (pin === 0.0) classes.push("muted");
  if (isRisk) classes.push("risk-cell");
  if (traceMode && traceLit) classes.push("trace-lit");
  if (traceMode && !traceLit) classes.push("trace-dim");
  if (entry.isMineShield) classes.push("mine-shield");
  if (isBurst) classes.push("cell-burst");

  const tooltip = `${entry.titleKo} · U=${u} K=${k} V5m=${v5m} · polarity ${polarity >= 0 ? "+" : ""}${polarity.toFixed(2)} · attention ${score.toFixed(2)}`;
  const isStandby = u === 0 && k === 0 && v5m === 0 && meterPct === 0;
  const importance: CellImportance = isStandby
    ? "standby"
    : s >= 0.75 || (isBurst && s >= 0.55) || (entry.isMineShield && s >= 0.5)
      ? "critical"
      : s >= 0.45 || v5m >= 2
        ? "high"
        : "active";
  const hasBadge = entry.isMineShield || pin === 2.0 || pin === 0.0;

  return (
    <button
      type="button"
      className={classes.join(" ")}
      style={style}
      data-cell-id={entry.cellId}
      data-tone={tone}
      data-importance={importance}
      data-mine={entry.isMineShield || undefined}
      data-pin={pin}
      title={tooltip}
      aria-label={tooltip}
      onClick={() => onClick(entry.cellId)}
      onMouseEnter={() => onHover(entry.cellId)}
      onMouseLeave={() => onHover(null)}
    >
      <span className="cell-head">
        <span className="cell-name">{entry.titleKo}</span>
        {hasBadge ? (
          <span className="cell-badges">
            {entry.isMineShield ? <span className="cell-badge mine">지뢰</span> : null}
            {pin === 2.0 ? <span className="cell-badge pin" title="Pin (2.0x)">2.0x</span> : null}
            {pin === 0.0 ? <span className="cell-badge mute" title="Mute (0.0x)">0.0x</span> : null}
          </span>
        ) : null}
      </span>
      <span className="cell-meta cell-sub">
        {isStandby ? (
          <span className="cell-standby">{entry.windowId === "C10" ? "수급 대기" : "감시 대기"}</span>
        ) : (
          <>
            <span className="cell-ukv">
              {entry.windowId === "C10" ? `호가${u}` : `${u}곳${v5m > 0 ? `·+${v5m}` : ""}`}
            </span>
            <span className="attn-pill">{meterPct}%</span>
          </>
        )}
      </span>
      <span className="cell-meter" style={{ width: `${meterPct}%` }} aria-hidden="true" />
    </button>
  );
}
