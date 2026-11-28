import { useLayoutEffect, useMemo, useRef } from "react";
import type { TraceResponse } from "../api/types";
import { MINE_CELLS } from "../data/cells";

export interface FlowArc {
  fromCellId: string;
  weight: number;
  speed: number;
  polarity: number;
  attention: number;
  burst: boolean;
}

export interface FlowCanvasProps {
  arcs: readonly FlowArc[];
  eligibleCellIds: ReadonlySet<string>;
  trace?: TraceResponse | null;
  paused?: boolean;
}

interface Point { x: number; y: number }
interface Box { left: number; top: number; right: number; bottom: number }
interface Frame extends Box { id: string }
interface Geometry {
  gutters: [Box, Box];
  crossbar: Box;
  aperture: Box;
  orb: Box;
  readout: Box;
  frames: Frame[];
}

type Segment =
  | { start: Point; end: Point }
  | { start: Point; control: Point; end: Point };

interface TravelLeg {
  start: Point;
  end: Point;
  through: number;
}

interface Tap {
  arc: FlowArc;
  wire: Segment[];
  travel: TravelLeg[];
  length: number;
  sharedAfter: number;
  traced: boolean;
}

interface Conduit {
  trunk: Segment[];
  taps: Tap[];
  traced: boolean;
}

const protectedSelector = [
  ".window-frame", "[data-window-id]", "[data-cell-id]", "[data-flow-mask='text']",
  "[data-testid='top-bar']", ".hub-zone--overview", "[data-testid='zone1-strip']",
  "[data-testid='account-summary-strip']", "[data-testid='global-money-flow-strip']",
  ".scc-header", ".scc-col", ".scc-item",
  "[data-testid^='scc-card-']", "[data-testid='convergence-orb-readout']",
  "[data-testid='signal-evidence-content']",
  "[data-testid='zone3-picks']", "[data-testid='kospi-prime-picks']", "[data-testid='manual-order-window']",
  "[data-testid='tab-situation']", "[data-testid='tab-scorecard']", "[data-testid='tab-health']",
  "[data-testid='tab-breaking']", "[data-testid='tab-holdings']", ".fixed-overlay",
  ".toss-connect-modal[open]", "dialog[open]",
].join(", ");

const geometrySelectors = {
  left: "[data-flow-gutter='left']",
  right: "[data-flow-gutter='right']",
  hub: ".center-hub",
  crossbar: "[data-flow-crossbar]",
  aperture: "[data-flow-aperture]",
  orb: "[data-testid='convergence-orb']",
  readout: "[data-testid='convergence-orb-readout']",
};
const watchedSelector = [protectedSelector, ...Object.values(geometrySelectors)].join(", ");
const motionQuery = "(prefers-reduced-motion: reduce)";
const mineCells = new Set<string>(MINE_CELLS);

function middleX(box: Box): number { return (box.left + box.right) / 2; }
function middleY(box: Box): number { return (box.top + box.bottom) / 2; }
function distance(a: Point, b: Point): number { return Math.hypot(b.x - a.x, b.y - a.y); }
function interpolate(a: Point, b: Point, t: number): Point {
  return { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t };
}
function hasArea(box: Box): boolean { return box.right > box.left && box.bottom > box.top; }
function contains(box: Box, x: number, y: number, margin = 0): boolean {
  return x >= box.left + margin && x <= box.right - margin && y >= box.top + margin && y <= box.bottom - margin;
}

/** Keep the corner radius inside the adjacent straight sections, even for very short taps. */
function roundedPath(points: readonly Point[]): Segment[] {
  const unique = points.filter((point, index) => index === 0 || distance(point, points[index - 1]) > 0);
  const segments: Segment[] = [];
  let start = unique[0];
  for (let index = 1; index < unique.length; index++) {
    const corner = unique[index];
    const next = unique[index + 1];
    if (!next) {
      if (distance(start, corner) > 0) segments.push({ start, end: corner });
      break;
    }
    const incoming = distance(start, corner);
    const outgoing = distance(corner, next);
    const radius = Math.min(4, incoming / 2, outgoing / 2);
    const entry = interpolate(corner, start, radius / incoming);
    const exit = interpolate(corner, next, radius / outgoing);
    segments.push({ start, end: entry }, { start: entry, control: corner, end: exit });
    start = exit;
  }
  return segments;
}

