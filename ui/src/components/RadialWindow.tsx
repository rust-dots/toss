/**
 * 외곽 히트맵 창 1개 (C01..C10) — 2×5 = 10개 레이더 센서 셀.
 * - 이 컴포넌트의 루트가 `.window-frame` (blur 허용 프레임).
 * - `.heatmap-cell` 및 내부 요소는 backdrop-filter 절대 금지.
 * - 미수집·키미설정·수집실패·모의전용·지연·오프라인 셀은 "감시 대기"/"수급 대기" 대신
 *   명시적 `ERROR` 배지 + 2~4자 사유(`키미설정`, `수집실패`, `미수집` 등)와 빨간 대각선 해치로 정직하게 표기한다.
 */

import type { CSSProperties } from "react";
import type { CellCatalogEntry } from "../data/cells";
import type { CellView, MarketDataMode } from "../api/types";

export type CellCollectionStatus = "VERIFIED_LIVE" | "VERIFIED" | "ERROR";

export type CellErrorReasonCode =
  | "KEY_MISSING"
  | "CIRCUIT_OPEN"
  | "FETCH_FAILED"
  | "SYNTHETIC_ONLY"
  | "UNOFFICIAL_ONLY"
  | "NO_VERIFIED_RECORDS"
  | "NO_LIVE_DATA"
  | "STALE"
  | "OFFLINE";

type OptionalCellTruthKeys =
  | "collection_status"
  | "error_reason_code"
  | "collection_error"
  | "error_reason_ko"
  | "error_detail_ko"
  | "verified_sources"
  | "last_verified_at";

export interface ExtendedCellView
  extends Omit<CellView, Extract<keyof CellView, OptionalCellTruthKeys>> {
  collection_status?: CellCollectionStatus | string | null;
  collection_error?: string | null;
  error_reason_code?: CellErrorReasonCode | string | null;
  error_reason_ko?: string | null;
  error_detail_ko?: string | null;
  verified_sources?: string[];
  last_verified_at?: string | null;
}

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
  cellState: ReadonlyMap<string, ExtendedCellView>;
  riskCells: ReadonlySet<string>;
  traceLitCells: ReadonlySet<string>;
  traceMode: boolean;
  onCellClick: (cellId: string) => void;
  onCellHover: (cellId: string | null) => void;
  onSelectSector?: (sector: string) => void;
  windowHealth?: WindowHealthSummary;
  quoteMode?: MarketDataMode;
  burstCells?: ReadonlySet<string>;
  offline?: boolean;
  hydrated?: boolean;
}

type CellTone = "bull" | "bear" | "neutral" | "idle" | "error";
type CellImportance = "standby" | "active" | "high" | "critical";
type HealthTone = "green" | "red" | "blue" | "neutral";

interface HeaderTelemetry {
  shortText: string;
  tone: HealthTone;
  dataStatus: string;
  tooltip: string;
}

const KEY_ONLY_CELLS: ReadonlySet<string> = new Set([
  "C01-06",
  "C04-01",
  "C04-02",
  "C04-03",
  "C04-06",
  "C04-07",
  "C05-01",
  "C05-02",
  "C05-03",
  "C05-05",
  "C05-06",
  "C05-07",
  "C05-08",
  "C05-09",
  "C06-03",
  "C06-04",
  "C06-05",
  "C06-06",
  "C06-07",
  "C06-08",
  "C06-09",
  "C06-10",
  "C07-07",
  "C07-08",
  "C08-01",
  "C08-02",
  "C08-03",
  "C08-04",
  "C08-05",
  "C08-08",
  "C08-10",
  "C09-02",
  "C09-10",
]);

const REASON_CODE_TO_COMPACT: Readonly<Record<string, string>> = {
  KEY_MISSING: "키미설정",
  CIRCUIT_OPEN: "회로개방",
  FETCH_FAILED: "수집실패",
  SYNTHETIC_ONLY: "모의전용",
  UNOFFICIAL_ONLY: "비공식만",
  NO_VERIFIED_RECORDS: "미수집",
  NO_LIVE_DATA: "미수집",
  STALE: "지연초과",
  OFFLINE: "연결끊김",
};

const TEXT_TO_COMPACT: Readonly<Record<string, string>> = {
  "키 없음": "키미설정",
  "키미설정": "키미설정",
  "회로 개방": "회로개방",
  "회로개방": "회로개방",
  "수집 실패": "수집실패",
  "수집실패": "수집실패",
  "그림자 시세만 있음": "모의전용",
  "모의전용": "모의전용",
  "비공식 출처만 있음": "비공식만",
  "비공식만": "비공식만",
  "검증 기록 0건": "미수집",
  "미수집": "미수집",
  "신선도 초과": "지연초과",
  "지연초과": "지연초과",
  "연결 끊김": "연결끊김",
  "연결끊김": "연결끊김",
};

