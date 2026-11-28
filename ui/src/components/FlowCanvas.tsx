/**
 * 단일 <canvas> 홀로그램 Skyway Cubic Bezier 흐름선 오버레이 (Wave 10).
 * - 외곽 VERIFIED/VERIFIED_LIVE 셀에서 출발해 중앙 [data-testid="convergence-orb"] 단 하나의 코어로 수렴한다.
 * - ERROR 셀 및 미검증 스트림은 Dual-Layer 게이트로 도관·입자·에미터·충격파를 0개 차단한다.
 * - Vivid Green(0, 230, 118) / Vivid Red(255, 23, 68) 4레이어 발광 도관 + 5~8개 테이퍼 혜성 패킷 + 오프셋 충격파 + 양반구 강착 글로우.
 * - Stage A(source-over clearRect) + Stage B(destination-out 0.76 스크림) 외과적 가독성 마스크로 Zone 2 하늘길을 보존한다.
 */

import { useEffect, useMemo, useRef } from "react";
import type { TraceResponse } from "../api/types";
import { MINE_CELLS } from "../data/cells";

export type CellCollectionStatus = "VERIFIED_LIVE" | "VERIFIED" | "ERROR";

export function isVerifiedStatus(status?: string | null): boolean {
  return status === "VERIFIED_LIVE" || status === "VERIFIED";
}

export interface FlowArc {
  fromCellId: string;
  /** 굵기 배율 (∝ U). */
  weight: number;
  /** 지속시간 ms (∝ 1/V5m). */
  speedMs: number;
  /** 극성 [-1.0, +1.0]. */
  polarity: number;
  /** 서버/클라이언트 검증 상태: "VERIFIED_LIVE" | "VERIFIED" 이외의 오류 상태는 0 FX 차단. */
  collectionStatus?: CellCollectionStatus;
  /** 명시적 검증 불리언 (false이면 0 FX 차단). */
  verified?: boolean;
  /** 역추적 아크 여부. */
  trace?: boolean;
  /** 버스트 강도 [0..1]. */
  burst?: number;
  /** 버스트 발생 시각 ms. */
  burstAtMs?: number;
}

export interface FlowCanvasProps {
  arcs?: FlowArc[];
  signalFlows?: FlowArc[];
  trace?: TraceResponse | null;
  /** 디버그/테스트용: rAF 정지 플래그. */
  paused?: boolean;
}

interface Point2D {
  x: number;
  y: number;
}

interface ConvergenceTarget {
  x: number;
  y: number;
  radius: number;
  isFallback: boolean;
}

interface BurstState {
  strength: number;
  anchorMs: number;
}

interface ShockwaveRing {
  bornMs: number;
  durationMs: number;
  polarity: "bull" | "bear";
  strength: number;
  maxRadius: number;
}

interface GeometryCache {
  dirty: boolean;
  lastMeasureMs: number;
  hubEl: HTMLElement | null;
  hubRect: DOMRect | null;
  coreEl: HTMLElement | null;
  coreRect: DOMRect | null;
  orbEl: HTMLElement | null;
  orbReadoutEl: HTMLElement | null;
  orbReadoutRect: DOMRect | null;
  target: ConvergenceTarget | null;
  hasConvergenceCore: boolean;
  topBarEl: HTMLElement | null;
  topBarRect: DOMRect | null;
  shieldEls: HTMLElement[];
  shieldRects: DOMRect[];
  textMaskEls: HTMLElement[];
  textMaskRects: DOMRect[];
  cellEls: Map<string, HTMLElement>;
  cellRects: Map<string, DOMRect>;
  cellErrorFlags: Map<string, boolean>;
}

const HUB_ANCHOR_BIAS = 0.5;
const GEOMETRY_REFRESH_MS = 500;
const BURST_DECAY_MS = 4500;
const MAX_SHOCKWAVES = 24;

const BULL_CORE_RGB = "0, 230, 118";
const BULL_GLOW_RGB = "0, 230, 118";
const BEAR_CORE_RGB = "255, 23, 68";
const BEAR_GLOW_RGB = "255, 23, 68";
const NEUTRAL_WHITE_RGB = "255, 255, 255";
const LOCKED_BLUE_RGB = "41, 121, 255";