function buildTravel(path: Segment[]): TravelLeg[] {
  const legs: TravelLeg[] = [];
  let through = 0;
  for (const segment of path) {
    let start = segment.start;
    const steps = "control" in segment ? 8 : 1;
    for (let step = 1; step <= steps; step++) {
      const t = step / steps;
      const end = "control" in segment
        ? interpolate(interpolate(segment.start, segment.control, t), interpolate(segment.control, segment.end, t), t)
        : segment.end;
      through += distance(start, end);
      legs.push({ start, end, through });
      start = end;
    }
  }
  return legs;
}

export function pointAtDistance(tap: Tap, distanceFromStart: number): Point {
  const offset = tap.traced ? tap.length - distanceFromStart : distanceFromStart;
  const index = tap.travel.findIndex(({ through }) => through >= offset);
  const leg = index < 0 ? tap.travel[tap.travel.length - 1] : tap.travel[index];
  const before = index > 0 ? tap.travel[index - 1].through : 0;
  return interpolate(leg.start, leg.end, Math.min(1, Math.max(0, (offset - before) / (leg.through - before))));
}

export function buildConduits(geometry: Geometry, arcs: readonly FlowArc[], traceArcs: ReadonlyMap<string, FlowArc>) {
  const { gutters, crossbar, aperture, orb, readout, frames } = geometry;
  const crossY = middleY(crossbar);
  const cross = { ...crossbar, left: middleX(gutters[0]), right: middleX(gutters[1]) };
  const opening = { ...aperture, top: cross.bottom };
  const allowedCorridors = [...gutters, cross, opening];
  const input = [...arcs.map((arc) => traceArcs.get(arc.fromCellId) ?? arc)].sort((a, b) =>
    Number(traceArcs.has(b.fromCellId)) - Number(traceArcs.has(a.fromCellId)) ||
    Number(b.burst) - Number(a.burst) || Math.abs(b.polarity) - Math.abs(a.polarity) ||
    b.attention - a.attention || b.weight - a.weight || a.fromCellId.localeCompare(b.fromCellId));
  const conduits: Conduit[] = [];

  for (const [index, gutter] of gutters.entries()) {
    const left = index === 0;
    const x = middleX(gutter);
    const portX = left ? readout.left - 6 : readout.right + 6;
    const portY = middleY(orb) - (readout.bottom - readout.top) * 0.16;
    const towardOrb = left ? 1 : -1;
    if (!contains(gutter, x, crossY, 4) || cross.bottom - cross.top < 8 ||
        towardOrb * (portX - x) < 8 || portY - crossY < 8 ||
        !contains(opening, portX, portY, 2) ||
        portX < aperture.left + 4 || portX > aperture.right - 4 ||
        Math.hypot(portX - middleX(orb), portY - middleY(orb)) + 2 > (orb.right - orb.left) / 2) continue;

    const crossStart = { x, y: crossY };
    const toOrb = roundedPath([crossStart, { x: portX, y: crossY }, { x: portX, y: portY }]);
    const taps: Tap[] = [];
    const usedSigns = new Map<string, Set<number>>();
    for (const arc of input) {
      const windowId = arc.fromCellId.split("-")[0];
      const sign = arc.polarity >= 0.25 ? 1 : arc.polarity <= -0.25 ? -1 : 0;
      const signs = usedSigns.get(windowId) ?? new Set<number>();
      if (signs.has(sign)) continue;
      const frame = frames.find((entry) => entry.id === windowId);
      if (!frame || (left ? frame.right > gutter.right : frame.left < gutter.left)) continue;
      const y = middleY(frame);
      const tapX = left ? frame.right + 5 : frame.left - 5;
      if (!contains(gutter, tapX, y, 2) || towardOrb * (x - tapX) < 2) continue;
      const tapStart = { x: tapX, y };
      const tapBend = { x, y };
      const tapPath = roundedPath([tapStart, tapBend, crossStart]);
      const travel = buildTravel([...tapPath, ...toOrb]);
      const length = travel[travel.length - 1].through;
      const lastTapCurve = tapPath.findIndex((segment) => "control" in segment);
      const wire = lastTapCurve < 0 ? tapPath : tapPath.slice(0, lastTapCurve + 1);
      const wireTravel = buildTravel(wire);
      taps.push({
        arc, wire, travel, length, sharedAfter: wireTravel[wireTravel.length - 1].through,
        traced: traceArcs.has(arc.fromCellId),
      });
      signs.add(sign);
      usedSigns.set(windowId, signs);
    }
    if (!taps.length) continue;
    const ys = [crossY, ...taps.map(({ wire }) => wire[wire.length - 1].end.y)];
    const top = Math.min(...ys);
    const bottom = Math.max(...ys);
    conduits.push({
      trunk: [{ start: { x, y: top }, end: { x, y: bottom } }, ...toOrb],
      taps, traced: taps.some((tap) => tap.traced),
    });
  }
  return { allowedCorridors, conduits };
}

