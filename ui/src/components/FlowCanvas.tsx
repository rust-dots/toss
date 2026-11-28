/**
 * 단일 <canvas> 홀로그램 Bezier 흐름선 오버레이 (설계서 §4, §5.6-5).
 * - 외곽 셀 테두리(cellRect)에서 출발해 중앙 허브 외곽 수용 포트(hubRect)에 도킹한다.
 * - 평시 중립 화이트 타겟팅 프레임 / TRACE FLOW 잠금 시 Electric Blue 스캐너.
 * - 적/녹 4레이어 발광 도관 + 방사형 그라데이션 플라즈마 패킷 + 60fps 지오메트리 캐시.
 * - 허브 내부 및 상단 상태바 영역은 source-over 후처리 clearRect로 텍스트 가독성을 보호한다.
 */

import { useEffect, useMemo, useRef } from "react";
import type { TraceResponse } from "../api/types";
import { MINE_CELLS } from "../data/cells";

export interface FlowArc {
  fromCellId: string;
  /** 굵기 배율 (∝ U). */
  weight: number;
  /** 지속시간 ms (∝ 1/V5m 느낌 — V5m 클수록 빠름). */
  speedMs: number;
  polarity: number;
  /** 역추적 아크 여부. */
  trace?: boolean;
  /** 버스트 강도 [0..1]. */
  burst?: number;
  /** 버스트 발생 시각 ms. */
  burstAtMs?: number;
}

export interface FlowCanvasProps {
  arcs: FlowArc[];
  trace?: TraceResponse | null;
  /** 디버그/테스트용: rAF 정지 플래그. */
  paused?: boolean;
}

interface Point2D {
  x: number;
  y: number;
}

interface BurstState {
  strength: number;
  anchorMs: number;
}

interface GeometryCache {
  dirty: boolean;
  lastMeasureMs: number;
  hubEl: HTMLElement | null;
  hubRect: DOMRect | null;
  topBarEl: HTMLElement | null;
  topBarRect: DOMRect | null;
  cellEls: Map<string, HTMLElement>;
  cellRects: Map<string, DOMRect>;
}

const HUB_ANCHOR_BIAS = 0.5;
const GEOMETRY_REFRESH_MS = 500;
const BURST_DECAY_MS = 4500;

const POSITIVE_CORE_RGB = "0, 230, 118";
const POSITIVE_GLOW_RGB = "47, 212, 138";
const NEGATIVE_CORE_RGB = "255, 59, 92";
const NEGATIVE_GLOW_RGB = "255, 84, 112";
const LOCKED_BLUE_RGB = "41, 121, 255";
const MINE_RING_RGB = "255, 59, 92";

/** 사각형 중심에서 목표 지점을 향한 광선이 외곽 경계(inset 포함)와 만나는 도킹 좌표를 계산한다. */
export function dockPointOnRect(
  rect: DOMRect,
  toward: Point2D,
  inset = 0,
): Point2D {
  const cx = rect.left + rect.width * HUB_ANCHOR_BIAS;
  const cy = rect.top + rect.height * HUB_ANCHOR_BIAS;
  const dx = toward.x - cx;
  const dy = toward.y - cy;
  const hw = Math.max(1, rect.width / 2 + inset);
  const hh = Math.max(1, rect.height / 2 + inset);
  const scale = 1 / Math.max(Math.abs(dx) / hw, Math.abs(dy) / hh, 1e-4);
  return { x: cx + dx * scale, y: cy + dy * scale };
}

/** 2차 베지어 곡선 위의 좌표를 계산한다. */
function qPoint(p0: Point2D, p1: Point2D, p2: Point2D, t: number): Point2D {
  const u = 1 - t;
  return {
    x: u * u * p0.x + 2 * u * t * p1.x + t * t * p2.x,
    y: u * u * p0.y + 2 * u * t * p1.y + t * t * p2.y,
  };
}