const SHIELD_SELECTORS = [
  '[data-testid="account-summary-strip"]',
  '[data-testid="global-money-flow-strip"]',
  '[data-testid="hub-mode-switcher"]',
  '[data-testid="decision-desk"]',
  '[data-testid="kospi-prime-picks"]',
  '[data-testid="manual-order-window"]',
  ".jarvis-card",
  ".hub-tabs",
  ".sector-banner",
  ".sector-candidates",
  ".cockpit-lower-grid",
  '[data-testid="tab-situation"]',
  '[data-testid="tab-scorecard"]',
  '[data-testid="tab-health"]',
  '[data-testid="tab-breaking"]',
  '[data-testid="tab-holdings"]',
].join(", ");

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

/** 3차 베지어 곡선 위의 좌표를 계산한다. */
function cubicPoint(
  p0: Point2D,
  c1: Point2D,
  c2: Point2D,
  p3: Point2D,
  t: number,
): Point2D {
  const u = 1 - t;
  const uu = u * u;
  const tt = t * t;
  const uuu = uu * u;
  const ttt = tt * t;
  return {
    x: uuu * p0.x + 3 * uu * t * c1.x + 3 * u * tt * c2.x + ttt * p3.x,
    y: uuu * p0.y + 3 * uu * t * c1.y + 3 * u * tt * c2.y + ttt * p3.y,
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

/** 셀 ID 뒤 번호로 같은 창의 아크 도착 각도와 곡률 팬(fan)을 결정론적으로 분산한다. */
function cellSlotIndex(cellId: string): number {
  const match = /-(\d+)$/.exec(cellId);
  if (match) return Number.parseInt(match[1], 10);
  return Math.max(1, Math.min(10, Math.round(fnvSeed(cellId) * 10)));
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

/** 단일 수렴 오브 중심 타깃 좌표를 결정한다. */
function resolveConvergenceTarget(
  orbRect: DOMRect | null,
  coreRect: DOMRect | null,
  hubRect: DOMRect,
): ConvergenceTarget {
  if (orbRect && orbRect.width >= 16 && orbRect.height >= 16) {
    return {
      x: orbRect.left + orbRect.width * 0.5,
      y: orbRect.top + orbRect.height * 0.5,
      radius: Math.min(orbRect.width, orbRect.height) * 0.5,
      isFallback: false,
    };
  }
  if (coreRect && coreRect.width >= 16 && coreRect.height >= 16) {
    return {
      x: coreRect.left + coreRect.width * 0.5,
      y: coreRect.top + coreRect.height * 0.5,
      radius: Math.min(74, Math.max(36, Math.min(coreRect.width, coreRect.height) * 0.38)),
      isFallback: false,
    };
  }
  return {
    x: hubRect.left + hubRect.width * 0.5,
    y: hubRect.top + Math.min(210, Math.max(120, hubRect.height * 0.23)),
    radius: 44,
    isFallback: true,
  };
}

/** Zone 3 카드 마스크에 잘리지 않도록 레일-허브 거터와 Zone 2 하늘길을 경유하는 3차 베지어 제어점을 계산한다. */
function computeSkywayCubic(
  arc: FlowArc,
  cellRect: DOMRect,
  hubRect: DOMRect,
  target: ConvergenceTarget,
): { p0: Point2D; c1: Point2D; c2: Point2D; p3: Point2D } {
  const p0 = dockPointOnRect(cellRect, target, 1);
  const cellCenterX = cellRect.left + cellRect.width * 0.5;
  const sideSign = cellCenterX < target.x ? -1 : 1;

  const slotIdx = cellSlotIndex(arc.fromCellId);
  const slotNorm = (slotIdx - 5.5) / 4.5;

  const entryAngle = sideSign < 0
    ? Math.PI + slotNorm * 0.52
    : -slotNorm * 0.52;
  const coreAttachR = 6;
  const p3: Point2D = {
    x: target.x + Math.cos(entryAngle) * coreAttachR,
    y: target.y + Math.sin(entryAngle) * coreAttachR,
  };

  const gutterX = sideSign < 0 ? hubRect.left - 8 : hubRect.right + 8;
  const verticalLift = Math.max(0, p0.y - (target.y + 36));
  const downwardDrop = Math.max(0, target.y - 36 - p0.y);
  const c1: Point2D = {
    x: p0.x + (gutterX - p0.x) * 0.86 + sideSign * slotNorm * 16,
    y: p0.y - verticalLift * 0.64 + downwardDrop * 0.64 + slotNorm * 20,
  };
  const c2: Point2D = {
    x: target.x + sideSign * Math.max(92, Math.abs(p0.x - target.x) * 0.34),
    y: target.y + slotNorm * 32 - (verticalLift > 80 ? 22 : 0) + (downwardDrop > 80 ? 18 : 0),
  };

  return { p0, c1, c2, p3 };
}

/** 60fps 지오메트리 캐시를 갱신한다. 변경/만료가 없으면 DOM 조회를 전혀 수행하지 않는다. */
function syncGeometryCache(
  cache: GeometryCache,
  currentArcs: FlowArc[],
  t: number,
): boolean {
  const needsCell = currentArcs.some((arc) => !cache.cellRects.has(arc.fromCellId));
  if (
    !cache.dirty &&
    !needsCell &&
    cache.hubRect &&
    cache.target &&
    t - cache.lastMeasureMs < GEOMETRY_REFRESH_MS
  ) {
    return true;
  }

  if (!cache.hubEl || !cache.hubEl.isConnected) {
    cache.hubEl = document.querySelector<HTMLElement>("[data-hub-anchor]");
  }
  if (!cache.hubEl) {
    cache.hubRect = null;
    cache.target = null;
    return false;
  }
  const nextHubRect = cache.hubEl.getBoundingClientRect();
  if (nextHubRect.width < 10 || nextHubRect.height < 10) {
    cache.hubRect = null;
    cache.target = null;
    return false;
  }
  cache.hubRect = nextHubRect;

  if (!cache.coreEl || !cache.coreEl.isConnected) {
    cache.coreEl = document.querySelector<HTMLElement>('[data-testid="signal-convergence-core"]');
  }
  cache.coreRect = cache.coreEl ? cache.coreEl.getBoundingClientRect() : null;

  if (!cache.orbEl || !cache.orbEl.isConnected) {
    cache.orbEl = document.querySelector<HTMLElement>('[data-testid="convergence-orb"]');
  }
  const orbRect = cache.orbEl ? cache.orbEl.getBoundingClientRect() : null;

  if (!cache.orbReadoutEl || !cache.orbReadoutEl.isConnected) {
    cache.orbReadoutEl = document.querySelector<HTMLElement>('[data-testid="convergence-orb-readout"]');
  }
  cache.orbReadoutRect = cache.orbReadoutEl ? cache.orbReadoutEl.getBoundingClientRect() : null;

  cache.hasConvergenceCore = Boolean(
    (cache.coreEl && cache.coreEl.isConnected) || (cache.orbEl && cache.orbEl.isConnected),
  );
  cache.target = resolveConvergenceTarget(orbRect, cache.coreRect, nextHubRect);

  if (!cache.topBarEl || !cache.topBarEl.isConnected) {
    cache.topBarEl = document.querySelector<HTMLElement>('[data-testid="top-bar"]');
  }
  cache.topBarRect = cache.topBarEl ? cache.topBarEl.getBoundingClientRect() : null;

  cache.shieldEls = Array.from(document.querySelectorAll<HTMLElement>(SHIELD_SELECTORS));
  cache.shieldRects = cache.shieldEls.map((el) => el.getBoundingClientRect());

  cache.textMaskEls = Array.from(document.querySelectorAll<HTMLElement>('[data-flow-mask="text"]'));
  cache.textMaskRects = cache.textMaskEls.map((el) => el.getBoundingClientRect());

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
        cache.cellErrorFlags.delete(arc.fromCellId);
        continue;
      }
    }
    cache.cellRects.set(arc.fromCellId, el.getBoundingClientRect());
    cache.cellErrorFlags.set(arc.fromCellId, el.getAttribute("data-cell-status") === "error");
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

interface PolarityStyle {
  kind: "bull" | "bear" | "neutral";
  coreRgb: string;
  glowRgb: string;
  energyScale: number;
  isSubtleMacro: boolean;
}

function classifyArcPolarity(arc: FlowArc): PolarityStyle {
  const isMine = MINE_CELLS.has(arc.fromCellId);
  if (isMine || arc.polarity <= -0.15) {
    return {
      kind: "bear",
      coreRgb: BEAR_CORE_RGB,
      glowRgb: BEAR_GLOW_RGB,
      energyScale: 1.0,
      isSubtleMacro: false,
    };
  }
  if (arc.polarity >= 0.15) {
    return {
      kind: "bull",
      coreRgb: BULL_CORE_RGB,
      glowRgb: BULL_GLOW_RGB,
      energyScale: 1.0,
      isSubtleMacro: false,
    };
  }
  if (arc.polarity > 0.02) {
    return {
      kind: "bull",
      coreRgb: BULL_CORE_RGB,
      glowRgb: BULL_GLOW_RGB,
      energyScale: 0.42,
      isSubtleMacro: true,
    };
  }
  if (arc.polarity < -0.02) {
    return {
      kind: "bear",
      coreRgb: BEAR_CORE_RGB,
      glowRgb: BEAR_GLOW_RGB,
      energyScale: 0.42,
      isSubtleMacro: true,
    };
  }
  return {
    kind: "neutral",
    coreRgb: NEUTRAL_WHITE_RGB,
    glowRgb: NEUTRAL_WHITE_RGB,
    energyScale: 0.26,
    isSubtleMacro: true,
  };
}

/** 3차 베지어 경로를 Canvas2D 패스에 기록한다. */
function traceCubicPath(
  ctx: CanvasRenderingContext2D,
  p0: Point2D,
  c1: Point2D,
  c2: Point2D,
  p3: Point2D,
): void {
  ctx.beginPath();
  ctx.moveTo(p0.x, p0.y);
  ctx.bezierCurveTo(c1.x, c1.y, c2.x, c2.y, p3.x, p3.y);
}

/** White-hot 방사형 그라데이션 플라즈마 혜성 + 9단 테이퍼 꼬리를 그린다. */
function drawPlasmaComet(
  ctx: CanvasRenderingContext2D,
  p0: Point2D,
  c1: Point2D,
  c2: Point2D,
  p3: Point2D,
  headU: number,
  travelSign: number,
  style: PolarityStyle,
  isTrace: boolean,
  burst: number,
): void {
  const tailSegments = 9;
  const headR = (isTrace ? 3.6 : 2.9) * (1 + burst * 0.4) * (style.isSubtleMacro ? 0.6 : 1.0);

  for (let seg = tailSegments; seg >= 1; seg--) {
    const uSeg = headU - travelSign * seg * 0.021;
    if (uSeg < 0 || uSeg > 1) continue;
    const pt = cubicPoint(p0, c1, c2, p3, uSeg);
    const ratio = 1 - seg / 10;
    const rSeg = Math.max(0.75, headR * ratio * 0.92);
    const alphaSeg = (0.78 + burst * 0.18) * Math.pow(ratio, 1.35) * style.energyScale;
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, rSeg, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${style.glowRgb}, ${alphaSeg.toFixed(3)})`;
    ctx.fill();
  }

  const headPt = cubicPoint(p0, c1, c2, p3, headU);
  const haloR = headR * (3.2 + burst * 0.9);
  if (typeof ctx.createRadialGradient === "function") {
    const grad = ctx.createRadialGradient(headPt.x, headPt.y, 0, headPt.x, headPt.y, haloR);
    grad.addColorStop(0, `rgba(255, 255, 255, ${(0.98 * (style.isSubtleMacro ? 0.65 : 1)).toFixed(3)})`);
    grad.addColorStop(0.3, `rgba(${style.coreRgb}, ${(0.92 * style.energyScale).toFixed(3)})`);
    grad.addColorStop(0.68, `rgba(${style.glowRgb}, ${(0.34 * style.energyScale).toFixed(3)})`);
    grad.addColorStop(1, `rgba(${style.glowRgb}, 0)`);
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, haloR, 0, Math.PI * 2);
    ctx.fillStyle = grad;
    ctx.fill();
  } else {
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, headR, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${style.coreRgb}, 0.9)`;
    ctx.fill();
  }
}

/** 단일 아크의 4-Layer 도관 + 5~8개 혜성 패킷 + 출발 에미터 비콘을 그린다. */
function drawSkywayFlowArc(
  ctx: CanvasRenderingContext2D,
  arc: FlowArc,
  cellRect: DOMRect,
  hubRect: DOMRect,
  target: ConvergenceTarget,
  phase: number,
  burst: number,
  style: PolarityStyle,
): void {
  if (cellRect.width < 2 || cellRect.height < 2) return;

  const { p0, c1, c2, p3 } = computeSkywayCubic(arc, cellRect, hubRect, target);
  const isTrace = arc.trace === true;
  const safeWeight = Math.max(0, Number.isFinite(arc.weight) ? arc.weight : 0);
  const w =
    Math.max(1.8, Math.min(4.8, 1.6 + safeWeight * 0.42 + burst * 1.2)) *
    (isTrace ? 1.22 : 1.0) *
    (style.isSubtleMacro ? 0.62 : 1.0);
  const direction = isTrace ? -1 : 1;

  // Layer 1A: Wide Outer Plasma Aura
  traceCubicPath(ctx, p0, c1, c2, p3);
  ctx.lineWidth = w * 4.2 + burst * 6.0;
  ctx.strokeStyle = `rgba(${style.glowRgb}, ${Math.min(0.46, (0.16 + burst * 0.18 + (isTrace ? 0.08 : 0)) * style.energyScale).toFixed(3)})`;
  ctx.stroke();

  // Layer 1B: Energized Mid-Sheath
  traceCubicPath(ctx, p0, c1, c2, p3);
  ctx.lineWidth = w * 2.1 + burst * 2.4;
  ctx.strokeStyle = `rgba(${style.coreRgb}, ${Math.min(0.78, (0.38 + burst * 0.24 + (isTrace ? 0.1 : 0)) * style.energyScale).toFixed(3)})`;
  ctx.stroke();

  // Layer 1C: Crisp Core Filament
  traceCubicPath(ctx, p0, c1, c2, p3);
  ctx.lineWidth = w;
  ctx.strokeStyle = `rgba(${style.coreRgb}, ${Math.min(0.98, (0.86 + burst * 0.12) * style.energyScale).toFixed(3)})`;
  ctx.stroke();

  // Layer 1D: White-Hot Current Shimmer
  traceCubicPath(ctx, p0, c1, c2, p3);
  ctx.lineWidth = Math.max(1.1, w * 0.52);
  ctx.strokeStyle = `rgba(255, 255, 255, ${Math.min(0.88, (0.52 + burst * 0.32) * style.energyScale).toFixed(3)})`;
  ctx.setLineDash([14, 10]);
  ctx.lineDashOffset = -direction * phase * 72;
  ctx.stroke();
  ctx.setLineDash([]);

  // Layer 2: 5~8개 고에너지 플라즈마 혜성 (미세 매크로/중립은 2개)
  const packetCount = style.isSubtleMacro
    ? 2
    : Math.min(8, Math.max(5, 5 + Math.floor(safeWeight / 2) + (burst > 0.3 ? 2 : 0) + (isTrace ? 1 : 0)));
  for (let p = 0; p < packetCount; p++) {
    const pPhase = (phase + p / packetCount) % 1;
    const headU = isTrace ? 1 - pPhase : pPhase;
    drawPlasmaComet(ctx, p0, c1, c2, p3, headU, direction, style, isTrace, burst);
  }

  // Layer 3: 출발 셀 에미터 + 확장 펄스 비콘 + 지뢰 이중 링
  ctx.beginPath();
  ctx.arc(p0.x, p0.y, 2.4, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${style.coreRgb}, ${(0.92 * style.energyScale).toFixed(3)})`;
  ctx.fill();

  const beaconWave = (phase * 2) % 1;
  const beaconRadius = 3.2 + beaconWave * (9.5 + burst * 6.0);
  const beaconAlpha = (1 - beaconWave) * (0.58 + burst * 0.28) * style.energyScale;
  ctx.beginPath();
  ctx.arc(p0.x, p0.y, beaconRadius, 0, Math.PI * 2);
  ctx.strokeStyle = `rgba(${style.glowRgb}, ${beaconAlpha.toFixed(3)})`;
  ctx.lineWidth = 1.35;
  ctx.stroke();

  if (MINE_CELLS.has(arc.fromCellId)) {
    ctx.beginPath();
    ctx.arc(p0.x, p0.y, 8.0, 0, Math.PI * 2);
    ctx.strokeStyle = `rgba(${BEAR_CORE_RGB}, 0.92)`;
    ctx.lineWidth = 1.8;
    ctx.stroke();
  }
}

/** Layer 4: 단일 수렴 오브 중심 충격파 링 & 좌(Green)/우(Red) 반구 강착 글로우를 그린다. */
function drawOrbShockwavesAndAccretion(
  ctx: CanvasRenderingContext2D,
  target: ConvergenceTarget,
  shockwaves: ShockwaveRing[],
  bullEnergy: number,
  bearEnergy: number,
  t: number,
): void {
  for (let i = shockwaves.length - 1; i >= 0; i--) {
    const ring = shockwaves[i];
    const progress = (t - ring.bornMs) / ring.durationMs;
    if (progress >= 1) {
      shockwaves.splice(i, 1);
      continue;
    }
    if (progress < 0) continue;

    const ease = 1 - Math.pow(1 - progress, 3);
    const r = 8 + ease * Math.max(4, ring.maxRadius - 8);
    const alpha = Math.pow(1 - progress, 1.35) * 0.78 * ring.strength;
    const lineWidth = Math.max(0.8, (3.4 - 2.1 * progress) * (0.8 + 0.5 * ring.strength));
    const rgb = ring.polarity === "bull" ? BULL_CORE_RGB : BEAR_CORE_RGB;

    ctx.beginPath();
    ctx.arc(target.x, target.y, r, 0, Math.PI * 2);
    ctx.strokeStyle = `rgba(${rgb}, ${alpha.toFixed(3)})`;
    ctx.lineWidth = lineWidth;
    ctx.stroke();
  }

  const accretionR = Math.max(18, target.radius * 0.96);
  const drawHemisphere = (
    rgb: string,
    energy: number,
    startAngle: number,
    endAngle: number,
  ): void => {
    const scale = Math.min(1, energy);
    if (scale <= 0.01) return;

    if (typeof ctx.createRadialGradient === "function") {
      const grad = ctx.createRadialGradient(
        target.x,
        target.y,
        accretionR * 0.3,
        target.x,
        target.y,
        accretionR * 1.15,
      );
      grad.addColorStop(0, `rgba(${rgb}, ${(0.24 * scale).toFixed(3)})`);
      grad.addColorStop(0.65, `rgba(${rgb}, ${(0.14 * scale).toFixed(3)})`);
      grad.addColorStop(1, `rgba(${rgb}, 0)`);
      ctx.beginPath();
      ctx.moveTo(target.x, target.y);
      ctx.arc(target.x, target.y, accretionR * 1.15, startAngle, endAngle);
      ctx.closePath();
      ctx.fillStyle = grad;
      ctx.fill();
    }

    ctx.beginPath();
    ctx.arc(target.x, target.y, accretionR, startAngle, endAngle);
    ctx.strokeStyle = `rgba(${rgb}, ${(0.72 * scale).toFixed(3)})`;
    ctx.lineWidth = 2.6 * (0.65 + 0.35 * scale);
    ctx.stroke();
  };

  drawHemisphere(BULL_CORE_RGB, bullEnergy, 0.55 * Math.PI, 1.45 * Math.PI);
  drawHemisphere(BEAR_CORE_RGB, bearEnergy, -0.45 * Math.PI, 0.45 * Math.PI);
}

/** Stage A (source-over clearRect) + Stage B (destination-out 0.76 스크림) 외과적 가독성 마스크. */
function applySurgicalReadabilityMasks(
  ctx: CanvasRenderingContext2D,
  geometry: GeometryCache,
): void {
  ctx.globalCompositeOperation = "source-over";

  const tb = geometry.topBarRect;
  if (tb && tb.width > 0 && tb.height > 0) {
    ctx.clearRect(tb.left, tb.top, tb.width, tb.height);
  }

  if (!geometry.hasConvergenceCore && geometry.hubRect) {
    const hub = geometry.hubRect;
    ctx.clearRect(
      hub.left + 1,
      hub.top + 1,
      Math.max(0, hub.width - 2),
      Math.max(0, hub.height - 2),
    );
    return;
  }

  const inset = 2;
  for (const r of geometry.shieldRects) {
    const cw = Math.max(0, r.width - inset * 2);
    const ch = Math.max(0, r.height - inset * 2);
    if (cw > 0 && ch > 0) {
      ctx.clearRect(r.left + inset, r.top + inset, cw, ch);
    }
  }

  if (geometry.textMaskRects.length > 0 || geometry.orbReadoutRect) {
    ctx.globalCompositeOperation = "destination-out";
    ctx.fillStyle = "rgba(0, 0, 0, 0.76)";

    for (const r of geometry.textMaskRects) {
      if (r.width > 0 && r.height > 0 && typeof ctx.fillRect === "function") {
        ctx.fillRect(r.left, r.top, r.width, r.height);
      }
    }

    const rr = geometry.orbReadoutRect;
    if (rr && rr.width > 0 && rr.height > 0) {
      const cx = rr.left + rr.width * 0.5;
      const cy = rr.top + rr.height * 0.5;
      const rad = Math.min(28, Math.min(rr.width, rr.height) * 0.42);
      ctx.beginPath();
      ctx.arc(cx, cy, rad, 0, Math.PI * 2);
      ctx.fill();
    }

    ctx.globalCompositeOperation = "source-over";
  }
}

type OptionalTraceFlowTruthKeys = "collection_status" | "collectionStatus" | "verified";

type TraceFlowWithTruth = Omit<
  TraceResponse["flows"][number],
  Extract<keyof TraceResponse["flows"][number], OptionalTraceFlowTruthKeys>
> & {
  collection_status?: CellCollectionStatus | string | null;
  collectionStatus?: CellCollectionStatus | string | null;
  verified?: boolean;
};

function normalizeFlowStatus(
  status?: string | null,
): CellCollectionStatus | undefined {
  if (status == null || status === "") return undefined;
  if (status === "VERIFIED_LIVE" || status === "VERIFIED") return status;
  return "ERROR";
}

export function FlowCanvas({ arcs, signalFlows, trace, paused = false }: FlowCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const drawStaticRef = useRef<(() => void) | null>(null);
  const geometryDirtyRef = useRef<(() => void) | null>(null);

  const flows = useMemo(() => {
    const baseArcs = signalFlows ?? arcs ?? [];
    if (!trace) return baseArcs;
    const inheritedLookup = new Map<
      string,
      Pick<FlowArc, "burst" | "burstAtMs" | "collectionStatus" | "verified">
    >();
    for (const arc of baseArcs) {
      inheritedLookup.set(arc.fromCellId, {
        burst: arc.burst,
        burstAtMs: arc.burstAtMs,
        collectionStatus: arc.collectionStatus,
        verified: arc.verified,
      });
    }
    return trace.flows.map((flow): FlowArc => {
      const rawFlow = flow as TraceFlowWithTruth;
      const inherited = inheritedLookup.get(flow.from_cell);
      const rawStatus = rawFlow.collectionStatus ?? rawFlow.collection_status;
      return {
        fromCellId: flow.from_cell,
        weight: flow.weight,
        speedMs: flow.speed_ms,
        polarity: flow.polarity,
        trace: true,
        burst: inherited?.burst,
        burstAtMs: inherited?.burstAtMs,
        collectionStatus: normalizeFlowStatus(rawStatus) ?? inherited?.collectionStatus,
        verified: rawFlow.verified ?? inherited?.verified,
      };
    });
  }, [trace, arcs, signalFlows]);

  const arcsRef = useRef(flows);
  arcsRef.current = flows;

  useEffect(() => {
    geometryDirtyRef.current?.();
    if (!paused) {
      drawStaticRef.current?.();
    }
  }, [flows, paused]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const reducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true;

    let raf = 0;
    let disposed = false;
    let lastFrameMs: number | null = null;
    const phaseByCell = new Map<string, number>();
    const burstByCell = new Map<string, BurstState>();
    const prevReportedBurstByCell = new Map<string, number>();
    const lastRippleAtByPolarity = { bull: -Infinity, bear: -Infinity };
    const shockwaves: ShockwaveRing[] = [];

    const geometry: GeometryCache = {
      dirty: true,
      lastMeasureMs: -Infinity,
      hubEl: null,
      hubRect: null,
      coreEl: null,
      coreRect: null,
      orbEl: null,
      orbReadoutEl: null,
      orbReadoutRect: null,
      target: null,
      hasConvergenceCore: false,
      topBarEl: null,
      topBarRect: null,
      shieldEls: [],
      shieldRects: [],
      textMaskEls: [],
      textMaskRects: [],
      cellEls: new Map(),
      cellRects: new Map(),
      cellErrorFlags: new Map(),
    };

    const pushShockwave = (ring: ShockwaveRing): void => {
      if (shockwaves.length >= MAX_SHOCKWAVES) {
        shockwaves.shift();
      }
      shockwaves.push(ring);
    };

    geometryDirtyRef.current = () => {
      geometry.dirty = true;
    };

    const renderFrame = (t: number, staticSnapshot: boolean): void => {
      if (disposed) return;
      const dt = staticSnapshot
        ? 0
        : lastFrameMs === null
          ? 0
          : Math.min(64, Math.max(0, t - lastFrameMs));
      lastFrameMs = t;

      const w = window.innerWidth;
      const h = window.innerHeight;
      ctx.clearRect(0, 0, w, h);

      const currentArcs = arcsRef.current;
      if (!syncGeometryCache(geometry, currentArcs, t) || !geometry.hubRect || !geometry.target) {
        if (!staticSnapshot && !reducedMotion) {
          raf = requestAnimationFrame(drawLoop);
        }
        return;
      }

      const hubRect = geometry.hubRect;
      const target = geometry.target;
      const isLocked = currentArcs.some(
        (arc) =>
          arc.trace === true &&
          (arc.collectionStatus === undefined || isVerifiedStatus(arc.collectionStatus)) &&
          arc.verified !== false &&
          geometry.cellErrorFlags.get(arc.fromCellId) !== true,
      );

      drawHubTargetingFrame(ctx, hubRect, isLocked, t);

      let bullEnergy = 0;
      let bearEnergy = 0;

      ctx.save();
      ctx.globalCompositeOperation = "lighter";
      ctx.lineCap = "round";

      for (const arc of currentArcs) {
        // Dual-Layer ERROR Suppression Gate
        if (
          (arc.collectionStatus !== undefined && !isVerifiedStatus(arc.collectionStatus)) ||
          arc.verified === false ||
          geometry.cellErrorFlags.get(arc.fromCellId) === true
        ) {
          continue;
        }

        const cellRect = geometry.cellRects.get(arc.fromCellId);
        if (!cellRect) continue;

        const style = classifyArcPolarity(arc);
        const burst = resolveArcBurst(arc, t, dt, burstByCell);
        const baseSpeed = Math.max(
          style.isSubtleMacro ? 380 : 260,
          (arc.speedMs || (style.isSubtleMacro ? 950 : 820)) /
            (style.isSubtleMacro ? 1.0 : 1.35 + burst * 0.75),
        );
        const prevPhase = phaseByCell.get(arc.fromCellId) ?? fnvSeed(arc.fromCellId);
        const nextPhase = staticSnapshot ? 0.5 : (prevPhase + dt / baseSpeed) % 1;
        if (!staticSnapshot) {
          phaseByCell.set(arc.fromCellId, nextPhase);
        }

        if (!style.isSubtleMacro && (style.kind === "bull" || style.kind === "bear")) {
          const prevReported = prevReportedBurstByCell.get(arc.fromCellId) ?? 0;
          if (!staticSnapshot && burst > prevReported + 0.15) {
            pushShockwave({
              bornMs: t,
              durationMs: 960,
              polarity: style.kind,
              strength: Math.max(0.65, burst),
              maxRadius: target.radius * 1.95,
            });
            pushShockwave({
              bornMs: t + 135,
              durationMs: 960,
              polarity: style.kind,
              strength: Math.max(0.5, burst * 0.85),
              maxRadius: target.radius * 1.55,
            });
          }
          prevReportedBurstByCell.set(arc.fromCellId, burst);

          if (!staticSnapshot && dt > 0 && nextPhase < prevPhase) {
            if (t - lastRippleAtByPolarity[style.kind] >= 180) {
              lastRippleAtByPolarity[style.kind] = t;
              pushShockwave({
                bornMs: t,
                durationMs: 720,
                polarity: style.kind,
                strength: 0.52,
                maxRadius: target.radius * 1.38,
              });
            }
          }
        }

        if (style.kind === "bull") {
          bullEnergy += (0.28 + burst * 0.45) * style.energyScale;
        } else if (style.kind === "bear") {
          bearEnergy += (0.28 + burst * 0.45) * style.energyScale;
        }

        drawSkywayFlowArc(ctx, arc, cellRect, hubRect, target, nextPhase, burst, style);
      }

      drawOrbShockwavesAndAccretion(ctx, target, shockwaves, bullEnergy, bearEnergy, t);
      ctx.restore();

      applySurgicalReadabilityMasks(ctx, geometry);

      if (!staticSnapshot && !reducedMotion) {
        raf = requestAnimationFrame(drawLoop);
      }
    };

    const drawLoop = (t: number): void => {
      renderFrame(t, false);
    };

    drawStaticRef.current = () => {
      if (reducedMotion && !paused) {
        renderFrame(performance.now(), true);
      }
    };

    const applyCanvasSize = (redrawStatic: boolean): void => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.floor(window.innerWidth * dpr);
      canvas.height = Math.floor(window.innerHeight * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      geometry.dirty = true;
      if (redrawStatic && reducedMotion && !paused) {
        renderFrame(performance.now(), true);
      }
    };
    const handleWindowResize = (): void => applyCanvasSize(true);
    applyCanvasSize(false);
    window.addEventListener("resize", handleWindowResize);

    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(() => {
        geometry.dirty = true;
        if (reducedMotion && !paused) {
          renderFrame(performance.now(), true);
        }
      });
      observer.observe(document.body);
    }

    if (!paused) {
      if (reducedMotion) {
        renderFrame(performance.now(), true);
      } else {
        raf = requestAnimationFrame(drawLoop);
      }
    }

    return () => {
      disposed = true;
      drawStaticRef.current = null;
      geometryDirtyRef.current = null;
      cancelAnimationFrame(raf);
      observer?.disconnect();
      window.removeEventListener("resize", handleWindowResize);
    };
  }, [paused]);

  return <canvas ref={canvasRef} className="flow-canvas" data-testid="flow-canvas" />;
}