function readGeometry(root: Element, origin: DOMRect): Geometry | null {
  const relative = (rect: DOMRect): Box => ({
    left: rect.left - origin.left, top: rect.top - origin.top,
    right: rect.right - origin.left, bottom: rect.bottom - origin.top,
  });
  const [left, right, hub, crossbar, aperture, orb, readout] = Object.values(geometrySelectors).map((selector) => {
    const element = root.querySelector(selector);
    if (!element?.isConnected) return null;
    const box = relative(element.getBoundingClientRect());
    return hasArea(box) ? box : null;
  });
  if (!left || !right || !hub || !crossbar || !aperture || !orb || !readout) return null;
  if (!(left.right <= hub.left + 1 && hub.right <= right.left + 1 && left.right < right.left) ||
      !contains(hub, middleX(crossbar), middleY(crossbar)) ||
      Math.abs(aperture.top - crossbar.bottom) > 8 ||
      !contains(aperture, middleX(orb), middleY(orb)) ||
      !contains(orb, readout.left, readout.top) || !contains(orb, readout.right, readout.bottom)) return null;
  const frames = [...root.querySelectorAll<HTMLElement>("[data-window-id]")].map((element) => ({
    ...relative(element.getBoundingClientRect()), id: element.dataset.windowId ?? "",
  }));
  if (frames.length !== 10 || new Set(frames.map(({ id }) => id)).size !== 10 ||
      !frames.every((frame) => /^C(?:0[1-9]|10)$/.test(frame.id) && hasArea(frame))) return null;
  return { gutters: [left, right], crossbar, aperture, orb, readout, frames };
}

function stroke(ctx: CanvasRenderingContext2D, path: Segment[], color: string, width: number, alpha: number, blur = 0): void {
  ctx.shadowColor = blur > 0 ? color : "transparent";
  ctx.shadowBlur = blur;
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.globalAlpha = alpha;
  ctx.beginPath();
  let previous: Point | undefined;
  for (const { start, end, ...corner } of path) {
    if (!previous || distance(previous, start) > 0) ctx.moveTo(start.x, start.y);
    if ("control" in corner) ctx.quadraticCurveTo(corner.control.x, corner.control.y, end.x, end.y);
    else ctx.lineTo(end.x, end.y);
    previous = end;
  }
  ctx.stroke();
  ctx.shadowBlur = 0;
}

function pour(ctx: CanvasRenderingContext2D, point: Point, color: string, radius: number, alpha: number): void {
  ctx.shadowColor = color;
  ctx.shadowBlur = radius;
  ctx.fillStyle = color;
  ctx.globalAlpha = alpha;
  ctx.beginPath();
  ctx.arc(point.x, point.y, radius, 0, 2 * Math.PI);
  ctx.fill();
  ctx.shadowBlur = 0;
  ctx.globalAlpha = 1;
}

function tapColor(tap: Tap): string {
  if (mineCells.has(tap.arc.fromCellId) || tap.arc.polarity <= -0.25) return "#FF5252";
  if (tap.traced) return "#76ABFF";
  return tap.arc.polarity >= 0.25 ? "#00E676" : "#B7C8DD";
}

function moved(path: Segment[], dx: number): Segment[] {
  if (dx === 0) return path;
  return path.map((segment) => ({
    start: { x: segment.start.x + dx, y: segment.start.y },
    end: { x: segment.end.x + dx, y: segment.end.y },
    ...("control" in segment ? { control: { x: segment.control.x + dx, y: segment.control.y } } : {}),
  }));
}

