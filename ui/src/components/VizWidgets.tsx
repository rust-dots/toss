/**
 * Wave 7A 읽기 전용 시각 텔레메트리.
 * 참고 가격 범위, 국면, 섹터 모멘텀, 적중률, 커넥터 상태, 페이지 이동만 표시한다.
 */

import type { CSSProperties } from "react";
import type { ConnectorHealthEntry, SectorShift } from "../api/types";

const EM_DASH = "\u2014";
const EN_DASH = "\u2013";

const SECTOR_CATEGORIES = ["C01", "C02", "C03", "C04", "C05", "C06", "C07", "C08", "C09", "C10"] as const;

const REGIME_STAGES = ["RISK_OFF", "CAUTION", "NEUTRAL", "RISK_ON"] as const;
type RegimeStage = (typeof REGIME_STAGES)[number];

const DONUT_SIZE = 64;
const DONUT_STROKE = 8;
const DONUT_RADIUS = 24;
const DONUT_CIRC = 2 * Math.PI * DONUT_RADIUS;

type ConnBucket = "OK_CLOSED" | "HALF_OPEN" | "OPEN" | "KEY_MISSING";

const CONN_BUCKETS: ReadonlyArray<{ id: ConnBucket; label: string }> = [
  { id: "OK_CLOSED", label: "OK CLOSED" },
  { id: "HALF_OPEN", label: "HALF_OPEN" },
  { id: "OPEN", label: "OPEN" },
  { id: "KEY_MISSING", label: "KEY 누락" },
];

export interface PriceDomain {
  min: number;
  max: number;
}

/** 양수이면서 유한한 가격만 남긴다. 0·음수·NaN·Infinity 는 null. */
export function finitePrice(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || !(value > 0)) return null;
  return value;
}

/** (to - from) / from × 100. 기준 가격이 양수 유한이 아니면 null. */
export function movePct(from: number | null | undefined, to: number | null | undefined): number | null {
  const base = finitePrice(from);
  const next = finitePrice(to);
  if (base == null || next == null) return null;
  const pct = ((next - base) / base) * 100;
  return Number.isFinite(pct) ? pct : null;
}

/** 보상 / 위험. stop < entry < target 가 아니면 null (0·Infinity 를 만들지 않는다). */
export function riskRewardRatio(
  entry: number | null | undefined,
  stop: number | null | undefined,
  target: number | null | undefined,
): number | null {
  const entryPrice = finitePrice(entry);
  const stopPrice = finitePrice(stop);
  const targetPrice = finitePrice(target);
  if (entryPrice == null || stopPrice == null || targetPrice == null) return null;
  const risk = entryPrice - stopPrice;
  const reward = targetPrice - entryPrice;
  if (!(risk > 0) || !(reward > 0)) return null;
  const ratio = reward / risk;
  return Number.isFinite(ratio) ? ratio : null;
}

export function formatSignedPct(pct: number | null | undefined): string {
  if (typeof pct !== "number" || !Number.isFinite(pct) || Math.abs(pct) >= 1e21) return EM_DASH;
  const text = pct.toFixed(1);
  if (text === "0.0" || text === "-0.0") return "0.0%";
  return `${pct > 0 ? "+" : ""}${text}%`;
}

export function formatRatio(ratio: number | null | undefined): string {
  if (typeof ratio !== "number" || !Number.isFinite(ratio) || ratio <= 0 || ratio >= 1e21) return EM_DASH;
  return ratio.toFixed(2);
}

export function priceDomain(prices: ReadonlyArray<number | null | undefined>): PriceDomain | null {
  let min = Number.POSITIVE_INFINITY;
  let max = Number.NEGATIVE_INFINITY;
  let count = 0;
  for (const price of prices) {
    const value = finitePrice(price);
    if (value == null) continue;
    count += 1;
    if (value < min) min = value;
    if (value > max) max = value;
  }
  if (count === 0) return null;
  return { min, max };
}

/** 도메인 안의 위치를 0..100 으로 클램프. 가격이 하나뿐이면 50. */
export function pricePos(price: number | null | undefined, domain: PriceDomain | null): number | null {
  const value = finitePrice(price);
  if (value == null || domain == null) return null;
  if (!Number.isFinite(domain.min) || !Number.isFinite(domain.max) || domain.max < domain.min) return null;
  if (domain.max === domain.min) return 50;
  const pos = ((value - domain.min) / (domain.max - domain.min)) * 100;
  if (!Number.isFinite(pos)) return null;
  return Math.min(100, Math.max(0, pos));
}