export function isVerifiedStatus(status?: string | null): boolean {
  return status === "VERIFIED_LIVE" || status === "VERIFIED";
}

function normalizeCompactText(text?: string | null): string | null {
  if (!text) return null;
  const trimmed = text.trim();
  if (!trimmed) return null;
  if (TEXT_TO_COMPACT[trimmed]) return TEXT_TO_COMPACT[trimmed];
  const noSpace = trimmed.replace(/\s+/g, "");
  if (TEXT_TO_COMPACT[noSpace]) return TEXT_TO_COMPACT[noSpace];
  if (noSpace.length <= 4) return noSpace;
  return null;
}

export function resolveCompactErrorReason(
  cellId: string,
  windowId: string,
  view?: ExtendedCellView,
  windowHealth?: WindowHealthSummary,
  quoteMode?: MarketDataMode,
  offline?: boolean,
): string {
  if (offline) return "연결끊김";

  const code = view?.error_reason_code?.trim().toUpperCase();
  if (code && REASON_CODE_TO_COMPACT[code]) {
    return REASON_CODE_TO_COMPACT[code];
  }

  const fromReasonKo = normalizeCompactText(view?.error_reason_ko);
  if (fromReasonKo) return fromReasonKo;

  const fromCollectionError = normalizeCompactText(view?.collection_error);
  if (fromCollectionError) return fromCollectionError;

  if (windowId === "C10" && quoteMode === "SHADOW") return "키미설정";
  if ((windowHealth?.error_count ?? 0) > 0) return "수집실패";
  if (
    windowId === "C10" ||
    (windowHealth && windowHealth.total > 0 && windowHealth.waiting_key >= windowHealth.total) ||
    KEY_ONLY_CELLS.has(cellId)
  ) {
    return "키미설정";
  }
  return "미수집";
}

interface CellResolution {
  status: "verified" | "error";
  reasonKo: string | null;
}

function resolveCellStatus(
  cellId: string,
  windowId: string,
  view?: ExtendedCellView,
  windowHealth?: WindowHealthSummary,
  quoteMode?: MarketDataMode,
  offline?: boolean,
): CellResolution {
  if (offline) {
    return { status: "error", reasonKo: "연결끊김" };
  }
  if (typeof view?.collection_status === "string" && view.collection_status.trim().length > 0) {
    if (isVerifiedStatus(view.collection_status.trim())) {
      return { status: "verified", reasonKo: null };
    }
    return {
      status: "error",
      reasonKo: resolveCompactErrorReason(cellId, windowId, view, windowHealth, quoteMode, offline),
    };
  }
  if (windowId === "C10" && quoteMode === "SHADOW") {
    return { status: "error", reasonKo: "키미설정" };
  }
  if (view && view.u > 0 && view.active !== false) {
    return { status: "verified", reasonKo: null };
  }
  return {
    status: "error",
    reasonKo: resolveCompactErrorReason(cellId, windowId, view, windowHealth, quoteMode, offline),
  };
}