function movedPoint(point: Point, dx: number): Point {
  return dx === 0 ? point : { x: point.x + dx, y: point.y };
}

function drawConduits(ctx: CanvasRenderingContext2D, conduits: Conduit[], time: number, staticOnly: boolean): void {
  for (const { trunk, taps } of conduits) {
    const strong = taps.filter((tap) => tap.traced || tap.arc.polarity >= 0.25 || tap.arc.polarity <= -0.25);
    const visible = strong.length ? strong : taps;
    const byColor = new Map<string, Tap[]>();
    for (const tap of visible) {
      const color = tapColor(tap);
      const group = byColor.get(color);
      if (group) group.push(tap);
      else byColor.set(color, [tap]);
    }
    const groups = [...byColor.entries()];
    const dim = strong.length === 0;
    let sharedPulses = 0;
    groups.forEach(([color, group], index) => {
      const dx = groups.length < 2 || dim ? 0 : (index % 2 === 0 ? -6 : 6);
      const beam = moved(trunk, dx);
      const core = dim ? 2 : 16;
      if (!dim) stroke(ctx, beam, color, core + 10, 0.5, 12);
      stroke(ctx, beam, color, core, dim ? 0.28 : 0.96);
      for (const [indexInGroup, tap] of group.entries()) {
        const wire = moved(tap.wire, dx);
        if (!dim) stroke(ctx, wire, color, 9, 0.55, 8);
        stroke(ctx, wire, color, dim ? 2 : 6, 1);
        pour(ctx, movedPoint(tap.wire[0].start, dx), color, dim ? 2 : 6, 1);
        const beads = staticOnly ? [0.22, 0.55, 0.84] : [0, 1, 2];
        for (const bead of beads) {
          const offset = staticOnly
            ? tap.length * bead
            : (time * tap.arc.speed / 900 + indexInGroup * 43 + bead * tap.length / 3) % tap.length;
          const onShared = (tap.traced ? tap.length - offset : offset) >= tap.sharedAfter;
          if (onShared && sharedPulses >= 2) continue;
          if (onShared) sharedPulses++;
          pour(ctx, movedPoint(pointAtDistance(tap, offset), dx), color, dim ? 2 : 5.5, 1);
        }
      }
      pour(ctx, movedPoint(pointAtDistance(group[0], group[0].length), dx), color, dim ? 3 : 14, dim ? 0.3 : 0.9);
    });
  }
}