function fmtPct(value: number): string {
  if (!Number.isFinite(value)) return "0%";
  const rounded = Math.round(value * 10000) / 10000;
  return `${rounded}%`;
}

function priceText(value: number | null | undefined): string {
  const price = finitePrice(value);
  return price == null ? "없음" : price.toLocaleString("ko-KR");
}

export interface PriceRangeGaugeProps {
  stop: number | null;
  entry: number | null;
  current?: number | null;
  target: number | null;
  stretch?: number | null;
  compact?: boolean;
}

export function PriceRangeGauge(props: PriceRangeGaugeProps): JSX.Element {
  const stop = finitePrice(props.stop);
  const entry = finitePrice(props.entry);
  const current = finitePrice(props.current);
  const target = finitePrice(props.target);
  const stretch = finitePrice(props.stretch);
  const ordered = stop != null && entry != null && target != null && stop < entry && entry < target;
  const domain = priceDomain([stop, entry, current, target, stretch]);
  const stopPos = pricePos(stop, domain);
  const targetPos = pricePos(target, domain);

  let spanStyle: CSSProperties | undefined;
  if (ordered && stopPos != null && targetPos != null) {
    const left = Math.min(stopPos, targetPos);
    const width = Math.abs(targetPos - stopPos);
    spanStyle = { position: "absolute", top: "30%", height: "40%", left: fmtPct(left), width: fmtPct(width) };
  }

  const markers: Array<{ kind: string; pos: number }> = [];
  const pushMarker = (kind: string, pos: number | null): void => {
    if (pos == null) return;
    markers.push({ kind, pos });
  };
  pushMarker("stop", stopPos);
  pushMarker("entry", pricePos(entry, domain));
  pushMarker("current", pricePos(current, domain));
  pushMarker("target", targetPos);
  pushMarker("stretch", pricePos(stretch, domain));

  const stretchLabel = stretch != null ? ` 확장 ${priceText(stretch)}` : "";
  const ariaLabel = `참고 가격 범위 손절 ${priceText(stop)} 진입 ${priceText(entry)} 현재 ${priceText(current)} 목표 ${priceText(target)}${stretchLabel}`;

  return (
    <div className={props.compact ? "viz-gauge compact" : "viz-gauge"} role="img" aria-label={ariaLabel}>
      <div className="viz-gauge-track" style={{ position: "relative" }}>
        <div className="viz-gauge-span" data-geometry={ordered ? "ordered" : "inverted"} style={spanStyle} />
        {markers.map((marker) => (
          <span
            key={marker.kind}
            className={`viz-gauge-marker marker-${marker.kind}`}
            style={{ position: "absolute", left: fmtPct(marker.pos) }}
          />
        ))}
      </div>
      <div className="viz-gauge-stats">
        <span>목표 {formatSignedPct(movePct(props.entry, props.target))}</span>
        {" "}
        <span>손절 {formatSignedPct(movePct(props.entry, props.stop))}</span>
        {" "}
        <span>R:R {formatRatio(riskRewardRatio(props.entry, props.stop, props.target))}</span>
      </div>
    </div>
  );
}

export interface RegimeThermometerProps {
  regime: string | null;
  prevRegime?: string | null;
}

function asRegimeStage(value: string | null | undefined): RegimeStage | null {
  if (value == null) return null;
  return REGIME_STAGES.find((stage) => stage === value) ?? null;
}

export function RegimeThermometer({ regime, prevRegime }: RegimeThermometerProps): JSX.Element {
  const current = asRegimeStage(regime);
  const previous = asRegimeStage(prevRegime);
  const ariaLabel = [
    current ? `국면 ${current}` : "국면 정보 없음",
    previous != null && previous !== current ? `이전 ${previous}` : "",
  ].filter((part) => part.length > 0).join(" ");

  return (
    <div className="viz-thermometer" role="img" aria-label={ariaLabel}>
      {REGIME_STAGES.map((stage) => {
        const active = stage === current;
        const prev = previous != null && stage === previous && !active;
        return (
          <div
            key={stage}
            className={`viz-thermo-seg${active ? " active" : ""}${prev ? " prev" : ""}`}
            aria-current={active ? "true" : undefined}
          >
            {stage}
          </div>
        );
      })}
    </div>
  );
}

export interface SectorMomentumBarsProps {
  shifts: SectorShift[];
}

function finiteDelta(shift: SectorShift | null): number {
  const delta = shift?.delta_score;
  return typeof delta === "number" && Number.isFinite(delta) ? delta : 0;
}

function sectorSide(delta: number): "side-up" | "side-down" | "side-flat" {
  if (delta > 0) return "side-up";
  if (delta < 0) return "side-down";
  return "side-flat";
}

