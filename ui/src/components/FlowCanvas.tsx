/**
 * 단일 <canvas> Bezier 흐름선 오버레이 (설계서 §4, §5.6-5).
 * - 수렴 공명 아크: 활성 외곽 셀 → 중앙 허브. 굵기 ∝ U, 속도 ∝ V5m, 색 = polarity.
 * - [TRACE FLOW] 역추적 아크: 중앙 허브 → 원인 셀(역방향 대시 애니메이션).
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

interface FlowCanvasProps {
  arcs: FlowArc[];
  trace?: TraceResponse | null;
  /** 디버그/테스트용: rAF 정지 플래그. */
  paused?: boolean;
}

const HUB_ANCHOR_BIAS = 0.5; // 허브 중심 앵커

export function FlowCanvas({ arcs, trace, paused = false }: FlowCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const flows = useMemo(() => trace ? trace.flows.map((flow): FlowArc => ({
    fromCellId: flow.from_cell,
    weight: flow.weight,
    speedMs: flow.speed_ms,
    polarity: flow.polarity,
    trace: true,
  })) : arcs, [trace, arcs]);
  const arcsRef = useRef(flows);
  arcsRef.current = flows;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const commandBar = document.querySelector<HTMLElement>("[data-jarvis-hud]");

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

    const cellAnchor = (cellId: string): { x: number; y: number } | null => {
      const el = document.querySelector<HTMLElement>(
        `[data-cell-id="${CSS.escape(cellId)}"]`,
      );
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    };

    const draw = (t: number): void => {
      if (disposed) return;
      const w = window.innerWidth;
      const h = window.innerHeight;
      ctx.clearRect(0, 0, w, h);

      const hubEl = document.querySelector<HTMLElement>("[data-hub-anchor]");
      let hub = { x: w / 2, y: h * HUB_ANCHOR_BIAS };
      if (hubEl) {
        const r = hubEl.getBoundingClientRect();
        hub = { x: r.left + r.width * HUB_ANCHOR_BIAS, y: r.top + r.height * HUB_ANCHOR_BIAS };
      }

      for (const arc of arcsRef.current) {
        const from = cellAnchor(arc.fromCellId);
        if (!from) continue;
        const isTrace = arc.trace === true;
        const green = arc.polarity >= 0;
        const baseColor = green ? "47, 212, 138" : "255, 84, 112";

        // 굵기 ∝ U (2~6px), 속도 ∝ V5m
        const width = Math.max(1.5, Math.min(6, 1.5 + arc.weight * 0.9));

        const mx = (from.x + hub.x) / 2;
        const my = (from.y + hub.y) / 2;
        // 수직 바이어스로 수렴 아크 형태
        const dx = hub.x - from.x;
        const dy = hub.y - from.y;
        const nx = -dy;
        const ny = dx;
        const len = Math.hypot(nx, ny) || 1;
        const curve = isTrace ? 90 : 60;
        const cx = mx + (nx / len) * curve;
        const cy = my + (ny / len) * curve;

        // Phase 진행 (속도 ∝ V5m)
        const progress = t / Math.max(1, arc.speedMs);
        const phase = progress % 1;
        const direction = isTrace ? -1 : 1;

        ctx.beginPath();
        ctx.moveTo(from.x, from.y);
        ctx.quadraticCurveTo(cx, cy, hub.x, hub.y);
        ctx.lineWidth = width;
        ctx.strokeStyle = `rgba(${baseColor}, ${isTrace ? 0.85 : 0.4})`;
        ctx.setLineDash([10 + width * 2, 12]);
        ctx.lineDashOffset = -direction * phase * (22 + width * 2);
        ctx.stroke();
        ctx.setLineDash([]);

        // 흐름 입자 — 진행 방향(수렴) 또는 역방향(TRACE)
        const particlePhase = isTrace ? 1 - phase : phase;
        const pt = qPoint(from, { x: cx, y: cy }, hub, particlePhase);
        const pt2 = qPoint(from, { x: cx, y: cy }, hub, (particlePhase + 0.5) % 1);
        const glow = isTrace ? 4 : 3;
        for (const p of [pt, pt2]) {
          ctx.beginPath();
          ctx.arc(p.x, p.y, width * 0.8 + glow * 0.4, 0, Math.PI * 2);
          ctx.fillStyle = `rgba(${baseColor}, ${isTrace ? 0.9 : 0.55})`;
          ctx.fill();
        }

        // 지뢰 셀에서 나가는 아크는 붉게 표시 (이미 crimson이면 무시)
        if (MINE_CELLS.has(arc.fromCellId)) {
          ctx.beginPath();
          ctx.arc(from.x, from.y, 7, 0, Math.PI * 2);
          ctx.strokeStyle = `rgba(255, 51, 85, 0.8)`;
          ctx.lineWidth = 1.5;
          ctx.stroke();
        }
      }

      if (commandBar) {
        const { left, top, width, height } = commandBar.getBoundingClientRect();
        ctx.clearRect(left, top, width, height);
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

/** 2차 베지어 곡선 위의 점. */
function qPoint(
  p0: { x: number; y: number },
  p1: { x: number; y: number },
  p2: { x: number; y: number },
  t: number,
): { x: number; y: number } {
  const u = 1 - t;
  return {
    x: u * u * p0.x + 2 * u * t * p1.x + t * t * p2.x,
    y: u * u * p0.y + 2 * u * t * p1.y + t * t * p2.y,
  };
}