function resolveHeaderTelemetry(
  windowId: string,
  cells: CellCatalogEntry[],
  cellState: ReadonlyMap<string, ExtendedCellView>,
  windowHealth?: WindowHealthSummary,
  quoteMode?: MarketDataMode,
  offline?: boolean,
  hydrated?: boolean,
): HeaderTelemetry {
  const isHydrated = hydrated ?? (cellState.size > 0 || windowHealth !== undefined || offline === true);
  if (!isHydrated && !windowHealth) {
    return {
      shortText: "…",
      tone: "neutral",
      dataStatus: "unknown",
      tooltip: `${windowId} 연결 상태 확인 중`,
    };
  }

  const baseStats = windowHealth
    ? `정상 ${windowHealth.ok}/${windowHealth.total} · 검증 ${windowHealth.verified_live_ok} · 오류 ${windowHealth.error_count} · 키대기 ${windowHealth.waiting_key}`
    : "수집 상태 집계";

  if (cells.length === 0) {
    if (windowHealth && (windowHealth.error_count > 0 || windowHealth.status === "error")) {
      return {
        shortText: `✖${windowHealth.error_count}`,
        tone: "red",
        dataStatus: "error",
        tooltip: `${windowId} 커넥터 오류 ${windowHealth.error_count}건 (${baseStats})`,
      };
    }
    if (windowId === "C10" && quoteMode === "LIVE_TOSS" && windowHealth?.status !== "pending") {
      return {
        shortText: "LIVE 10",
        tone: "blue",
        dataStatus: "verified",
        tooltip: `${windowId} LIVE 토스 실시간 호가 (${baseStats})`,
      };
    }
    if (windowHealth?.status === "verified") {
      return {
        shortText: "●10 정상",
        tone: "green",
        dataStatus: "verified",
        tooltip: `${windowId} 실시간 수집 검증 완료 (${baseStats})`,
      };
    }
    return {
      shortText: "ERROR 10",
      tone: "red",
      dataStatus: "error",
      tooltip: `${windowId} 미수집 ERROR 10칸 (${baseStats})`,
    };
  }

  let verifiedCellCount = 0;
  let errorCellCount = 0;
  for (const c of cells) {
    const resolved = resolveCellStatus(
      c.cellId,
      windowId,
      cellState.get(c.cellId),
      windowHealth,
      quoteMode,
      offline,
    );
    if (resolved.status === "verified") verifiedCellCount += 1;
    else errorCellCount += 1;
  }

  if (errorCellCount === cells.length) {
    return {
      shortText: `ERROR ${errorCellCount}`,
      tone: "red",
      dataStatus: "error",
      tooltip: `${windowId} 전 셀 미수집/오류 (${errorCellCount}/${cells.length}칸 ERROR · ${baseStats})`,
    };
  }

  if (errorCellCount > 0 && verifiedCellCount > 0) {
    return {
      shortText: `●${verifiedCellCount} · ERR ${errorCellCount}`,
      tone: "red",
      dataStatus: "error",
      tooltip: `${windowId} 검증 ${verifiedCellCount}칸 · 오류 ${errorCellCount}칸 (${baseStats})`,
    };
  }

  if (windowHealth && (windowHealth.error_count > 0 || windowHealth.status === "error")) {
    return {
      shortText: `✖${windowHealth.error_count}`,
      tone: "red",
      dataStatus: "error",
      tooltip: `${windowId} 커넥터 오류 ${windowHealth.error_count}건 (${baseStats})`,
    };
  }

  if (windowId === "C10" && quoteMode === "LIVE_TOSS") {
    return {
      shortText: `LIVE ${verifiedCellCount}`,
      tone: "blue",
      dataStatus: "verified",
      tooltip: `${windowId} LIVE 토스 실시간 호가 ${verifiedCellCount}칸 정상 (${baseStats})`,
    };
  }

  return {
    shortText: `●${verifiedCellCount} 정상`,
    tone: "green",
    dataStatus: "verified",
    tooltip: `${windowId} 실시간 수집 ${verifiedCellCount}칸 검증 완료 (${baseStats})`,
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
    offline,
    hydrated,
  } = props;

  const badge = resolveHeaderTelemetry(
    windowId,
    cells,
    cellState,
    windowHealth,
    quoteMode,
    offline,
    hydrated,
  );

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
            windowHealth={windowHealth}
            quoteMode={quoteMode}
            offline={offline}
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
 * - VERIFIED/VERIFIED_LIVE: Strict Vivid Green(0, 230, 118) / Vivid Red(255, 23, 68) / Slate Monochrome.
 * - ERROR: 대각선 크림슨 마이크로 해치 + 명시적 ERROR 배지 + 2~4자 한국어 사유(감시 대기/수급 대기 금지).
 */
function HeatmapCell(props: {
  entry: CellCatalogEntry;
  view?: ExtendedCellView;
  windowHealth?: WindowHealthSummary;
  quoteMode?: MarketDataMode;
  offline?: boolean;
  isRisk: boolean;
  traceLit: boolean;
  traceMode: boolean;
  isBurst: boolean;
  onClick: (cellId: string) => void;
  onHover: (cellId: string | null) => void;
}): JSX.Element {
  const {
    entry,
    view,
    windowHealth,
    quoteMode,
    offline,
    isRisk,
    traceLit,
    traceMode,
    isBurst,
    onClick,
    onHover,
  } = props;

  const pin = view?.w_pin ?? 1.0;
  const u = view?.u ?? 0;
  const k = view?.k ?? 0;
  const v5m = view?.v5m ?? 0;
  const polarity = view?.polarity ?? 0;
  const score = view?.attention_score ?? 0;

  const s = Number.isFinite(score) ? Math.min(1, Math.max(0, score)) : 0;
  const meterPct = Number.isFinite(score) ? Math.min(100, Math.max(0, Math.round(score * 100))) : 0;

  const resolved = resolveCellStatus(
    entry.cellId,
    entry.windowId,
    view,
    windowHealth,
    quoteMode,
    offline,
  );
  const isError = resolved.status === "error";
  const reasonKo = resolved.reasonKo ?? "미수집";

  const classes = ["heatmap-cell"];
  const style: CSSProperties = {};
  let tone: CellTone = "idle";

  if (isError) {
    tone = "error";
    style.background =
      "repeating-linear-gradient(-45deg, rgba(255, 23, 68, 0.10) 0 4px, rgba(8, 10, 15, 0.94) 4px 9px)";
    style.borderColor = "rgba(255, 23, 68, 0.78)";
    style.color = "#ffd6de";
  } else if (polarity >= 0.25) {
    tone = "bull";
    const a = (0.14 + s * 0.48).toFixed(3);
    style.background = `linear-gradient(180deg, rgba(0, 230, 118, ${a}) 0%, rgba(8, 16, 24, 0.88) 82%)`;
    style.borderColor = `rgba(0, 230, 118, ${(0.35 + s * 0.5).toFixed(3)})`;
    style.color = "#d8ffee";
  } else if (polarity <= -0.25) {
    tone = "bear";
    const a = (0.14 + s * 0.48).toFixed(3);
    style.background = `linear-gradient(180deg, rgba(255, 23, 68, ${a}) 0%, rgba(18, 8, 12, 0.88) 82%)`;
    style.borderColor = `rgba(255, 23, 68, ${(0.35 + s * 0.5).toFixed(3)})`;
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
  if (isBurst && !isError) classes.push("cell-burst");

  const detailExtra = view?.error_detail_ko || view?.collection_error;
  const metricsSuffix = `U=${u} K=${k} V5m=${v5m} · polarity ${polarity >= 0 ? "+" : ""}${polarity.toFixed(2)} · attention ${score.toFixed(2)}`;
  const tooltip = isError
    ? `${entry.titleKo} · ERROR(${reasonKo})${detailExtra ? ` — ${detailExtra}` : ""} · ${metricsSuffix}`
    : `${entry.titleKo} · ${metricsSuffix}`;

  const importance: CellImportance = isError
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
      data-cell-status={resolved.status}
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
        <span className="cell-name" style={isError ? { color: "#ffe8ed" } : undefined}>
          {entry.titleKo}
        </span>
        {hasBadge ? (
          <span className="cell-badges">
            {entry.isMineShield ? <span className="cell-badge mine">지뢰</span> : null}
            {pin === 2.0 ? <span className="cell-badge pin" title="Pin (2.0x)">2.0x</span> : null}
            {pin === 0.0 ? <span className="cell-badge mute" title="Mute (0.0x)">0.0x</span> : null}
          </span>
        ) : null}
      </span>
      <span
        className="cell-meta cell-sub"
        style={
          isError
            ? { marginTop: "auto", justifyContent: "flex-start", gap: "2px" }
            : undefined
        }
      >
        {isError ? (
          <>
            <span
              className="cell-err-badge"
              style={{
                flex: "0 0 auto",
                padding: "0 2.5px",
                borderRadius: "3px",
                background: "var(--signal-red, #FF1744)",
                color: "#ffffff",
                fontSize: "7.5px",
                fontWeight: 900,
                lineHeight: "11px",
                letterSpacing: "0.02em",
                whiteSpace: "nowrap",
              }}
            >
              ERROR
            </span>
            <span
              className="cell-err-reason"
              style={{
                flex: "0 1 auto",
                minWidth: 0,
                color: "#ff8a9e",
                fontSize: "7.5px",
                fontWeight: 700,
                lineHeight: "11px",
                letterSpacing: "-0.04em",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {reasonKo}
            </span>
          </>
        ) : (
          <>
            <span className="cell-ukv">
              {entry.windowId === "C10" ? `호가${u}` : `${u}곳${v5m > 0 ? `·+${v5m}` : ""}`}
            </span>
            <span className="attn-pill">{meterPct}%</span>
          </>
        )}
      </span>
      <span
        className="cell-meter"
        style={
          isError
            ? { width: "100%", color: "var(--signal-red, #FF1744)", opacity: 0.55 }
            : { width: `${meterPct}%` }
        }
        aria-hidden="true"
      />
    </button>
  );
}
