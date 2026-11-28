#!/usr/bin/env node
/**
 * verify_w11_pixel_occlusion.mjs — Wave 11 Objective Pixel-Occlusion = 0 & Visual Integrity Gate
 *
 * Dual-mode browser / native WebView2 audit:
 *   - Headless Edge/Chromium: COCKPIT_URL=http://127.0.0.1:8787 node scripts/verify_w11_pixel_occlusion.mjs
 *   - Native Tauri WebView2:  CDP_URL=http://127.0.0.1:9229 node scripts/verify_w11_pixel_occlusion.mjs
 *   - Optional screenshots:   --screenshots-dir <dir>
 *   - Healthy DB check:       EXPECT_HEALTHY_DB=1
 *
 * Verifies at BOTH 1480x920 (dpr 1, 1.5) and 3462x1390 (dpr 1, 2):
 *   1. Dual-Proof Pixel-Occlusion = 0 (occludedCanvasPixels === 0 && maxProtectedAlpha === 0)
 *      across 3 animation frames on all protected UI groups.
 *   2. Anti-blanking: activeSkywayCanvasPixels > 0 inside [data-flow-gutter],
 *      [data-flow-crossbar], and [data-testid="convergence-orb"] (excluding readout)
 *      when live-active cells exist and reduced-motion is off.
 *   3. Zero-Scroll: scrollWidth <= clientWidth + 1 && scrollHeight <= clientHeight + 1.
 *   4. Zero sibling badge overlaps.
 *   5. Zero truncated "ERROR ..." / "키..." / "비..." ellipsis or clipped sub-badges.
 *   6. 4-way error count consistency:
 *      top-bar === window-health sum === scc-header === DOM error cells.
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

const BASE_URL = process.env.COCKPIT_URL ?? "http://127.0.0.1:8787";
const CDP_HTTP = (process.env.CDP_URL ?? "").trim();

const VIEWPORTS = [
  { name: "desktop-1480x920", width: 1480, height: 920, dpr: 1 },
  { name: "desktop-1480x920-dpr150", width: 1480, height: 920, dpr: 1.5 },
  { name: "ultrawide-3462x1390", width: 3462, height: 1390, dpr: 1 },
  { name: "ultrawide-3462x1390-dpr200", width: 3462, height: 1390, dpr: 2 },
];

const EDGE_PATHS = [
  process.env.MSEDGE_PATH,
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
].filter(Boolean);

function parseCliArgs(argv) {
  let screenshotsDir = null;
  let help = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      help = true;
    } else if (arg === "--screenshots-dir") {
      const next = argv[i + 1];
      if (!next || next.startsWith("--")) {
        throw new Error("--screenshots-dir requires a directory path");
      }
      screenshotsDir = path.resolve(next);
      i += 1;
    } else if (arg.startsWith("--screenshots-dir=")) {
      const val = arg.slice("--screenshots-dir=".length).trim();
      if (!val) {
        throw new Error("--screenshots-dir= requires a non-empty directory path");
      }
      screenshotsDir = path.resolve(val);
    }
  }
  return { screenshotsDir, help };
}

function printUsage() {
  console.log(
    [
      "Usage: node scripts/verify_w11_pixel_occlusion.mjs [--screenshots-dir <dir>] [--help]",
      "",
      "Environment variables:",
      "  COCKPIT_URL=<url>        HTTP URL for headless Edge/Chromium (default: http://127.0.0.1:8787)",
      "  CDP_URL=<url>            CDP endpoint for native WebView2 or browser (e.g. http://127.0.0.1:9229)",
      "  EXPECT_HEALTHY_DB=1      Fail if any C01..C09 cell has error status",
      "  PLAYWRIGHT_MODULE_PATH   Optional explicit path to playwright/index.mjs",
      "  MSEDGE_PATH              Optional explicit path to msedge.exe",
    ].join("\n"),
  );
}

async function tryImportPlaywright(specifier) {
  try {
    const mod = await import(specifier);
    if (mod?.chromium) return mod.chromium;
    if (mod?.default?.chromium) return mod.default.chromium;
  } catch {
    return null;
  }
  return null;
}

/** Resolve Playwright dynamically from local node_modules, env override, or npm _npx cache. */
async function loadPlaywrightChromium() {
  for (const pkg of ["playwright", "playwright-core"]) {
    const c = await tryImportPlaywright(pkg);
    if (c) return c;
  }

  const candidateFiles = [];
  if (process.env.PLAYWRIGHT_MODULE_PATH) {
    candidateFiles.push(process.env.PLAYWRIGHT_MODULE_PATH);
  }

  const cwdNodeModules = path.resolve(process.cwd(), "node_modules");
  const uiNodeModules = path.resolve(process.cwd(), "ui", "node_modules");
  for (const base of [cwdNodeModules, uiNodeModules]) {
    candidateFiles.push(path.join(base, "playwright", "index.mjs"));
    candidateFiles.push(path.join(base, "playwright-core", "index.mjs"));
  }

  const localAppData = process.env.LOCALAPPDATA ?? path.join(os.homedir(), "AppData", "Local");
  const npxCache = path.join(localAppData, "npm-cache", "_npx");
  if (fs.existsSync(npxCache)) {
    try {
      const entries = fs.readdirSync(npxCache, { withFileTypes: true });
      for (const entry of entries) {
        if (!entry.isDirectory()) continue;
        candidateFiles.push(path.join(npxCache, entry.name, "node_modules", "playwright", "index.mjs"));
        candidateFiles.push(path.join(npxCache, entry.name, "node_modules", "playwright-core", "index.mjs"));
      }
    } catch {
      /* ignore cache read failure */
    }
  }

  const appData = process.env.APPDATA ?? path.join(os.homedir(), "AppData", "Roaming");
  candidateFiles.push(path.join(appData, "npm", "node_modules", "playwright", "index.mjs"));
  candidateFiles.push(path.join(appData, "npm", "node_modules", "playwright-core", "index.mjs"));

  for (const filePath of candidateFiles) {
    if (!fs.existsSync(filePath)) continue;
    const c = await tryImportPlaywright(pathToFileURL(filePath).href);
    if (c) return c;
  }
  return null;
}