function sectorFillStyle(delta: number): CSSProperties {
  const magnitude = Math.min(50, Math.round(Math.abs(delta) * 100 * 1000) / 1000);
  if (!Number.isFinite(magnitude) || magnitude <= 0) {
    return { position: "absolute", left: "50%", width: "0%" };
  }
  if (delta > 0) return { position: "absolute", left: "50%", width: fmtPct(magnitude) };
  return { position: "absolute", left: fmtPct(50 - magnitude), width: fmtPct(magnitude) };
}

export function SectorMomentumBars({ shifts }: SectorMomentumBarsProps): JSX.Element {
  if (shifts.length === 0) return <div className="empty-hint">해당 없음</div>;

  const byCategory = new Map<string, SectorShift>();
  for (const shift of shifts) byCategory.set(shift.category, shift);

  const rows: Array<{ category: string; shift: SectorShift | null }> = SECTOR_CATEGORIES.map((category) => ({
    category,
    shift: byCategory.get(category) ?? null,
  }));
  const seenExtra = new Set<string>();
  for (const shift of shifts) {
    if ((SECTOR_CATEGORIES as readonly string[]).includes(shift.category)) continue;
    if (seenExtra.has(shift.category)) continue;
    seenExtra.add(shift.category);
    rows.push({ category: shift.category, shift: byCategory.get(shift.category) ?? shift });
  }

  return (
    <div className="viz-sector-bars" style={{ display: "grid", gridTemplateColumns: "1fr 1fr" }}>
      {rows.map(({ category, shift }) => {
        const missing = shift == null;
        const delta = finiteDelta(shift);
        const side = sectorSide(delta);
        return (
          <div
            key={category}
            className="viz-sector-row"
            data-missing={missing ? "true" : undefined}
            style={missing ? { opacity: 0.4 } : undefined}
          >
            <span className="viz-sector-label">
              {`${category} ${delta >= 0 ? "+" : ""}${(delta * 100).toFixed(0)}`}
            </span>
            <div className="viz-sector-track" style={{ position: "relative" }}>
              <div className={`viz-sector-fill ${side}`} style={sectorFillStyle(delta)} />
            </div>
          </div>
        );
      })}
    </div>
  );
}

export interface WinRateDonutProps {
  hitRatePct: number | null;
  hits: number;
  misses: number;
  pending: boolean;
}

function ringDash(length: number): string | null {
  if (!Number.isFinite(length) || length <= 0 || !Number.isFinite(DONUT_CIRC)) return null;
  const gap = DONUT_CIRC - length;
  if (!Number.isFinite(gap) || gap < 0) return null;
  return `${length} ${gap}`;
}

export function WinRateDonut({ hitRatePct, hits, misses, pending }: WinRateDonutProps): JSX.Element {
  const scored = hits + misses;
  const arcsOn = !pending && Number.isFinite(hits) && Number.isFinite(misses) && scored > 0;
  const hitFrac = arcsOn ? Math.min(1, Math.max(0, hits / scored)) : 0;
  const missFrac = arcsOn ? Math.min(1, Math.max(0, misses / scored)) : 0;
  const hitDash = ringDash(hitFrac * DONUT_CIRC);
  const missDash = ringDash(missFrac * DONUT_CIRC);
  const readout = pending
    ? "채점 대기"
    : hitRatePct != null && Number.isFinite(hitRatePct) && Math.abs(hitRatePct) < 1e21
      ? `${hitRatePct.toFixed(1)}%`
      : EM_DASH;

  return (
    <div className="viz-donut-wrap" style={{ position: "relative", width: DONUT_SIZE, height: DONUT_SIZE }}>
      <svg width={DONUT_SIZE} height={DONUT_SIZE} viewBox={`0 0 ${DONUT_SIZE} ${DONUT_SIZE}`} aria-hidden="true">
        <circle
          className="viz-donut-track"
          cx={DONUT_SIZE / 2}
          cy={DONUT_SIZE / 2}
          r={DONUT_RADIUS}
          fill="none"
          stroke="var(--text-muted, #7d8796)"
          strokeWidth={DONUT_STROKE}
        />
        {hitDash != null ? (
          <circle
            className="viz-donut-hit"
            cx={DONUT_SIZE / 2}
            cy={DONUT_SIZE / 2}
            r={DONUT_RADIUS}
            fill="none"
            stroke="var(--signal-green, #2fd48a)"
            strokeWidth={DONUT_STROKE}
            strokeDasharray={hitDash}
            transform={`rotate(-90 ${DONUT_SIZE / 2} ${DONUT_SIZE / 2})`}
          />
        ) : null}
        {missDash != null ? (
          <circle
            className="viz-donut-miss"
            cx={DONUT_SIZE / 2}
            cy={DONUT_SIZE / 2}
            r={DONUT_RADIUS}
            fill="none"
            stroke="var(--signal-red, #ff5470)"
            strokeWidth={DONUT_STROKE}
            strokeDasharray={missDash}
            strokeDashoffset={-(hitFrac * DONUT_CIRC)}
            transform={`rotate(-90 ${DONUT_SIZE / 2} ${DONUT_SIZE / 2})`}
          />
        ) : null}
      </svg>
      <span
        className="viz-donut-center"
        data-testid="kpi-hit-rate"
        style={{ position: "absolute", inset: 0, display: "grid", placeItems: "center" }}
      >
        {readout}
      </span>
    </div>
  );
}