export function FlowCanvas({ arcs, eligibleCellIds, trace, paused = false }: FlowCanvasProps): JSX.Element {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const traceArcs = useMemo(() => {
    const traced = new Map<string, FlowArc>();
    const byId = new Map(arcs.map((arc) => [arc.fromCellId, arc]));
    for (const flow of trace?.flows ?? []) {
      const arc = byId.get(flow.from_cell);
      const status = flow.collectionStatus ?? flow.collection_status;
      if (!arc || !eligibleCellIds.has(flow.from_cell) || flow.verified === false ||
          (status != null && status !== "VERIFIED" && status !== "VERIFIED_LIVE")) continue;
      traced.set(flow.from_cell, { ...arc, polarity: Number.isFinite(flow.polarity) ? flow.polarity : arc.polarity });
    }
    return traced;
  }, [arcs, eligibleCellIds, trace]);

  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas?.parentElement) return;
    const root = canvas.parentElement;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const motion = window.matchMedia?.(motionQuery);
    let frame = 0;
    let geometryKey = "";
    let layout: ReturnType<typeof buildConduits> | undefined;
    let clip: Path2D | undefined;

    function paint(time: number): void {
      if (!canvas || !root || !ctx) return;
      const bounds = canvas.getBoundingClientRect();
      const geometry = bounds.width > 0 && bounds.height > 0 ? readGeometry(root, bounds) : null;
      const protectedRects = [...document.querySelectorAll(protectedSelector)]
        .map((element) => element.getBoundingClientRect()).filter(hasArea);
      const modalOpen = document.querySelector(".toss-connect-modal[open], dialog[open], [aria-modal='true']:not(dialog)") !== null;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const width = Math.max(1, Math.round(bounds.width * dpr));
      const height = Math.max(1, Math.round(bounds.height * dpr));
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const sx = bounds.width > 0 ? width / bounds.width : 1;
      const sy = bounds.height > 0 ? height / bounds.height : 1;
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.clearRect(0, 0, width, height);
      ctx.save();
      if (geometry && !modalOpen) {
        const key = JSON.stringify(geometry);
        if (key !== geometryKey) {
          geometryKey = key;
          const visibleCells = new Set([...root.querySelectorAll<HTMLElement>(
            '[data-cell-id][data-cell-state="live-active"]',
          )].map(({ dataset }) => dataset.cellId));
          const visibleArcs = arcs.filter(({ fromCellId }) => eligibleCellIds.has(fromCellId) && visibleCells.has(fromCellId));
          layout = buildConduits(geometry, visibleArcs, traceArcs);
          clip = new Path2D();
          for (const box of layout.allowedCorridors) {
            clip.rect(box.left, box.top, box.right - box.left, box.bottom - box.top);
          }
        }
        if (layout && clip && layout.conduits.length) {
          ctx.setTransform(sx, 0, 0, sy, 0, 0);
          ctx.clip(clip, "nonzero");
          ctx.globalCompositeOperation = "source-over";
          ctx.lineCap = "round";
          ctx.lineJoin = "round";
          ctx.shadowBlur = 0;
          drawConduits(ctx, layout.conduits, time, paused || motion?.matches === true);
        }
      }
      ctx.restore();

      // Integer backing-store rectangles erase every protected pixel, including antialiased edges.
      ctx.save();
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.globalCompositeOperation = "destination-out";
      ctx.globalAlpha = 1;
      ctx.fillStyle = "#000";
      ctx.shadowBlur = 0;
      ctx.filter = "none";
      for (const rect of protectedRects) {
        const left = Math.max(0, Math.floor((rect.left - bounds.left - 2) * sx) - 1);
        const top = Math.max(0, Math.floor((rect.top - bounds.top - 2) * sy) - 1);
        const right = Math.min(width, Math.ceil((rect.right - bounds.left + 2) * sx) + 1);
        const bottom = Math.min(height, Math.ceil((rect.bottom - bounds.top + 2) * sy) + 1);
        if (right > left && bottom > top) ctx.fillRect(left, top, right - left, bottom - top);
      }
      ctx.restore();
    }

    function animate(time: number): void {
      paint(time);
      frame = requestAnimationFrame(animate);
    }
    function refresh(): void {
      geometryKey = "";
      cancelAnimationFrame(frame);
      paint(performance.now());
      if (!paused && !motion?.matches && arcs.length) frame = requestAnimationFrame(animate);
    }

    const resize = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(refresh);
    const observed = new Set<Element>();
    function watchSurfaces(): void {
      const surfaces = new Set([root, ...document.querySelectorAll(watchedSelector)]);
      for (const old of observed) if (!surfaces.has(old)) { resize?.unobserve(old); observed.delete(old); }
      for (const el of surfaces) if (!observed.has(el)) { resize?.observe(el); observed.add(el); }
      refresh();
    }
    const mutations = new MutationObserver((records) => {
      if (records.some((record) => record.type === "attributes" ||
        [...record.addedNodes, ...record.removedNodes].some((node) => node instanceof Element &&
          (node.matches(watchedSelector) || !!node.querySelector(watchedSelector))))) watchSurfaces();
    });
    mutations.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["open"] });
    let resolution: MediaQueryList | undefined;
    function trackResolution(): void {
      resolution?.removeEventListener("change", trackResolution);
      resolution = window.matchMedia?.(`(resolution: ${window.devicePixelRatio}dppx)`);
      resolution?.addEventListener("change", trackResolution);
      refresh();
    }
    window.addEventListener("resize", refresh);
    document.fonts?.addEventListener("loadingdone", refresh);
    motion?.addEventListener("change", refresh);
    watchSurfaces();
    trackResolution();
    return () => {
      cancelAnimationFrame(frame);
      resize?.disconnect();
      mutations.disconnect();
      window.removeEventListener("resize", refresh);
      document.fonts?.removeEventListener("loadingdone", refresh);
      motion?.removeEventListener("change", refresh);
      resolution?.removeEventListener("change", trackResolution);
    };
  }, [arcs, eligibleCellIds, paused, traceArcs]);

  return <canvas ref={canvasRef} className="flow-canvas" aria-hidden="true" data-testid="flow-canvas" />;
}