function findEdgeExecutable() {
  for (const p of EDGE_PATHS) {
    if (p && fs.existsSync(p)) return p;
  }
  return null;
}

async function launchPlaywrightBrowser(chromium) {
  const attempts = [
    () => chromium.launch({ headless: true }),
    () => chromium.launch({ channel: "msedge", headless: true }),
  ];
  const edgePath = findEdgeExecutable();
  if (edgePath) {
    attempts.push(() => chromium.launch({ executablePath: edgePath, headless: true }));
  }

  let lastErr = null;
  for (const launchFn of attempts) {
    try {
      return await launchFn();
    } catch (err) {
      lastErr = err;
    }
  }
  throw lastErr ?? new Error("Unable to launch Chromium or Microsoft Edge");
}

function pickPreferredPage(pages) {
  if (!pages.length) return null;
  const nonDevtools = pages.filter((p) => !p.url().startsWith("devtools://"));
  const pool = nonDevtools.length > 0 ? nonDevtools : pages;
  return (
    pool.find((p) => /tauri|127\.0\.0\.1|localhost/i.test(p.url())) ??
    pool[0]
  );
}

/** Minimal raw CDP client (Node 22 WebSocket) fallback when Playwright package is unavailable. */
async function createRawCdpSession(cdpBaseUrl, openNewUrl = null) {
  let target = null;
  if (openNewUrl) {
    const res = await fetch(`${cdpBaseUrl.replace(/\/$/, "")}/json/new?${encodeURIComponent(openNewUrl)}`, {
      method: "PUT",
    });
    if (res.ok) target = await res.json();
  }
  if (!target) {
    const res = await fetch(`${cdpBaseUrl.replace(/\/$/, "")}/json/list`);
    if (!res.ok) throw new Error(`CDP /json/list failed: HTTP ${res.status}`);
    const list = await res.json();
    const pages = list.filter((item) => item.type === "page" && item.webSocketDebuggerUrl);
    target =
      pages.find((p) => !String(p.url).startsWith("devtools://") && /tauri|127\.0\.0\.1|localhost/i.test(p.url)) ??
      pages.find((p) => !String(p.url).startsWith("devtools://")) ??
      pages[0];
  }
  if (!target?.webSocketDebuggerUrl) {
    throw new Error(`No debuggable page found at ${cdpBaseUrl}`);
  }

  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error("CDP WebSocket connect timeout")), 10_000);
    ws.onopen = () => {
      clearTimeout(t);
      resolve();
    };
    ws.onerror = (err) => {
      clearTimeout(t);
      reject(new Error(`CDP WebSocket error: ${err?.message ?? "connect failed"}`));
    };
  });

  let nextId = 1;
  const pending = new Map();
  ws.onmessage = (ev) => {
    const msg = JSON.parse(typeof ev.data === "string" ? ev.data : String(ev.data));
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
      else resolve(msg.result);
    }
  };

  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });

  await send("Page.enable");
  await send("Runtime.enable");

  return {
    send,
    async goto(url) {
      await send("Page.navigate", { url });
      for (let i = 0; i < 60; i += 1) {
        const res = await send("Runtime.evaluate", {
          expression: `document.readyState === "complete" && Boolean(document.querySelector('[data-cell-id="C01-01"]'))`,
          returnByValue: true,
        });
        if (res?.result?.value === true) return;
        await new Promise((r) => setTimeout(r, 150));
      }
    },
    async waitReady() {
      for (let i = 0; i < 60; i += 1) {
        const res = await send("Runtime.evaluate", {
          expression: `Boolean(document.querySelector('[data-cell-id="C01-01"]') && document.querySelector("canvas.flow-canvas, [data-testid='flow-canvas']"))`,
          returnByValue: true,
        });
        if (res?.result?.value === true) return;
        await new Promise((r) => setTimeout(r, 150));
      }
      throw new Error("Timed out waiting for C01-01 and FlowCanvas");
    },
    async evaluate(fn, arg) {
      const res = await send("Runtime.evaluate", {
        expression: `(${fn.toString()})(${JSON.stringify(arg)})`,
        awaitPromise: true,
        returnByValue: true,
      });
      if (res?.exceptionDetails) {
        throw new Error(res.exceptionDetails.text || JSON.stringify(res.exceptionDetails));
      }
      return res?.result?.value;
    },
    async screenshot(filePath) {
      const res = await send("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(filePath, Buffer.from(res.data, "base64"));
    },
    async close() {
      try {
        ws.close();
      } catch {
        /* noop */
      }
    },
  };
}

