/**
 * 단일 <canvas> 홀로그램 Bezier 흐름선 오버레이 (설계서 §4, §5.6-5).
 * - 외곽 셀 테두리(cellRect)에서 출발해 중앙 허브 외곽 수용 포트(hubRect)에 도킹한다.
 * - 허브 내부 및 상단 상태바 영역은 clearRect로 비워 텍스트 가독성을 보장한다.
 * - 100개 셀 DOM에는 전혀 개입하지 않고, 하나의 캔버스만 매 프레임 다시 그린다.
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

const HUB_ANCHOR_BIAS = 0.5; // 허브 중심 앵커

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

/** 허브 외곽 L자 타겟 브래킷과 회전 오비탈 스캐너를 그린다. */
function drawHubTargetingFrame(
  ctx: CanvasRenderingContext2D,
  hubRect: DOMRect,
  frameRgb: string,
  t: number,
): void {
  const offset = 4;
  const bx0 = hubRect.left - offset;
  const by0 = hubRect.top - offset;
  const bx1 = hubRect.right + offset;
  const by1 = hubRect.bottom + offset;
  const arm = Math.min(18, hubRect.width * 0.2, hubRect.height * 0.2);

  ctx.save();
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = `rgba(${frameRgb}, 0.38)`;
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
  ctx.stroke();

  // 대칭형 오비탈 스캐너 2기
  const baseSweep = (((t * 0.00012) % 1) + 1) % 1;
  const sweepSegs = 8;
  const sweepSpan = 0.045;
  for (const offsetPhase of [0, 0.5]) {
    const head = (baseSweep + offsetPhase) % 1;
    for (let seg = 0; seg < sweepSegs; seg++) {
      const p0 = pointOnRectPerimeter(bx0, by0, bx1, by1, head - (seg / sweepSegs) * sweepSpan);
      const p1 = pointOnRectPerimeter(bx0, by0, bx1, by1, head - ((seg + 1) / sweepSegs) * sweepSpan);
      const alpha = 0.38 * (1 - seg / sweepSegs);
      ctx.beginPath();
      ctx.moveTo(p0.x, p0.y);
      ctx.lineTo(p1.x, p1.y);
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = `rgba(${frameRgb}, ${alpha.toFixed(3)})`;
      ctx.stroke();
    }
    const headPt = pointOnRectPerimeter(bx0, by0, bx1, by1, head);
    ctx.beginPath();
    ctx.arc(headPt.x, headPt.y, 1.6, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${frameRgb}, 0.38)`;
    ctx.fill();
  }
  ctx.restore();
}

/** 개별 셀 → 허브 도킹 아크, 5단 혜성 꼬리 입자 및 포트 노드를 그린다. */
function drawFlowArc(
  ctx: CanvasRenderingContext2D,
  arc: FlowArc,
  hubRect: DOMRect,
  hubCenter: Point2D,
  t: number,
): void {
  const cellEl = document.querySelector<HTMLElement>(
    `[data-cell-id="${escapeSelector(arc.fromCellId)}"]`,
  );
  if (!cellEl) return;

  const cellRect = cellEl.getBoundingClientRect();
  if (cellRect.width < 2 || cellRect.height < 2) return;

  const cellCenter: Point2D = {
    x: cellRect.left + cellRect.width * HUB_ANCHOR_BIAS,
    y: cellRect.top + cellRect.height * HUB_ANCHOR_BIAS,
  };
  const from = dockPointOnRect(cellRect, hubCenter, 1);
  const to = dockPointOnRect(hubRect, cellCenter, 3);

  const isTrace = arc.trace === true;
  const baseColor = arc.polarity >= 0 ? "47, 212, 138" : "255, 84, 112";
  const lineWidth = Math.max(1.4, Math.min(2.8, 1.2 + arc.weight * 0.28));

  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const span = Math.hypot(dx, dy) || 1;
  const nx = -dy / span;
  const ny = dx / span;
  const curve = Math.min(isTrace ? 64 : 42, span * (isTrace ? 0.24 : 0.16));
  const ctrl: Point2D = {
    x: (from.x + to.x) / 2 + nx * curve,
    y: (from.y + to.y) / 2 + ny * curve,
  };

  const phase = (((t / Math.max(1, arc.speedMs)) % 1) + 1) % 1;
  const direction = isTrace ? -1 : 1;

  // Pass 1: 외곽 글로우 블룸
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = lineWidth + 3;
  ctx.strokeStyle = `rgba(${baseColor}, ${isTrace ? 0.22 : 0.08})`;
  ctx.stroke();

  // Pass 2: 정밀 레이저 대시 경로
  ctx.beginPath();
  ctx.moveTo(from.x, from.y);
  ctx.quadraticCurveTo(ctrl.x, ctrl.y, to.x, to.y);
  ctx.lineWidth = lineWidth;
  ctx.strokeStyle = `rgba(${baseColor}, ${isTrace ? 0.85 : 0.24})`;
  ctx.setLineDash([isTrace ? 10 : 7, isTrace ? 8 : 10]);
  ctx.lineDashOffset = -direction * phase * 36;
  ctx.stroke();
  ctx.setLineDash([]);

  // 5단 혜성 꼬리 입자 (도착 포트 방향으로 감쇠)
  const headPhase = isTrace ? 1 - phase : phase;
  const travelSign = isTrace ? -1 : 1;
  const tailSegments = 5;
  for (let seg = tailSegments - 1; seg >= 0; seg--) {
    const u = headPhase - travelSign * seg * 0.03;
    if (u < 0 || u > 1) continue;
    const pt = qPoint(from, ctrl, to, u);
    const radius = (isTrace ? 2.6 : 1.9) * (1 - seg * 0.16);
    const alpha = (isTrace ? 0.92 : 0.62) * Math.pow(1 - seg / tailSegments, 1.6);
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, radius, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${baseColor}, ${alpha.toFixed(3)})`;
    ctx.fill();
    if (seg === 0) {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, Math.max(0.9, radius * 0.45), 0, Math.PI * 2);
      ctx.fillStyle = `rgba(232, 238, 255, ${isTrace ? 0.9 : 0.65})`;
      ctx.fill();
    }
  }

  // 허브 외곽 수용 포트 노드 (링 + 코어 도트)
  ctx.beginPath();
  ctx.arc(to.x, to.y, isTrace ? 4.4 : 3.2, 0, Math.PI * 2);
  ctx.strokeStyle = `rgba(${baseColor}, ${isTrace ? 0.72 : 0.4})`;
  ctx.lineWidth = 1.2;
  ctx.stroke();

  ctx.beginPath();
  ctx.arc(to.x, to.y, isTrace ? 2.1 : 1.5, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${baseColor}, ${isTrace ? 0.95 : 0.7})`;
  ctx.fill();

  // 출발 셀 핍 (지뢰 셀은 적색 헤일로 링 추가)
  ctx.beginPath();
  ctx.arc(from.x, from.y, isTrace ? 2.2 : 1.7, 0, Math.PI * 2);
  ctx.fillStyle = `rgba(${baseColor}, ${isTrace ? 0.9 : 0.62})`;
  ctx.fill();

  if (MINE_CELLS.has(arc.fromCellId)) {
    ctx.beginPath();
    ctx.arc(from.x, from.y, 6.5, 0, Math.PI * 2);
    ctx.strokeStyle = "rgba(255, 51, 85, 0.85)";
    ctx.lineWidth = 1.5;
    ctx.stroke();
  }
}

export function FlowCanvas({ arcs, trace, paused = false }: FlowCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const flows = useMemo(
    () =>
      trace
        ? trace.flows.map(
            (flow): FlowArc => ({
              fromCellId: flow.from_cell,
              weight: flow.weight,
              speedMs: flow.speed_ms,
              polarity: flow.polarity,
              trace: true,
            }),
          )
        : arcs,
    [trace, arcs],
  );
  const arcsRef = useRef(flows);
  arcsRef.current = flows;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let raf = 0;
    let disposed = false;

    const resize = (): void => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.floor(window.innerWidth * dpr);
      canvas.height = Math.floor(window.innerHeight * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    resize();
    window.addEventListener("resize", resize);

    const draw = (t: number): void => {
      if (disposed) return;
      const w = window.innerWidth;
      const h = window.innerHeight;
      ctx.clearRect(0, 0, w, h);

      const hubEl = document.querySelector<HTMLElement>("[data-hub-anchor]");
      if (!hubEl) {
        raf = requestAnimationFrame(draw);
        return;
      }
      const hubRect = hubEl.getBoundingClientRect();
      if (hubRect.width < 10 || hubRect.height < 10) {
        raf = requestAnimationFrame(draw);
        return;
      }

      const topBarEl = document.querySelector<HTMLElement>('[data-testid="top-bar"]');
      const hubCenter: Point2D = {
        x: hubRect.left + hubRect.width * HUB_ANCHOR_BIAS,
        y: hubRect.top + hubRect.height * HUB_ANCHOR_BIAS,
      };

      const currentArcs = arcsRef.current;
      const traceArcs = currentArcs.filter((arc) => arc.trace === true);
      let frameRgb = "77, 159, 255";
      if (traceArcs.length > 0) {
        const avgPolarity =
          traceArcs.reduce((sum, arc) => sum + arc.polarity, 0) / traceArcs.length;
        frameRgb = avgPolarity >= 0 ? "47, 212, 138" : "255, 84, 112";
      }

      drawHubTargetingFrame(ctx, hubRect, frameRgb, t);

      for (const arc of currentArcs) {
        drawFlowArc(ctx, arc, hubRect, hubCenter, t);
      }

      // 허브 내부 및 상단 상태바 영역은 절대 선/입자가 침범하지 않도록 후처리 clearRect
      ctx.clearRect(
        hubRect.left + 1,
        hubRect.top + 1,
        Math.max(0, hubRect.width - 2),
        Math.max(0, hubRect.height - 2),
      );
      if (topBarEl) {
        const tb = topBarEl.getBoundingClientRect();
        if (tb.width > 0 && tb.height > 0) {
          ctx.clearRect(tb.left, tb.top, tb.width, tb.height);
        }
      }

      raf = requestAnimationFrame(draw);
    };

    if (!paused) raf = requestAnimationFrame(draw);

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      window.removeEventListener("resize", resize);
    };
  }, [paused]);

  return <canvas ref={canvasRef} className="flow-canvas" data-testid="flow-canvas" />;
}