/** CSS.escape 폴백을 포함한 속성 선택자 이스케이프. */
function escapeSelector(id: string): string {
  return typeof CSS !== "undefined" && typeof CSS.escape === "function"
    ? CSS.escape(id)
    : id.replace(/["\\]/g, "\\$&");
}

/** FNV-1a 해시 기반 [0, 1) 결정론적 시드 — 첫 프레임부터 패킷이 분산 비행하도록 한다. */
function fnvSeed(cellId: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < cellId.length; i++) {
    h ^= cellId.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return ((h >>> 0) % 10000) / 10000;
}

/** 셀 ID 뒤 번호로 같은 창의 다중 아크 곡률 부호(chirality)를 교차 분산한다. */
function cellSlotIndex(cellId: string): number {
  const match = /-(\d+)$/.exec(cellId);
  if (match) return Number.parseInt(match[1], 10);
  return Math.round(fnvSeed(cellId) * 10);
}

/** 사각형 외곽 둘레를 시계 방향(0..1)으로 순회하는 점을 반환한다. */
function pointOnRectPerimeter(
  left: number,
  top: number,
  right: number,
  bottom: number,
  progress: number,
): Point2D {
  const w = Math.max(1, right - left);
  const h = Math.max(1, bottom - top);
  const perimeter = 2 * (w + h);
  let dist = (((progress % 1) + 1) % 1) * perimeter;
  if (dist <= w) return { x: left + dist, y: top };
  dist -= w;
  if (dist <= h) return { x: right, y: top + dist };
  dist -= h;
  if (dist <= w) return { x: right - dist, y: bottom };
  dist -= w;
  return { x: left, y: bottom - dist };
}

/** 허브 L자 타겟팅 코너 브래킷 경로를 생성한다. */
function traceHubCornerBrackets(
  ctx: CanvasRenderingContext2D,
  bx0: number,
  by0: number,
  bx1: number,
  by1: number,
  arm: number,
): void {
  ctx.beginPath();
  // 좌상
  ctx.moveTo(bx0, by0 + arm);
  ctx.lineTo(bx0, by0);
  ctx.lineTo(bx0 + arm, by0);
  // 우상
  ctx.moveTo(bx1 - arm, by0);
  ctx.lineTo(bx1, by0);
  ctx.lineTo(bx1, by0 + arm);
  // 우하
  ctx.moveTo(bx1, by1 - arm);
  ctx.lineTo(bx1, by1);
  ctx.lineTo(bx1 - arm, by1);
  // 좌하
  ctx.moveTo(bx0 + arm, by1);
  ctx.lineTo(bx0, by1);
  ctx.lineTo(bx0, by1 - arm);
}

/** 허브 외곽 프레임: 평시 중립 화이트(0.28) / TRACE FLOW 잠금 시 Electric Blue(41, 121, 255) 스캐너. */
function drawHubTargetingFrame(
  ctx: CanvasRenderingContext2D,
  hubRect: DOMRect,
  isLocked: boolean,
  t: number,
): void {
  const offset = 4;
  const bx0 = hubRect.left - offset;
  const by0 = hubRect.top - offset;
  const bx1 = hubRect.right + offset;
  const by1 = hubRect.bottom + offset;
  const arm = Math.min(20, hubRect.width * 0.2, hubRect.height * 0.2);

  ctx.save();
  if (!isLocked) {
    ctx.lineWidth = 1.25;
    ctx.strokeStyle = "rgba(255, 255, 255, 0.28)";
    traceHubCornerBrackets(ctx, bx0, by0, bx1, by1, arm);
    ctx.stroke();
    ctx.restore();
    return;
  }

  // 잠금 외곽 글로우 2패스 + Electric Blue 코너 브래킷
  ctx.strokeStyle = `rgba(${LOCKED_BLUE_RGB}, 0.16)`;
  ctx.lineWidth = 5;
  ctx.strokeRect(bx0, by0, bx1 - bx0, by1 - by0);

  ctx.strokeStyle = `rgba(${LOCKED_BLUE_RGB}, 0.34)`;
  ctx.lineWidth = 1.2;
  ctx.strokeRect(bx0, by0, bx1 - bx0, by1 - by0);

  ctx.lineWidth = 2.2;
  ctx.strokeStyle = `rgba(${LOCKED_BLUE_RGB}, 0.88)`;
  traceHubCornerBrackets(ctx, bx0, by0, bx1, by1, arm);
  ctx.stroke();

  // 고속 오비탈 스캐너 2기 (Electric Blue)
  const baseSweep = (((t * 0.00042) % 1) + 1) % 1;
  const sweepSegs = 10;
  const sweepSpan = 0.065;
  for (const offsetPhase of [0, 0.5]) {
    const head = (baseSweep + offsetPhase) % 1;
    for (let seg = 0; seg < sweepSegs; seg++) {
      const p0 = pointOnRectPerimeter(bx0, by0, bx1, by1, head - (seg / sweepSegs) * sweepSpan);
      const p1 = pointOnRectPerimeter(bx0, by0, bx1, by1, head - ((seg + 1) / sweepSegs) * sweepSpan);
      const alpha = 0.82 * (1 - seg / sweepSegs);
      ctx.beginPath();
      ctx.moveTo(p0.x, p0.y);
      ctx.lineTo(p1.x, p1.y);
      ctx.lineWidth = 2.0;
      ctx.strokeStyle = `rgba(${LOCKED_BLUE_RGB}, ${alpha.toFixed(3)})`;
      ctx.stroke();
    }
    const headPt = pointOnRectPerimeter(bx0, by0, bx1, by1, head);
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, 2.2, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${LOCKED_BLUE_RGB}, 0.95)`;
    ctx.fill();
  }
  ctx.restore();
}

/** 60fps 지오메트리 캐시를 갱신한다. 변경/만료가 없으면 DOM 조회를 전혀 수행하지 않는다. */
function syncGeometryCache(
  cache: GeometryCache,
  currentArcs: FlowArc[],
  t: number,
): boolean {
  const needsCell = currentArcs.some((arc) => !cache.cellRects.has(arc.fromCellId));
  if (!cache.dirty && !needsCell && cache.hubRect && t - cache.lastMeasureMs < GEOMETRY_REFRESH_MS) {
    return true;
  }

  if (!cache.hubEl || !cache.hubEl.isConnected) {
    cache.hubEl = document.querySelector<HTMLElement>("[data-hub-anchor]");
  }
  if (!cache.hubEl) {
    cache.hubRect = null;
    return false;
  }
  const nextHubRect = cache.hubEl.getBoundingClientRect();
  if (nextHubRect.width < 10 || nextHubRect.height < 10) {
    cache.hubRect = null;
    return false;
  }
  cache.hubRect = nextHubRect;

  if (!cache.topBarEl || !cache.topBarEl.isConnected) {
    cache.topBarEl = document.querySelector<HTMLElement>('[data-testid="top-bar"]');
  }
  cache.topBarRect = cache.topBarEl ? cache.topBarEl.getBoundingClientRect() : null;

  for (const arc of currentArcs) {
    let el = cache.cellEls.get(arc.fromCellId);
    if (!el || !el.isConnected) {
      el =
        document.querySelector<HTMLElement>(
          `[data-cell-id="${escapeSelector(arc.fromCellId)}"]`,
        ) ?? undefined;
      if (el) {
        cache.cellEls.set(arc.fromCellId, el);
      } else {
        cache.cellEls.delete(arc.fromCellId);
        cache.cellRects.delete(arc.fromCellId);
        continue;
      }
    }
    cache.cellRects.set(arc.fromCellId, el.getBoundingClientRect());
  }

  cache.dirty = false;
  cache.lastMeasureMs = t;
  return true;
}

/** 아크의 버스트 강도를 계산하고 셀별 감쇠 버스트 적분기를 갱신한다. */
function resolveArcBurst(
  arc: FlowArc,
  t: number,
  dt: number,
  burstByCell: Map<string, BurstState>,
): number {
  const prev = burstByCell.get(arc.fromCellId);
  const decayedPrev = prev
    ? Math.max(0, prev.strength - dt / BURST_DECAY_MS)
    : 0;

  let incoming = 0;
  const rawBurst = arc.burst !== undefined && Number.isFinite(arc.burst)
    ? Math.min(1, Math.max(0, arc.burst))
    : 0;

  if (rawBurst > 0) {
    if (arc.burstAtMs !== undefined && Number.isFinite(arc.burstAtMs)) {
      const clockRef = Math.abs(t - arc.burstAtMs) < 60_000 ? t : Date.now();
      const ageMs = Math.max(0, clockRef - arc.burstAtMs);
      incoming = rawBurst * Math.max(0, 1 - ageMs / BURST_DECAY_MS);
    } else if (prev) {
      const ageMs = Math.max(0, t - prev.anchorMs);
      incoming = rawBurst * Math.max(0, 1 - ageMs / BURST_DECAY_MS);
    } else {
      incoming = rawBurst;
    }
  }

  const strength = Math.max(decayedPrev, incoming);
  if (strength > 0.001) {
    burstByCell.set(arc.fromCellId, {
      strength,
      anchorMs: prev?.anchorMs ?? t,
    });
  } else {
    burstByCell.delete(arc.fromCellId);
  }
  return strength;
}

/** White-hot 방사형 그라데이션 플라즈마 패킷 + 6단 테이퍼 꼬리를 그린다. */
function drawPlasmaPacket(
  ctx: CanvasRenderingContext2D,
  from: Point2D,
  ctrl: Point2D,
  to: Point2D,
  headU: number,
  travelSign: number,
  coreRgb: string,
  glowRgb: string,
  isTrace: boolean,
  burst: number,
): void {
  const tailSegments = 6;
  const baseRadius = (isTrace ? 2.9 : 2.15) * (1 + burst * 0.35);

  for (let seg = tailSegments; seg >= 1; seg--) {
    const u = headU - travelSign * seg * 0.024;
    if (u < 0 || u > 1) continue;
    const pt = qPoint(from, ctrl, to, u);
    const ratio = 1 - seg / (tailSegments + 1);
    const r = Math.max(0.7, baseRadius * ratio * 0.85);
    const alpha = (isTrace ? 0.86 : 0.62) * Math.pow(ratio, 1.45);
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${glowRgb}, ${alpha.toFixed(3)})`;
    ctx.fill();
  }

  const headPt = qPoint(from, ctrl, to, headU);
  const haloRadius = baseRadius * (isTrace ? 3.0 : 2.45);
  if (typeof ctx.createRadialGradient === "function") {
    const grad = ctx.createRadialGradient(headPt.x, headPt.y, 0, headPt.x, headPt.y, haloRadius);
    grad.addColorStop(0, `rgba(255, 255, 255, ${(isTrace ? 0.98 : 0.9).toFixed(3)})`);
    grad.addColorStop(0.36, `rgba(${coreRgb}, ${(isTrace ? 0.9 : 0.72).toFixed(3)})`);
    grad.addColorStop(1, `rgba(${glowRgb}, 0)`);
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, haloRadius, 0, Math.PI * 2);
    ctx.fillStyle = grad;
    ctx.fill();
  } else {
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, baseRadius, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${coreRgb}, 0.9)`;
    ctx.fill();
  }
}

/** 4-Layer 고에너지 도관: 외곽 블룸 + 중간 쉬스 + 코어 스플라인 + 대시 시머 + 플라즈마 패킷 + 비콘/쇼크웨이브. */
function drawFlowArc(
  ctx: CanvasRenderingContext2D,
  arc: FlowArc,
  cellRect: DOMRect,
  hubRect: DOMRect,
  hubCenter: Point2D,
  phase: number,
  burst: number,
): void {
  if (cellRect.width < 2 || cellRect.height < 2) return;

  const cellCenter: Point2D = {
    x: cellRect.left + cellRect.width * HUB_ANCHOR_BIAS,
    y: cellRect.top + cellRect.height * HUB_ANCHOR_BIAS,
  };
  const from = dockPointOnRect(cellRect, hubCenter, 1);
  const to = dockPointOnRect(hubRect, cellCenter, 3);

  const isTrace = arc.trace === true;
  const isBull = arc.polarity >= 0;
  const coreRgb = isBull ? POSITIVE_CORE_RGB : NEGATIVE_CORE_RGB;
  const glowRgb = isBull ? POSITIVE_GLOW_RGB : NEGATIVE_GLOW_RGB;
  const baseLineWidth = Math.max(1.4, Math.min(3.0, 1.2 + arc.weight * 0.28 + burst * 0.6));

  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const span = Math.hypot(dx, dy) || 1;
  const nx = -dy / span;
  const ny = dx / span;

  // 같은 창의 여러 셀이 겹치지 않도록 셀 번호 기반 교차 곡률(chirality) 적용
  const slotIdx = cellSlotIndex(arc.fromCellId);
  const chirality = slotIdx % 2 === 0 ? 1 : -1;
  const fanScale = 0.72 + (slotIdx % 5) * 0.14;
  const curve = chirality * Math.min(isTrace ? 68 : 48, span * (isTrace ? 0.24 : 0.16)) * fanScale;
  const ctrl: Point2D = {
    x: (from.x + to.x) / 2 + nx * curve,
    y: (from.y + to.y) / 2 + ny * curve,
  };

  const direction = isTrace ? -1 : 1;

  // Layer 1A: 외곽 블룸 글로우
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = baseLineWidth + 5.5 + burst * 2.5;
  ctx.strokeStyle = `rgba(${glowRgb}, ${Math.min(0.45, (isTrace ? 0.22 : 0.1) + burst * 0.12).toFixed(3)})`;
  ctx.stroke();

  // Layer 1B: 에너지화 중간 쉬스
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = baseLineWidth + 2.2;
  ctx.strokeStyle = `rgba(${coreRgb}, ${Math.min(0.75, (isTrace ? 0.42 : 0.22) + burst * 0.2).toFixed(3)})`;
  ctx.stroke();

  // Layer 1C: 코어 스플라인
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = baseLineWidth;
  ctx.strokeStyle = `rgba(${coreRgb}, ${Math.min(0.95, (isTrace ? 0.86 : 0.44) + burst * 0.25).toFixed(3)})`;
  ctx.stroke();

  // Layer 1D: 전류 대시 시머
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = Math.max(0.9, baseLineWidth * 0.65);
  ctx.strokeStyle = `rgba(255, 255, 255, ${Math.min(0.78, (isTrace ? 0.5 : 0.24) + burst * 0.22).toFixed(3)})`;
  ctx.setLineDash([isTrace ? 12 : 8, isTrace ? 9 : 11]);
  ctx.lineDashOffset = -direction * phase * 44;
  ctx.stroke();
  ctx.setLineDash([]);

  // Layer 2: 3~5개 white-hot 방사형 그라데이션 플라즈마 패킷 + 6단 테이퍼 꼬리
  const packetCount = isTrace ? 5 : arc.weight >= 4 || burst > 0.25 ? 4 : 3;
  const travelSign = isTrace ? -1 : 1;
  for (let p = 0; p < packetCount; p++) {
    const pPhase = (phase + p / packetCount) % 1;
    const headU = isTrace ? 1 - pPhase : pPhase;
    drawPlasmaPacket(ctx, from, ctrl, to, headU, travelSign, coreRgb, glowRgb, isTrace, burst);
  }

  // Layer 3: 출발 셀 에미터 + 확장 펄스 비콘 + 지뢰 헤일로 링
  ctx.beginPath();
  ctx.arc(from.x, from.y, isTrace ? 2.4 : 1.9, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${coreRgb}, ${isTrace ? 0.92 : 0.7})`;
  ctx.fill();

  const beaconWave = (phase * 2) % 1;
  const beaconRadius = 2.6 + beaconWave * (6.2 + burst * 4.2);
  const beaconAlpha = (1 - beaconWave) * (isTrace ? 0.56 : 0.34 + burst * 0.26);
  ctx.beginPath();
  ctx.arc(from.x, from.y, beaconRadius, 0, Math.PI * 2);
  ctx.strokeStyle = `rgba(${glowRgb}, ${beaconAlpha.toFixed(3)})`;
  ctx.lineWidth = 1.25;
  ctx.stroke();

  if (MINE_CELLS.has(arc.fromCellId)) {
    ctx.beginPath();
    ctx.arc(from.x, from.y, 6.8, 0, Math.PI * 2);
    ctx.strokeStyle = `rgba(${MINE_RING_RGB}, 0.88)`;
    ctx.lineWidth = 1.6;
    ctx.stroke();
  }

  // Layer 4: 허브 외곽 수용 포트 칼라 + 패킷 도착 동기화 충격파 리플
  ctx.beginPath();
  ctx.arc(to.x, to.y, isTrace ? 4.6 : 3.4, 0, Math.PI * 2);
  ctx.strokeStyle = `rgba(${coreRgb}, ${isTrace ? 0.78 : 0.48})`;
  ctx.lineWidth = 1.3;
  ctx.stroke();

  ctx.beginPath();
  ctx.arc(to.x, to.y, isTrace ? 2.2 : 1.6, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${coreRgb}, ${isTrace ? 0.95 : 0.76})`;
  ctx.fill();

  const impactWave = (phase * packetCount) % 1;
  const shockRadius = 3.5 + impactWave * (8.5 + burst * 5.0);
  const shockAlpha = Math.pow(1 - impactWave, 1.3) * (isTrace ? 0.65 : 0.4 + burst * 0.28);
  ctx.beginPath();
  ctx.arc(to.x, to.y, shockRadius, 0, Math.PI * 2);
  ctx.strokeStyle = `rgba(${coreRgb}, ${shockAlpha.toFixed(3)})`;
  ctx.lineWidth = 1.2;
  ctx.stroke();
}

export function FlowCanvas({ arcs, trace, paused = false }: FlowCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const flows = useMemo(() => {
    if (!trace) return arcs;
    const burstLookup = new Map<string, { burst?: number; burstAtMs?: number }>();
    for (const arc of arcs) {
      if (arc.burst !== undefined || arc.burstAtMs !== undefined) {
        burstLookup.set(arc.fromCellId, { burst: arc.burst, burstAtMs: arc.burstAtMs });
      }
    }
    return trace.flows.map(
      (flow): FlowArc => {
        const inherited = burstLookup.get(flow.from_cell);
        return {
          fromCellId: flow.from_cell,
          weight: flow.weight,
          speedMs: flow.speed_ms,
          polarity: flow.polarity,
          trace: true,
          ...(inherited ?? {}),
        };
      },
    );
  }, [trace, arcs]);

  const arcsRef = useRef(flows);
  arcsRef.current = flows;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let raf = 0;
    let disposed = false;
    let lastFrameMs: number | null = null;
    const phaseByCell = new Map<string, number>();
    const burstByCell = new Map<string, BurstState>();
    const geometry: GeometryCache = {
      dirty: true,
      lastMeasureMs: -Infinity,
      hubEl: null,
      hubRect: null,
      topBarEl: null,
      topBarRect: null,
      cellEls: new Map(),
      cellRects: new Map(),
    };

    const resize = (): void => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.floor(window.innerWidth * dpr);
      canvas.height = Math.floor(window.innerHeight * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      geometry.dirty = true;
    };
    resize();
    window.addEventListener("resize", resize);

    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(() => {
        geometry.dirty = true;
      });
      observer.observe(document.body);
    }

    const draw = (t: number): void => {
      if (disposed) return;
      const dt = lastFrameMs === null ? 0 : Math.min(64, Math.max(0, t - lastFrameMs));
      lastFrameMs = t;

      const w = window.innerWidth;
      const h = window.innerHeight;
      ctx.clearRect(0, 0, w, h);

      const currentArcs = arcsRef.current;
      if (!syncGeometryCache(geometry, currentArcs, t) || !geometry.hubRect) {
        raf = requestAnimationFrame(draw);
        return;
      }

      const hubRect = geometry.hubRect;
      const hubCenter: Point2D = {
        x: hubRect.left + hubRect.width * HUB_ANCHOR_BIAS,
        y: hubRect.top + hubRect.height * HUB_ANCHOR_BIAS,
      };
      const isLocked = currentArcs.some((arc) => arc.trace === true);

      drawHubTargetingFrame(ctx, hubRect, isLocked, t);

      ctx.save();
      ctx.globalCompositeOperation = "lighter";
      for (const arc of currentArcs) {
        const cellRect = geometry.cellRects.get(arc.fromCellId);
        if (!cellRect) continue;

        const burst = resolveArcBurst(arc, t, dt, burstByCell);
        const baseSpeed = Math.max(220, arc.speedMs || 900);
        const effectiveSpeed = baseSpeed / (1 + burst * 0.45);
        const prevPhase = phaseByCell.get(arc.fromCellId) ?? fnvSeed(arc.fromCellId);
        const nextPhase = (prevPhase + dt / effectiveSpeed) % 1;
        phaseByCell.set(arc.fromCellId, nextPhase);

        drawFlowArc(ctx, arc, cellRect, hubRect, hubCenter, nextPhase, burst);
      }
      ctx.restore();

      // 허브 내부 및 상단 상태바 영역은 절대 선/입자가 침범하지 않도록 source-over 후처리 clearRect
      ctx.globalCompositeOperation = "source-over";
      ctx.clearRect(
        hubRect.left + 1,
        hubRect.top + 1,
        Math.max(0, hubRect.width - 2),
        Math.max(0, hubRect.height - 2),
      );
      const tb = geometry.topBarRect;
      if (tb && tb.width > 0 && tb.height > 0) {
        ctx.clearRect(tb.left, tb.top, tb.width, tb.height);
      }

      raf = requestAnimationFrame(draw);
    };

    if (!paused) raf = requestAnimationFrame(draw);

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      observer?.disconnect();
      window.removeEventListener("resize", resize);
    };
  }, [paused]);

  return <canvas ref={canvasRef} className="flow-canvas" data-testid="flow-canvas" />;
}