async function launchRawHeadlessEdgeCdp() {
  const edgePath = findEdgeExecutable();
  if (!edgePath) {
    throw new Error("Neither Playwright nor Microsoft Edge executable was found");
  }
  const userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "w11-edge-cdp-"));
  const proc = spawn(
    edgePath,
    [
      "--headless=new",
      "--disable-gpu",
      "--no-first-run",
      "--no-default-browser-check",
      "--remote-debugging-port=0",
      `--user-data-dir=${userDataDir}`,
      "about:blank",
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );

  const cdpUrl = await new Promise((resolve, reject) => {
    let output = "";
    const timer = setTimeout(() => reject(new Error("Timed out starting headless Edge CDP")), 12_000);
    const onData = (chunk) => {
      output += chunk.toString("utf8");
      const m = /DevTools listening on (ws:\/\/[^\s]+)/i.exec(output);
      if (m) {
        clearTimeout(timer);
        const wsUrl = new URL(m[1]);
        resolve(`http://${wsUrl.host}`);
      }
    };
    proc.stderr.on("data", onData);
    proc.stdout.on("data", onData);
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Edge exited early with code ${code}: ${output}`));
    });
  });

  return {
    cdpUrl,
    async dispose() {
      try {
        proc.kill();
      } catch {
        /* noop */
      }
      try {
        fs.rmSync(userDataDir, { recursive: true, force: true });
      } catch {
        /* noop */
      }
    },
  };
}

/** Runs inside the browser / WebView2 page context after >= 16 rAF warmup frames. */
const IN_PAGE_AUDIT_FN = async (minFrames = 16) => {
  const waitFrames = (n) =>
    new Promise((resolve) => {
      let count = 0;
      const step = () => {
        count += 1;
        if (count >= n) resolve();
        else requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    });

  await waitFrames(minFrames);

  const parseAlpha = (rgbaStr) => {
    if (!rgbaStr || rgbaStr === "transparent") return 0;
    const m = /^rgba?\(\s*\d+\s*,\s*\d+\s*,\s*\d+(?:\s*[,/]\s*([0-9.]+))?\s*\)$/i.exec(
      rgbaStr.trim(),
    );
    if (!m) return 0;
    return m[1] === undefined ? 1 : Number(m[1]);
  };

  const rectContains = (outer, inner, eps = 0.75) =>
    outer.left <= inner.left + eps &&
    outer.top <= inner.top + eps &&
    outer.right >= inner.right - eps &&
    outer.bottom >= inner.bottom - eps;

  const rectsOverlap = (a, b, tol = 0.5) => {
    const ix = Math.min(a.right, b.right) - Math.max(a.left, b.left);
    const iy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
    return ix > tol && iy > tol ? ix * iy : 0;
  };

  const hasOpaqueAncestorChain = (node) => {
    let cur = node;
    while (cur && cur !== document.documentElement) {
      if (Number(getComputedStyle(cur).opacity) < 0.999) return false;
      cur = cur.parentElement;
    }
    return true;
  };

  const canvas = document.querySelector("canvas.flow-canvas, [data-testid='flow-canvas']");
  if (!(canvas instanceof HTMLCanvasElement)) {
    return { fatal: "canvas.flow-canvas missing from DOM" };
  }
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) {
    return { fatal: "canvas.getContext('2d') unavailable" };
  }

  const REQUIRED_GROUPS = [
    { group: "windows", selector: "[data-window-id]", minCount: 10, exactCount: 10 },
    { group: "top-bar", selector: '[data-testid="top-bar"]', minCount: 1 },
    {
      group: "zone1-strip",
      selector: '[data-testid="zone1-strip"], .hub-zone--overview',
      minCount: 1,
    },
    {
      group: "account-summary-strip",
      selector: '[data-testid="account-summary-strip"]',
      minCount: 1,
    },
    { group: "scc-header", selector: ".scc-header", minCount: 1 },
    { group: "scc-col", selector: ".scc-col", minCount: 2, exactCount: 2 },
    { group: "scc-cards", selector: '[data-testid^="scc-card-"], .scc-item', minCount: 0 },
    {
      group: "convergence-orb-readout",
      selector: '[data-testid="convergence-orb-readout"]',
      minCount: 1,
      exactCount: 1,
    },
    {
      group: "zone3-picks",
      selector: '[data-testid="zone3-picks"], [data-testid="kospi-prime-picks"]',
      minCount: 1,
    },
    {
      group: "manual-order-window",
      selector: '[data-testid="manual-order-window"]',
      minCount: 1,
    },
    {
      group: "active-overlays",
      selector: '.fixed-overlay, .toss-connect-modal[open], [data-testid="toss-connect-modal"]',
      minCount: 0,
    },
  ];

  const missingGroups = [];
  const protectedTargets = [];
  const seenEls = new Set();

  for (const spec of REQUIRED_GROUPS) {
    const els = [...document.querySelectorAll(spec.selector)].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 1 && r.height > 1 && getComputedStyle(el).visibility !== "hidden";
    });
    if (spec.exactCount !== undefined && els.length !== spec.exactCount) {
      missingGroups.push(`${spec.group}: expected ${spec.exactCount}, got ${els.length}`);
    } else if (els.length < spec.minCount) {
      missingGroups.push(`${spec.group}: expected >=${spec.minCount}, got ${els.length}`);
    }
    for (const el of els) {
      if (seenEls.has(el)) continue;
      seenEls.add(el);
      protectedTargets.push({
        group: spec.group,
        id:
          el.getAttribute("data-window-id") ||
          el.getAttribute("data-testid") ||
          el.getAttribute("data-evidence-cell-id") ||
          el.className,
        el,
      });
    }
  }

  /** Proof A: 9-point elementsFromPoint confirms opaque DOM shield above canvas. */
  const isStrictlyOpaqueAboveCanvas = (el, r) => {
    const prevPe = canvas.style.pointerEvents;
    canvas.style.pointerEvents = "auto";
    try {
      const fracs = [0.15, 0.5, 0.85];
      for (const fx of fracs) {
        for (const fy of fracs) {
          const px = Math.min(window.innerWidth - 1, Math.max(0, r.left + r.width * fx));
          const py = Math.min(window.innerHeight - 1, Math.max(0, r.top + r.height * fy));
          const stack = document.elementsFromPoint(px, py);
          const canvasIdx = stack.indexOf(canvas);
          const elIdx = stack.findIndex((node) => node === el || el.contains(node));
          if (elIdx === -1) return false;
          if (canvasIdx !== -1 && canvasIdx < elIdx) {
            return false;
          }
          const upperSlice = canvasIdx === -1 ? stack : stack.slice(0, canvasIdx);
          const hasOpaqueCover = upperSlice.some((node) => {
            if (!(node instanceof HTMLElement)) return false;
            const nr = node.getBoundingClientRect();
            if (!rectContains(nr, r, 0.75)) return false;
            if (!hasOpaqueAncestorChain(node)) return false;
            return parseAlpha(getComputedStyle(node).backgroundColor) >= 0.999;
          });
          if (!hasOpaqueCover) return false;
        }
      }
      return true;
    } finally {
      canvas.style.pointerEvents = prevPe;
    }
  };

  const countNonZeroInRect = (rect, canvasRect, scaleX, scaleY, excludeRects = []) => {
    const left = Math.max(canvasRect.left, rect.left);
    const top = Math.max(canvasRect.top, rect.top);
    const right = Math.min(canvasRect.right, rect.right);
    const bottom = Math.min(canvasRect.bottom, rect.bottom);
    if (right <= left || bottom <= top) return 0;

    const bx0 = Math.max(0, Math.floor((left - canvasRect.left) * scaleX));
    const by0 = Math.max(0, Math.floor((top - canvasRect.top) * scaleY));
    const bx1 = Math.min(canvas.width, Math.ceil((right - canvasRect.left) * scaleX));
    const by1 = Math.min(canvas.height, Math.ceil((bottom - canvasRect.top) * scaleY));
    const bw = bx1 - bx0;
    const bh = by1 - by0;
    if (bw <= 0 || bh <= 0) return 0;

    const excluded = excludeRects
      .filter(Boolean)
      .map((er) => ({
        x0: Math.floor((er.left - canvasRect.left) * scaleX),
        y0: Math.floor((er.top - canvasRect.top) * scaleY),
        x1: Math.ceil((er.right - canvasRect.left) * scaleX),
        y1: Math.ceil((er.bottom - canvasRect.top) * scaleY),
      }));

    const img = ctx.getImageData(bx0, by0, bw, bh).data;
    let count = 0;
    for (let py = by0; py < by1; py += 1) {
      for (let px = bx0; px < bx1; px += 1) {
        let skip = false;
        for (const er of excluded) {
          if (px >= er.x0 && px < er.x1 && py >= er.y0 && py < er.y1) {
            skip = true;
            break;
          }
        }
        if (skip) continue;
        const idx = ((py - by0) * bw + (px - bx0)) * 4 + 3;
        if (img[idx] > 0) count += 1;
      }
    }
    return count;
  };

  // Sample 3 animation frames so moving comets cannot hide between gaps.
  const occlusionViolations = [];
  let occludedCanvasPixels = 0;
  let maxProtectedAlpha = 0;
  let activeSkywayCanvasPixels = 0;
  let skywayGutterPixels = 0;
  let skywayCrossbarPixels = 0;
  let skywayOrbPixels = 0;

  for (let sampleIdx = 0; sampleIdx < 3; sampleIdx += 1) {
    if (sampleIdx > 0) await waitFrames(6);
    const canvasRect = canvas.getBoundingClientRect();
    const scaleX = canvas.width / Math.max(1, canvasRect.width);
    const scaleY = canvas.height / Math.max(1, canvasRect.height);

    for (const target of protectedTargets) {
      const rawRect = target.el.getBoundingClientRect();
      const r = {
        left: Math.max(0, canvasRect.left, rawRect.left),
        top: Math.max(0, canvasRect.top, rawRect.top),
        right: Math.min(window.innerWidth, canvasRect.right, rawRect.right),
        bottom: Math.min(window.innerHeight, canvasRect.bottom, rawRect.bottom),
      };
      r.width = Math.max(0, r.right - r.left);
      r.height = Math.max(0, r.bottom - r.top);
      if (r.width < 1 || r.height < 1) continue;

      if (isStrictlyOpaqueAboveCanvas(target.el, r)) {
        continue; // Proof A satisfied
      }

      // Proof B: Backing-buffer DPR-scaled getImageData must have maxAlpha === 0.
      const bx = Math.max(0, Math.floor((r.left - canvasRect.left) * scaleX));
      const by = Math.max(0, Math.floor((r.top - canvasRect.top) * scaleY));
      const bx2 = Math.min(canvas.width, Math.ceil((r.right - canvasRect.left) * scaleX));
      const by2 = Math.min(canvas.height, Math.ceil((r.bottom - canvasRect.top) * scaleY));
      const bw = bx2 - bx;
      const bh = by2 - by;
      if (bw <= 0 || bh <= 0) continue;

      const img = ctx.getImageData(bx, by, bw, bh).data;
      let nonZero = 0;
      let localMaxAlpha = 0;
      for (let i = 3; i < img.length; i += 4) {
        const a = img[i];
        if (a > 0) {
          nonZero += 1;
          if (a > localMaxAlpha) localMaxAlpha = a;
        }
      }
      if (nonZero > 0) {
        occludedCanvasPixels += nonZero;
        if (localMaxAlpha > maxProtectedAlpha) maxProtectedAlpha = localMaxAlpha;
        occlusionViolations.push({
          sample: sampleIdx,
          group: target.group,
          id: target.id,
          cssRect: [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)],
          bufferRect: [bx, by, bw, bh],
          nonZeroPixels: nonZero,
          maxAlpha: localMaxAlpha,
        });
      }
    }

    // Anti-blanking check: measure canvas pixels in gutter, crossbar, and orb annulus (excluding readout).
    for (const gutterEl of document.querySelectorAll("[data-flow-gutter]")) {
      const px = countNonZeroInRect(gutterEl.getBoundingClientRect(), canvasRect, scaleX, scaleY);
      skywayGutterPixels += px;
      activeSkywayCanvasPixels += px;
    }
    for (const crossbarEl of document.querySelectorAll("[data-flow-crossbar]")) {
      const px = countNonZeroInRect(crossbarEl.getBoundingClientRect(), canvasRect, scaleX, scaleY);
      skywayCrossbarPixels += px;
      activeSkywayCanvasPixels += px;
    }
    const orbEl = document.querySelector('[data-testid="convergence-orb"]');
    const readoutEl = document.querySelector('[data-testid="convergence-orb-readout"]');
    if (orbEl) {
      const px = countNonZeroInRect(
        orbEl.getBoundingClientRect(),
        canvasRect,
        scaleX,
        scaleY,
        readoutEl ? [readoutEl.getBoundingClientRect()] : [],
      );
      skywayOrbPixels += px;
      activeSkywayCanvasPixels += px;
    }
  }

  // 2. Zero-Scroll Audit
  const SCROLL_CONTAINERS = [
    document.documentElement,
    document.body,
    ...document.querySelectorAll(
      '.radial-root, .center-hub, .window-frame, .hub-zone--overview, .hub-zone--work, [data-testid="zone1-strip"], [data-testid="zone3-picks"], [data-testid="kospi-prime-picks"], [data-testid="manual-order-window"]',
    ),
  ];
  const scrollOverflows = [];
  for (const el of SCROLL_CONTAINERS) {
    if (!(el instanceof HTMLElement)) continue;
    if (el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1) {
      scrollOverflows.push({
        target:
          el.getAttribute("data-testid") ||
          el.getAttribute("data-window-id") ||
          `${el.tagName}.${el.className}`,
        scrollWidth: el.scrollWidth,
        clientWidth: el.clientWidth,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
      });
    }
  }

  // 3. Sibling Badge Overlap Audit
  const BADGE_ROWS = document.querySelectorAll(
    ".top-bar, .window-title, .window-health, .cell-badges, .cell-sub, .scc-header, .order-head",
  );
  const badgeOverlaps = [];
  for (const row of BADGE_ROWS) {
    const kids = [...row.children].filter(
      (c) =>
        c instanceof HTMLElement &&
        getComputedStyle(c).position !== "absolute" &&
        c.getBoundingClientRect().width > 0 &&
        c.getBoundingClientRect().height > 0,
    );
    for (let i = 0; i < kids.length; i += 1) {
      for (let j = i + 1; j < kids.length; j += 1) {
        const area = rectsOverlap(
          kids[i].getBoundingClientRect(),
          kids[j].getBoundingClientRect(),
          1.0,
        );
        if (area > 0) {
          badgeOverlaps.push({
            parent: row.getAttribute("data-testid") || row.className,
            a: kids[i].textContent?.trim().slice(0, 20),
            b: kids[j].textContent?.trim().slice(0, 20),
            overlapPx2: Math.round(area),
          });
        }
      }
    }
  }

  // 4. Cell Truncated "ERROR ..." / Ellipsis & 4-Way Error Count Consistency Audit
  const allCells = [...document.querySelectorAll(".heatmap-cell[data-cell-id]")];
  const truncatedCells = [];
  const domErrorCells = [];
  const verifiedCells = [];
  const liveActiveCells = [];
  const TRUNCATED_ERR_RE = /ERROR\s*\S*(?:\.\.\.|…)|(?:키|비|회|수|지|미|모|연|오|검|출|대)(?:\.\.\.|…)/u;

  for (const cell of allCells) {
    const id = cell.getAttribute("data-cell-id") ?? "?";
    const status = cell.getAttribute("data-cell-status");
    const state = cell.getAttribute("data-cell-state");
    const text = (cell.textContent ?? "").replace(/\s+/g, " ").trim();

    if (status === "error" || state === "error") domErrorCells.push(id);
    if (status === "verified" || state === "live-active" || state === "live-quiet") {
      verifiedCells.push(id);
    }
    if (state === "live-active" || (!state && status === "verified" && !/\b0곳\b/.test(text))) {
      liveActiveCells.push(id);
    }

    if (TRUNCATED_ERR_RE.test(text)) {
      truncatedCells.push({ cellId: id, reason: "regex_ellipsis_text", text });
    }
    for (const sub of cell.querySelectorAll(
      ".cell-state-line, .cell-err-badge, .cell-err-reason, .cell-status-badge, .cell-badge, .attn-pill",
    )) {
      if (sub instanceof HTMLElement && sub.scrollWidth > sub.clientWidth + 1) {
        truncatedCells.push({
          cellId: id,
          reason: "sub_badge_clipped",
          cls: sub.className,
          text: sub.textContent?.trim(),
          scrollWidth: sub.scrollWidth,
          clientWidth: sub.clientWidth,
        });
      }
    }
    const stateLine = cell.querySelector(".cell-state-line");
    if (stateLine && stateLine.firstChild) {
      const range = document.createRange();
      range.selectNodeContents(stateLine);
      const textRect = range.getBoundingClientRect();
      const cellRect = cell.getBoundingClientRect();
      if (textRect.width > 0 && (textRect.left < cellRect.left - 1 || textRect.right > cellRect.right + 1.5)) {
        truncatedCells.push({
          cellId: id,
          reason: "state_line_overflow_cell",
          text: stateLine.textContent?.trim(),
          textRight: Math.round(textRect.right),
          cellRight: Math.round(cellRect.right),
        });
      }
    }
  }

  const topBadgeEl = document.querySelector('[data-testid="data-integrity-badge"]');
  const topBadgeText = (topBadgeEl?.textContent ?? "").replace(/\s+/g, " ").trim();
  const topAttrErr = topBadgeEl?.getAttribute("data-cell-error-count");
  let topBarErrorCount = null;
  if (topAttrErr !== null && topAttrErr !== undefined && /^\d+$/.test(topAttrErr.trim())) {
    topBarErrorCount = Number(topAttrErr.trim());
  } else {
    const topErrMatch = /(?<!커넥터\s*)(?:오류|에러)\s*(\d+)\s*(?:칸|건)/.exec(topBadgeText);
    if (topErrMatch) {
      topBarErrorCount = Number(topErrMatch[1]);
    } else if (/정상\s*100칸/.test(topBadgeText) || (/정상/.test(topBadgeText) && !/오류|에러|확인 중|끊김/.test(topBadgeText))) {
      topBarErrorCount = 0;
    }
  }

  const sccHeaderEl = document.querySelector(".scc-header");
  const sccRootEl = document.querySelector('[data-testid="signal-convergence-core"]');
  const sccHeaderText = (sccHeaderEl?.textContent ?? "").replace(/\s+/g, " ").trim();
  const sccAttrErr =
    sccHeaderEl?.getAttribute("data-error-count") ??
    sccRootEl?.getAttribute("data-error-count");
  let sccErrorCount = null;
  if (sccAttrErr !== null && sccAttrErr !== undefined && /^\d+$/.test(sccAttrErr.trim())) {
    sccErrorCount = Number(sccAttrErr.trim());
  } else if (sccHeaderEl) {
    const sccErrMatch = /(?:수집\s*오류|오류)\s*(\d+)\s*칸/.exec(sccHeaderText);
    sccErrorCount = sccErrMatch ? Number(sccErrMatch[1]) : 0;
  }

  const windowHealthEls = [...document.querySelectorAll('[data-testid^="window-health-"]')];
  let windowBadgeErrorSum = 0;
  for (const wb of windowHealthEls) {
    const attrErr =
      wb.getAttribute("data-error-count") ??
      wb.closest("[data-window-id]")?.getAttribute("data-error-count");
    if (attrErr !== null && attrErr !== undefined && /^\d+$/.test(attrErr.trim())) {
      windowBadgeErrorSum += Number(attrErr.trim());
      continue;
    }
    const t = wb.textContent ?? "";
    const mErr = /(?:오류|ERR(?:OR)?)\s*(\d+)/i.exec(t);
    if (mErr) windowBadgeErrorSum += Number(mErr[1]);
  }

  const c01ToC09DomErrors = domErrorCells.filter((id) => !id.startsWith("C10-"));
  const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true;

  return {
    cellTotal: allCells.length,
    verifiedCellCount: verifiedCells.length,
    liveActiveCellCount: liveActiveCells.length,
    domErrorCellCount: domErrorCells.length,
    c01ToC09DomErrors,
    topBadgeText,
    topBarErrorCount,
    sccHeaderText,
    sccErrorCount,
    windowBadgeCount: windowHealthEls.length,
    windowBadgeErrorSum,
    protectedTargetCount: protectedTargets.length,
    missingGroups,
    occludedCanvasPixels,
    maxProtectedAlpha,
    occlusionViolations: occlusionViolations.slice(0, 12),
    activeSkywayCanvasPixels,
    skywayGutterPixels,
    skywayCrossbarPixels,
    skywayOrbPixels,
    reducedMotion,
    scrollOverflows,
    badgeOverlaps,
    truncatedCells,
  };
};

function evaluateReport(vp, report, failures) {
  console.log(
    `[${vp.name}] cells=${report.cellTotal} V=${report.verifiedCellCount} active=${report.liveActiveCellCount} E=${report.domErrorCellCount} ` +
      `targets=${report.protectedTargetCount} occludedPx=${report.occludedCanvasPixels} maxAlpha=${report.maxProtectedAlpha} ` +
      `skywayPx=${report.activeSkywayCanvasPixels} (gutter=${report.skywayGutterPixels}, cross=${report.skywayCrossbarPixels}, orb=${report.skywayOrbPixels}) ` +
      `overflows=${report.scrollOverflows?.length ?? -1} overlaps=${report.badgeOverlaps?.length ?? -1} truncated=${report.truncatedCells?.length ?? -1}`,
  );

  if (report.fatal) failures.push(`${vp.name}: ${report.fatal}`);
  if (report.cellTotal !== 100) failures.push(`${vp.name}: expected 100 cells, got ${report.cellTotal}`);
  if (report.missingGroups?.length) failures.push(`${vp.name}: missing groups: ${report.missingGroups.join("; ")}`);
  if (report.occludedCanvasPixels !== 0 || report.maxProtectedAlpha !== 0) {
    failures.push(
      `${vp.name}: PIXEL OCCLUSION DETECTED (${report.occludedCanvasPixels} px, maxAlpha=${report.maxProtectedAlpha}): ` +
        JSON.stringify(report.occlusionViolations),
    );
  }
  if (report.liveActiveCellCount > 0 && !report.reducedMotion && report.activeSkywayCanvasPixels === 0) {
    failures.push(
      `${vp.name}: FlowCanvas skyway is completely blank despite ${report.liveActiveCellCount} live-active cells`,
    );
  }
  if (report.scrollOverflows?.length > 0) {
    failures.push(`${vp.name}: scroll overflow: ${JSON.stringify(report.scrollOverflows)}`);
  }
  if (report.badgeOverlaps?.length > 0) {
    failures.push(`${vp.name}: badge overlaps: ${JSON.stringify(report.badgeOverlaps)}`);
  }
  if (report.truncatedCells?.length > 0) {
    failures.push(`${vp.name}: truncated cell status: ${JSON.stringify(report.truncatedCells.slice(0, 6))}`);
  }
  if (report.topBarErrorCount === null) {
    failures.push(`${vp.name}: could not parse error count from top-bar ("${report.topBadgeText}")`);
  } else if (report.topBarErrorCount !== report.domErrorCellCount) {
    failures.push(
      `${vp.name}: top-bar claims ${report.topBarErrorCount} errors ("${report.topBadgeText}") vs ${report.domErrorCellCount} DOM error cells`,
    );
  }
  if (report.sccErrorCount === null) {
    failures.push(`${vp.name}: could not parse error count from scc-header ("${report.sccHeaderText}")`);
  } else if (report.sccErrorCount !== report.domErrorCellCount) {
    failures.push(
      `${vp.name}: scc-header claims ${report.sccErrorCount} errors ("${report.sccHeaderText}") vs ${report.domErrorCellCount} DOM error cells`,
    );
  }
  if (report.windowBadgeCount !== 10) {
    failures.push(`${vp.name}: expected 10 window-health badges, got ${report.windowBadgeCount}`);
  } else if (report.windowBadgeErrorSum !== report.domErrorCellCount) {
    failures.push(
      `${vp.name}: window-health error sum (${report.windowBadgeErrorSum}) !== DOM error cells (${report.domErrorCellCount})`,
    );
  }
  if (process.env.EXPECT_HEALTHY_DB === "1" && report.c01ToC09DomErrors.length > 0) {
    failures.push(
      `${vp.name}: healthy DB must have 0 ERROR cells on C01..C09, found ${report.c01ToC09DomErrors.join(",")}`,
    );
  }
}

async function waitForHydrationPlaywright(page) {
  await page.waitForSelector('[data-cell-id="C01-01"]', { timeout: 10_000 });
  await page.waitForSelector("canvas.flow-canvas, [data-testid='flow-canvas']", { timeout: 10_000 });
  const deadline = Date.now() + 2_500;
  while (Date.now() < deadline) {
    const settled = await page.evaluate(() => {
      const badge = document.querySelector('[data-testid="data-integrity-badge"]');
      const txt = badge?.textContent ?? "";
      return Boolean(badge) && !txt.includes("수신 상태 확인 중");
    });
    if (settled) break;
    await new Promise((r) => setTimeout(r, 120));
  }
}

async function saveScreenshotPaths(captureFn, screenshotsDir, vp) {
  if (!screenshotsDir) return;
  fs.mkdirSync(screenshotsDir, { recursive: true });
  const namedPath = path.join(screenshotsDir, `${vp.name}.png`);
  await captureFn(namedPath);
  if (vp.dpr === 1) {
    const resPath = path.join(screenshotsDir, `${vp.width}x${vp.height}.png`);
    if (resPath !== namedPath) {
      fs.copyFileSync(namedPath, resPath);
    }
  }
}

async function runWithPlaywright(chromium, screenshotsDir, failures) {
  const browser = CDP_HTTP
    ? await chromium.connectOverCDP(CDP_HTTP)
    : await launchPlaywrightBrowser(chromium);

  try {
    let cdpSession = null;
    try {
      for (const vp of VIEWPORTS) {
        const context = CDP_HTTP
          ? browser.contexts()[0]
          : await browser.newContext({
              viewport: { width: vp.width, height: vp.height },
              deviceScaleFactor: vp.dpr,
            });
        if (!context) {
          throw new Error("No browser context found on CDP target");
        }
        const page = CDP_HTTP ? pickPreferredPage(context.pages()) : await context.newPage();
        if (!page) {
          throw new Error("No page found on CDP target");
        }

        if (CDP_HTTP) {
          cdpSession = cdpSession ?? (await context.newCDPSession(page));
          await cdpSession.send("Emulation.setDeviceMetricsOverride", {
            width: vp.width,
            height: vp.height,
            deviceScaleFactor: vp.dpr,
            mobile: false,
          });
          await new Promise((r) => setTimeout(r, 200));
        } else {
          await page.goto(BASE_URL, { waitUntil: "domcontentloaded", timeout: 15_000 });
        }

        await waitForHydrationPlaywright(page);
        const report = await page.evaluate(IN_PAGE_AUDIT_FN, 16);
        evaluateReport(vp, report, failures);
        await saveScreenshotPaths(
          (filePath) => page.screenshot({ path: filePath, fullPage: false }),
          screenshotsDir,
          vp,
        );

        if (!CDP_HTTP) await context.close();
      }
    } finally {
      if (cdpSession) {
        try {
          await cdpSession.send("Emulation.clearDeviceMetricsOverride");
        } catch {
          /* noop */
        }
      }
    }
  } finally {
    if (!CDP_HTTP) {
      await browser.close();
    }
  }
}

async function runWithRawCdp(screenshotsDir, failures) {
  let edgeProcess = null;
  let session = null;
  try {
    let targetCdp = CDP_HTTP;
    if (!targetCdp) {
      edgeProcess = await launchRawHeadlessEdgeCdp();
      targetCdp = edgeProcess.cdpUrl;
    }
    session = await createRawCdpSession(targetCdp, CDP_HTTP ? null : BASE_URL);
    if (!CDP_HTTP) {
      await session.goto(BASE_URL);
    }
    await session.waitReady();

    for (const vp of VIEWPORTS) {
      await session.send("Emulation.setDeviceMetricsOverride", {
        width: vp.width,
        height: vp.height,
        deviceScaleFactor: vp.dpr,
        mobile: false,
      });
      await new Promise((r) => setTimeout(r, 220));
      const report = await session.evaluate(IN_PAGE_AUDIT_FN, 16);
      evaluateReport(vp, report, failures);
      await saveScreenshotPaths(
        (filePath) => session.screenshot(filePath),
        screenshotsDir,
        vp,
      );
    }

    try {
      await session.send("Emulation.clearDeviceMetricsOverride");
    } catch {
      /* noop */
    }
  } finally {
    if (session) await session.close();
    if (edgeProcess) await edgeProcess.dispose();
  }
}

async function runAudit() {
  const { screenshotsDir, help } = parseCliArgs(process.argv.slice(2));
  if (help) {
    printUsage();
    return;
  }

  const failures = [];
  const chromium = await loadPlaywrightChromium();
  if (chromium) {
    await runWithPlaywright(chromium, screenshotsDir, failures);
  } else {
    console.warn("Playwright package not found; falling back to native Node 22 CDP + Microsoft Edge.");
    await runWithRawCdp(screenshotsDir, failures);
  }

  if (failures.length > 0) {
    console.error("Wave 11 Pixel-Occlusion / UI Gate FAILED:\n  - " + failures.join("\n  - "));
    process.exit(1);
  }
  console.log("Wave 11 Pixel-Occlusion = 0 & Dual-Viewport UI Gate PASSED.");
}

runAudit().catch((err) => {
  console.error(err);
  process.exit(1);
});