export interface ConnectorStatusRibbonProps {
  connectors: ConnectorHealthEntry[];
  dartFailClosed?: boolean;
}

function connectorBucket(entry: ConnectorHealthEntry): ConnBucket {
  if (!entry.env_keys_ok) return "KEY_MISSING";
  if (entry.circuit_state === "HALF_OPEN") return "HALF_OPEN";
  if (entry.circuit_state === "OPEN") return "OPEN";
  return "OK_CLOSED";
}

export function ConnectorStatusRibbon({ connectors, dartFailClosed = false }: ConnectorStatusRibbonProps): JSX.Element {
  const counts: Record<ConnBucket, number> = { OK_CLOSED: 0, HALF_OPEN: 0, OPEN: 0, KEY_MISSING: 0 };
  for (const entry of connectors) counts[connectorBucket(entry)] += 1;
  const legend = CONN_BUCKETS.map((bucket) => `${bucket.label} ${counts[bucket.id]}`).join(" · ");

  return (
    <div className="viz-conn">
      <div
        className={dartFailClosed ? "viz-conn-ribbon dart-fail-closed" : "viz-conn-ribbon"}
        data-dart-fail-closed={dartFailClosed ? "true" : "false"}
        style={{ display: "flex" }}
      >
        {CONN_BUCKETS.map((bucket) => (
          <div
            key={bucket.id}
            className={`viz-conn-seg bucket-${bucket.id.toLowerCase().replace(/_/g, "-")}`}
            data-bucket={bucket.id}
            style={{ flexGrow: counts[bucket.id], flexBasis: 0 }}
          />
        ))}
      </div>
      <div className="viz-conn-legend">{legend}</div>
    </div>
  );
}

export interface PageWindow {
  page: number;
  totalPages: number;
  rangeStart: number;
  rangeEnd: number;
  totalItems: number;
}

/** requestedPage 를 [1, totalPages] 로 클램프한다. 빈 목록도 1페이지다. */
export function pageWindow(totalItems: number, pageSize: number, requestedPage: number): PageWindow {
  const items = Number.isFinite(totalItems) ? Math.max(0, Math.trunc(totalItems)) : 0;
  const size = Number.isFinite(pageSize) && pageSize > 0 ? Math.max(1, Math.trunc(pageSize)) : 1;
  const totalPages = Math.max(1, Math.ceil(items / size));
  let page = Number.isFinite(requestedPage) ? Math.trunc(requestedPage) : 1;
  if (page < 1) page = 1;
  if (page > totalPages) page = totalPages;
  if (items === 0) return { page, totalPages, rangeStart: 0, rangeEnd: 0, totalItems: 0 };
  const rangeStart = (page - 1) * size + 1;
  const rangeEnd = Math.min(page * size, items);
  return { page, totalPages, rangeStart, rangeEnd, totalItems: items };
}

export interface CompactPagerProps {
  page: number;
  totalPages: number;
  rangeStart: number;
  rangeEnd: number;
  totalItems: number;
  label?: string;
  onPage: (page: number) => void;
}

export function CompactPager(props: CompactPagerProps): JSX.Element {
  const { page, totalPages, rangeStart, rangeEnd, totalItems, label, onPage } = props;
  const canPrev = page > 1;
  const canNext = Number.isFinite(totalPages) && page < totalPages;

  return (
    <nav className="compact-pager" aria-label={label ?? "페이지"}>
      <button type="button" onClick={() => { if (canPrev) onPage(page - 1); }} disabled={!canPrev}>◀</button>
      <span className="pager-count">{page} / {totalPages}</span>
      <span className="pager-range">{rangeStart}{EN_DASH}{rangeEnd} / {totalItems}</span>
      <button type="button" onClick={() => { if (canNext) onPage(page + 1); }} disabled={!canNext}>▶</button>
    </nav>
  );
}
