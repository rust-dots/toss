#!/usr/bin/env node
/**
 * verify_w11_pixel_occlusion.mjs — Wave 11/12 Triple-Viewport Pixel-Occlusion = 0 & UI Contract Gate
 *
 * Dual-mode browser / native WebView2 audit:
 *   - Headless Edge/Chromium: COCKPIT_URL=http://127.0.0.1:8787 node scripts/verify_w11_pixel_occlusion.mjs
 *   - Native Tauri WebView2:  CDP_URL=http://127.0.0.1:9229 EXPECT_TAURI_ORIGIN=1 node scripts/verify_w11_pixel_occlusion.mjs
 *   - Optional screenshots:   --screenshots-dir <dir>
 *   - Origin guard:           --require-tauri-origin (or EXPECT_TAURI_ORIGIN=1)
 *   - Healthy DB check:       EXPECT_HEALTHY_DB=1
 *
 * Verifies across 7 viewport/DPR configs (1480x920 dpr 1/1.5, 2242x1436 dpr 1/1.25/1.5, 3462x1390 dpr 1/2):
 *   1. Gate 2A — 2x outer rail & compact center-hub geometry + symmetric rails + flow gutters.
 *   2. Gate 2B — 100/100 .cell-name zero-truncation (DOM scroll, Range glyph containment, sibling overlap, offscreen probe)
 *      plus zero truncated .cell-state-line / badges.
 *   3. Gate 2C — Tabless 7-module single-screen simultaneous viewport completeness + Zero-Scroll.
 *   4. Gate 2D — Dual-Proof Pixel-Occlusion = 0 (occludedCanvasPixels === 0 && maxProtectedAlpha === 0)
 *      across 3 animation frames on all protected UI groups + chromatic emerald/crimson Flow FX +
 *      zero sibling badge overlaps + 4-way error count consistency.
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
  { name: "desktop-1480x920", width: 1480, height: 920, dpr: 1, tier: "compact" },
  { name: "desktop-1480x920-dpr150", width: 1480, height: 920, dpr: 1.5, tier: "compact" },
  { name: "tauri-live-2242x1436", width: 2242, height: 1436, dpr: 1, tier: "qhd-tauri" },
  { name: "tauri-live-2242x1436-dpr125", width: 2242, height: 1436, dpr: 1.25, tier: "qhd-tauri" },
  { name: "tauri-live-2242x1436-dpr150", width: 2242, height: 1436, dpr: 1.5, tier: "qhd-tauri" },
  { name: "ultrawide-3462x1390", width: 3462, height: 1390, dpr: 1, tier: "ultrawide" },
  { name: "ultrawide-3462x1390-dpr200", width: 3462, height: 1390, dpr: 2, tier: "ultrawide" },
];

const EDGE_PATHS = [
  process.env.MSEDGE_PATH,
  "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
  "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
].filter(Boolean);

function parseCliArgs(argv) {
  let screenshotsDir = null;
  let help = false;
  let requireTauriOrigin = process.env.EXPECT_TAURI_ORIGIN === "1";
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      help = true;
    } else if (arg === "--require-tauri-origin") {
      requireTauriOrigin = true;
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
  return { screenshotsDir, help, requireTauriOrigin };
}

function printUsage() {
  console.log(
    [
      "Usage: node scripts/verify_w11_pixel_occlusion.mjs [--screenshots-dir <dir>] [--require-tauri-origin] [--help]",
      "",
      "Environment variables:",
      "  COCKPIT_URL=<url>        HTTP URL for headless Edge/Chromium (default: http://127.0.0.1:8787)",
      "  CDP_URL=<url>            CDP endpoint for native WebView2 or browser (e.g. http://127.0.0.1:9229)",
      "  EXPECT_TAURI_ORIGIN=1    Assert inspected page URL starts with http(s)://tauri.localhost",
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
    { group: "window-titles", selector: ".window-title", minCount: 10, exactCount: 10 },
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
    {
      group: "command-telemetry-bar",
      selector:
        '[data-testid="command-telemetry-bar"], [data-testid="scorecard-health-strip"], [data-testid="telemetry-situation"], [data-testid="telemetry-scorecard"], [data-testid="scorecard-summary"], [data-testid="telemetry-health"], [data-testid="connector-health-summary"]',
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
      group: "breaking-news-strip",
      selector: '[data-testid="breaking-news-strip"], [data-testid="breaking-flashes-strip"]',
      minCount: 1,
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
      group: "holdings-playbook-strip",
      selector: '[data-testid="holdings-playbook-strip"], [data-testid="watchlist-strip"], [data-testid="playbook-list"]',
      minCount: 1,
    },
    { group: "flow-masked-text", selector: '[data-flow-mask="text"]', minCount: 1 },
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
      const cs = getComputedStyle(el);
      if (cs.display === "none" || cs.display === "contents" || cs.visibility === "hidden") return false;
      const r = el.getBoundingClientRect();
      return r.width > 1 && r.height > 1;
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

  const measureSkywayRect = (rect, canvasRect, scaleX, scaleY, excludeRects = []) => {
    const left = Math.max(canvasRect.left, rect.left);
    const top = Math.max(canvasRect.top, rect.top);
    const right = Math.min(canvasRect.right, rect.right);
    const bottom = Math.min(canvasRect.bottom, rect.bottom);
    if (right <= left || bottom <= top) return { nonZero: 0, emerald: 0, crimson: 0 };

    const bx0 = Math.max(0, Math.floor((left - canvasRect.left) * scaleX));
    const by0 = Math.max(0, Math.floor((top - canvasRect.top) * scaleY));
    const bx1 = Math.min(canvas.width, Math.ceil((right - canvasRect.left) * scaleX));
    const by1 = Math.min(canvas.height, Math.ceil((bottom - canvasRect.top) * scaleY));
    const bw = bx1 - bx0;
    const bh = by1 - by0;
    if (bw <= 0 || bh <= 0) return { nonZero: 0, emerald: 0, crimson: 0 };

    const excluded = excludeRects
      .filter(Boolean)
      .map((er) => ({
        x0: Math.floor((er.left - canvasRect.left) * scaleX),
        y0: Math.floor((er.top - canvasRect.top) * scaleY),
        x1: Math.ceil((er.right - canvasRect.left) * scaleX),
        y1: Math.ceil((er.bottom - canvasRect.top) * scaleY),
      }));

    const img = ctx.getImageData(bx0, by0, bw, bh).data;
    let nonZero = 0;
    let emerald = 0;
    let crimson = 0;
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
        const base = ((py - by0) * bw + (px - bx0)) * 4;
        const a = img[base + 3];
        if (a > 0) {
          nonZero += 1;
          const r = img[base];
          const g = img[base + 1];
          if (g >= 95 && g >= r + 35) emerald += 1;
          else if (r >= 105 && r >= g + 35) crimson += 1;
        }
      }
    }
    return { nonZero, emerald, crimson };
  };

  // Sample 3 animation frames so moving comets cannot hide between gaps.
  const occlusionViolations = [];
  let occludedCanvasPixels = 0;
  let maxProtectedAlpha = 0;
  let activeSkywayCanvasPixels = 0;
  let skywayGutterPixels = 0;
  let skywayCrossbarPixels = 0;
  let skywayOrbPixels = 0;
  let emeraldSkywayPixels = 0;
  let crimsonSkywayPixels = 0;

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

    // Anti-blanking & chromatic Flow FX check across gutter, crossbar, and orb annulus (excluding readout).
    for (const gutterEl of document.querySelectorAll("[data-flow-gutter]")) {
      const m = measureSkywayRect(gutterEl.getBoundingClientRect(), canvasRect, scaleX, scaleY);
      skywayGutterPixels += m.nonZero;
      activeSkywayCanvasPixels += m.nonZero;
      emeraldSkywayPixels += m.emerald;
      crimsonSkywayPixels += m.crimson;
    }
    for (const crossbarEl of document.querySelectorAll("[data-flow-crossbar]")) {
      const m = measureSkywayRect(crossbarEl.getBoundingClientRect(), canvasRect, scaleX, scaleY);
      skywayCrossbarPixels += m.nonZero;
      activeSkywayCanvasPixels += m.nonZero;
      emeraldSkywayPixels += m.emerald;
      crimsonSkywayPixels += m.crimson;
    }
    const orbEl = document.querySelector('[data-testid="convergence-orb"]');
    const readoutEl = document.querySelector('[data-testid="convergence-orb-readout"]');
    if (orbEl) {
      const m = measureSkywayRect(
        orbEl.getBoundingClientRect(),
        canvasRect,
        scaleX,
        scaleY,
        readoutEl ? [readoutEl.getBoundingClientRect()] : [],
      );
      skywayOrbPixels += m.nonZero;
      activeSkywayCanvasPixels += m.nonZero;
      emeraldSkywayPixels += m.emerald;
      crimsonSkywayPixels += m.crimson;
    }
  }

  // Gate 2A: Outer Rail & Compact Center Hub Geometry
  const LEFT_WINDOWS = ["C01", "C10", "C09", "C08", "C07"];
  const RIGHT_WINDOWS = ["C02", "C03", "C04", "C05", "C06"];
  const unionRects = (els) => {
    const rects = els.map((el) => el.getBoundingClientRect()).filter((r) => r.width > 0 && r.height > 0);
    if (rects.length === 0) return null;
    const left = Math.min(...rects.map((r) => r.left));
    const top = Math.min(...rects.map((r) => r.top));
    const right = Math.max(...rects.map((r) => r.right));
    const bottom = Math.max(...rects.map((r) => r.bottom));
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  };
  const leftWinEls = LEFT_WINDOWS.map((id) => document.querySelector(`[data-window-id="${id}"]`)).filter(Boolean);
  const rightWinEls = RIGHT_WINDOWS.map((id) => document.querySelector(`[data-window-id="${id}"]`)).filter(Boolean);
  const leftUnion = unionRects(leftWinEls);
  const rightUnion = unionRects(rightWinEls);

  const railLeftEl = document.querySelector('.rail-left, [data-testid="rail-left"]');
  const railRightEl = document.querySelector('.rail-right, [data-testid="rail-right"]');
  const centerHubEl = document.querySelector('.center-hub, [data-testid="center-hub"]');
  const leftGutterEl = document.querySelector('[data-flow-gutter="left"]');
  const rightGutterEl = document.querySelector('[data-flow-gutter="right"]');

  const railLeftRaw = railLeftEl ? railLeftEl.getBoundingClientRect() : leftUnion;
  const railRightRaw = railRightEl ? railRightEl.getBoundingClientRect() : rightUnion;
  const centerHubRaw = centerHubEl ? centerHubEl.getBoundingClientRect() : null;
  const leftGutterRaw = leftGutterEl ? leftGutterEl.getBoundingClientRect() : null;
  const rightGutterRaw = rightGutterEl ? rightGutterEl.getBoundingClientRect() : null;

  const toBox = (r) =>
    r
      ? {
          left: Math.round(r.left),
          top: Math.round(r.top),
          right: Math.round(r.right),
          bottom: Math.round(r.bottom),
          width: Math.round(r.width),
          height: Math.round(r.height),
        }
      : null;

  const railLeftBox = toBox(railLeftRaw);
  const railRightBox = toBox(railRightRaw);
  const centerHubBox = toBox(centerHubRaw);
  const leftGutterBox = toBox(leftGutterRaw);
  const rightGutterBox = toBox(rightGutterRaw);
  const leftWindowWidthMismatch =
    Boolean(railLeftEl && leftUnion) && Math.abs(railLeftEl.getBoundingClientRect().width - leftUnion.width) > 4;
  const rightWindowWidthMismatch =
    Boolean(railRightEl && rightUnion) && Math.abs(railRightEl.getBoundingClientRect().width - rightUnion.width) > 4;
  const leftHubClearance = centerHubRaw && railLeftRaw ? centerHubRaw.left - railLeftRaw.right : null;
  const rightHubClearance = centerHubRaw && railRightRaw ? railRightRaw.left - centerHubRaw.right : null;

  // Gate 2C: Tabless 7-Module Single-Screen Completeness
  const FORBIDDEN_TAB_SELECTOR =
    '[data-testid="hub-mode-switcher"], .hub-mode-switcher, .hub-tabs, .center-hub [role="tablist"], [role="tabpanel"], [data-testid^="hub-tab-"]';
  const forbiddenTabCount = document.querySelectorAll(FORBIDDEN_TAB_SELECTOR).length;

  const isVisiblyInViewport = (el) => {
    if (!(el instanceof HTMLElement)) return false;
    const cs = getComputedStyle(el);
    if (cs.display === "none" || cs.display === "contents" || cs.visibility === "hidden" || Number(cs.opacity) <= 0.05) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return (
      r.width > 4 &&
      r.height > 4 &&
      r.left >= -1 &&
      r.top >= -1 &&
      r.right <= window.innerWidth + 1 &&
      r.bottom <= window.innerHeight + 1
    );
  };
  const pickVisible = (selector) => [...document.querySelectorAll(selector)].find(isVisiblyInViewport) ?? null;

  const missingSingleScreenModules = [];
  const accountEl = pickVisible('[data-testid="account-summary-strip"]');
  if (!accountEl) missingSingleScreenModules.push("account-summary-strip");

  const situationEl = pickVisible(
    '[data-testid="telemetry-situation"], [data-testid="global-money-flow-strip"], [data-testid="situation-strip"]',
  );
  if (!situationEl) missingSingleScreenModules.push("situation-telemetry");

  const scorecardEl = pickVisible(
    '[data-testid="telemetry-scorecard"], [data-testid="scorecard-summary"], [data-testid="forward-scorecard-strip"], [data-testid="kpi-hit-rate"]',
  );
  const healthEl = pickVisible(
    '[data-testid="telemetry-health"], [data-testid="connector-health-summary"], [data-testid="cell-health-summary"], [data-testid="health-summary-strip"]',
  );
  const telemetryBarEl = document.querySelector('[data-testid="command-telemetry-bar"], [data-testid="scorecard-health-strip"]');
  if (!scorecardEl || (scorecardEl.textContent ?? "").trim().length === 0) {
    missingSingleScreenModules.push("scorecard-summary");
  }
  if (!healthEl || (healthEl.textContent ?? "").trim().length === 0) {
    missingSingleScreenModules.push("connector-health-summary");
  }
  if (telemetryBarEl instanceof HTMLElement && getComputedStyle(telemetryBarEl).display !== "contents") {
    if (!isVisiblyInViewport(telemetryBarEl)) {
      missingSingleScreenModules.push("command-telemetry-bar-viewport");
    } else if (scorecardEl && !telemetryBarEl.contains(scorecardEl)) {
      missingSingleScreenModules.push("scorecard-outside-telemetry-bar");
    } else if (healthEl && !telemetryBarEl.contains(healthEl)) {
      missingSingleScreenModules.push("health-outside-telemetry-bar");
    }
  } else if (centerHubEl) {
    if (scorecardEl && !centerHubEl.contains(scorecardEl)) {
      missingSingleScreenModules.push("scorecard-outside-center-hub");
    }
    if (healthEl && !centerHubEl.contains(healthEl)) {
      missingSingleScreenModules.push("health-outside-center-hub");
    }
  }

  const sccEl = pickVisible('[data-testid="signal-convergence-core"]');
  const sccOrbEl = pickVisible('[data-testid="convergence-orb"]');
  const breakingEl = pickVisible(
    '[data-testid="breaking-news-strip"], [data-testid="breaking-flashes-strip"], [data-testid="breaking-inline"]',
  );
  if (!sccEl || !sccOrbEl) missingSingleScreenModules.push("signal-convergence-core");
  if (!breakingEl) missingSingleScreenModules.push("breaking-news-strip");

  const picksEl = pickVisible('[data-testid="kospi-prime-picks"], [data-testid="zone3-picks"]');
  if (!picksEl) missingSingleScreenModules.push("kospi-prime-picks");

  const MANUAL_NOTICE_TEXT = "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.";
  const manualEl = pickVisible('[data-testid="manual-order-window"]');
  const noticeEl = manualEl
    ? [...manualEl.querySelectorAll(".order-notice")].find(isVisiblyInViewport) ?? null
    : null;
  if (!manualEl) {
    missingSingleScreenModules.push("manual-order-window");
  } else if (!noticeEl || !(noticeEl.textContent ?? "").includes(MANUAL_NOTICE_TEXT)) {
    missingSingleScreenModules.push("manual-order-notice");
  }

  const holdingsEl = pickVisible(
    '[data-testid="holdings-playbook-strip"], [data-testid="watchlist-strip"], [data-testid="playbook-list"]',
  );
  if (!holdingsEl) missingSingleScreenModules.push("holdings-playbook-strip");

  // 2. Zero-Scroll Audit (Root + Rails + Hub + All 7 Modules)
  const scrollOverflows = [];
  for (const [label, rootEl] of [
    ["documentElement", document.documentElement],
    ["body", document.body],
  ]) {
    if (!(rootEl instanceof HTMLElement)) continue;
    if (
      rootEl.scrollWidth > window.innerWidth + 1 ||
      rootEl.scrollHeight > window.innerHeight + 1 ||
      rootEl.scrollWidth > rootEl.clientWidth + 1 ||
      rootEl.scrollHeight > rootEl.clientHeight + 1
    ) {
      scrollOverflows.push({
        target: label,
        scrollWidth: rootEl.scrollWidth,
        clientWidth: rootEl.clientWidth,
        innerWidth: window.innerWidth,
        scrollHeight: rootEl.scrollHeight,
        clientHeight: rootEl.clientHeight,
        innerHeight: window.innerHeight,
      });
    }
  }

  const SCROLL_CONTAINERS = document.querySelectorAll(
    [
      ".rail-left",
      ".rail-right",
      '[data-testid="rail-left"]',
      '[data-testid="rail-right"]',
      ".radial-root",
      ".center-hub",
      '[data-testid="center-hub"]',
      ".window-frame",
      ".hub-zone--overview",
      ".hub-zone--work",
      '[data-testid="zone1-strip"]',
      '[data-testid="account-summary-strip"]',
      '[data-testid="command-telemetry-bar"]',
      '[data-testid="telemetry-situation"]',
      '[data-testid="global-money-flow-strip"]',
      '[data-testid="situation-strip"]',
      '[data-testid="telemetry-scorecard"]',
      '[data-testid="scorecard-summary"]',
      '[data-testid="forward-scorecard-strip"]',
      '[data-testid="telemetry-health"]',
      '[data-testid="connector-health-summary"]',
      '[data-testid="health-summary-strip"]',
      '[data-testid="scorecard-health-strip"]',
      '[data-testid="signal-convergence-core"]',
      '[data-testid="breaking-news-strip"]',
      '[data-testid="breaking-flashes-strip"]',
      '[data-testid="zone3-picks"]',
      '[data-testid="kospi-prime-picks"]',
      '[data-testid="manual-order-window"]',
      '[data-testid="holdings-playbook-strip"]',
      '[data-testid="watchlist-strip"]',
      '[data-testid="playbook-list"]',
    ].join(", "),
  );
  for (const el of SCROLL_CONTAINERS) {
    if (!(el instanceof HTMLElement)) continue;
    if (getComputedStyle(el).display === "contents") continue;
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
    ".top-bar, .window-title, .window-health, .cell-badges, .cell-sub, .scc-header, .order-head, .scorecard-strip, .health-strip, .breaking-strip-head, .holdings-strip-head, .account-connection",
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

  // 4. Gate 2B: 100/100 Cell-Title Zero-Truncation + Status/Ellipsis & 4-Way Error Count Consistency Audit
  const allCells = [...document.querySelectorAll(".heatmap-cell[data-cell-id]")];
  let minCellWidth = Infinity;
  let minCellHeight = Infinity;
  for (const cell of allCells) {
    const cr = cell.getBoundingClientRect();
    if (cr.width > 0 && cr.width < minCellWidth) minCellWidth = cr.width;
    if (cr.height > 0 && cr.height < minCellHeight) minCellHeight = cr.height;
  }
  minCellWidth = Number.isFinite(minCellWidth) ? Math.round(minCellWidth) : 0;
  minCellHeight = Number.isFinite(minCellHeight) ? Math.round(minCellHeight) : 0;

  const cellTitleTruncations = [];
  const cellNameNodes = [...document.querySelectorAll(".heatmap-cell[data-cell-id] .cell-name")];
  if (cellNameNodes.length !== 100) {
    cellTitleTruncations.push({ cellId: "*", reason: "expected_100_cell_names", count: cellNameNodes.length });
  }

  const titleProbe = document.createElement("div");
  Object.assign(titleProbe.style, {
    position: "fixed",
    left: "-99999px",
    top: "0px",
    visibility: "hidden",
    pointerEvents: "none",
    margin: "0",
    height: "auto",
    maxHeight: "none",
    minHeight: "0",
    overflow: "visible",
    textOverflow: "clip",
    webkitLineClamp: "unset",
    webkitBoxOrient: "initial",
    display: "block",
  });
  document.body.appendChild(titleProbe);

  try {
    for (const cell of allCells) {
      const id = cell.getAttribute("data-cell-id") ?? "?";
      const nameEl = cell.querySelector(".cell-name");
      if (!(nameEl instanceof HTMLElement)) {
        cellTitleTruncations.push({ cellId: id, reason: "missing_cell_name" });
        continue;
      }

      const titleText = (nameEl.textContent ?? "").replace(/\s+/g, " ").trim();
      if (titleText.length === 0) {
        cellTitleTruncations.push({ cellId: id, reason: "empty_cell_name" });
        continue;
      }
      if (titleText.endsWith("...") || titleText.endsWith("…") || /(\.\.\.|…)/u.test(titleText)) {
        cellTitleTruncations.push({ cellId: id, reason: "literal_ellipsis_in_title", text: titleText });
      }

      const cellRect = cell.getBoundingClientRect();
      const elRect = nameEl.getBoundingClientRect();
      if (elRect.width <= 1 || elRect.height <= 1) {
        cellTitleTruncations.push({ cellId: id, reason: "zero_size_cell_name", text: titleText });
        continue;
      }

      if (nameEl.scrollWidth > nameEl.clientWidth + 1 || nameEl.scrollHeight > nameEl.clientHeight + 1) {
        cellTitleTruncations.push({
          cellId: id,
          reason: "cell_name_scroll_overflow",
          text: titleText,
          scrollWidth: nameEl.scrollWidth,
          clientWidth: nameEl.clientWidth,
          scrollHeight: nameEl.scrollHeight,
          clientHeight: nameEl.clientHeight,
        });
      }

      if (!rectContains(cellRect, elRect, 0.75)) {
        cellTitleTruncations.push({
          cellId: id,
          reason: "cell_name_clipped_by_parent",
          text: titleText,
          elRect: [Math.round(elRect.left), Math.round(elRect.top), Math.round(elRect.right), Math.round(elRect.bottom)],
          cellRect: [Math.round(cellRect.left), Math.round(cellRect.top), Math.round(cellRect.right), Math.round(cellRect.bottom)],
        });
      }

      const textRange = document.createRange();
      textRange.selectNodeContents(nameEl);
      const textRect = textRange.getBoundingClientRect();
      const clientGlyphRects = [...textRange.getClientRects()].filter((cr) => cr.width > 0.5 && cr.height > 0.5);
      if (
        (textRect.width > 0 && !rectContains(cellRect, textRect, 1.0)) ||
        clientGlyphRects.some((cr) => !rectContains(cellRect, cr, 1.0))
      ) {
        cellTitleTruncations.push({
          cellId: id,
          reason: "cell_name_glyphs_clipped",
          text: titleText,
          textRect: [Math.round(textRect.left), Math.round(textRect.top), Math.round(textRect.right), Math.round(textRect.bottom)],
          cellRect: [Math.round(cellRect.left), Math.round(cellRect.top), Math.round(cellRect.right), Math.round(cellRect.bottom)],
        });
      }

      for (const sibSel of [".cell-badges", ".cell-state-line"]) {
        const sib = cell.querySelector(sibSel);
        if (sib instanceof HTMLElement && sib.getBoundingClientRect().width > 0 && sib.getBoundingClientRect().height > 0) {
          const overlap = rectsOverlap(elRect, sib.getBoundingClientRect(), 0.75);
          if (overlap > 0) {
            cellTitleTruncations.push({
              cellId: id,
              reason: `cell_name_overlaps_${sibSel.slice(1)}`,
              text: titleText,
              overlapPx2: Math.round(overlap),
            });
          }
        }
      }

      const cs = getComputedStyle(nameEl);
      const hasLineClamp = cs.webkitLineClamp && cs.webkitLineClamp !== "none" && cs.webkitLineClamp !== "0";
      const hasEllipsis = cs.textOverflow === "ellipsis";
      const clipsOverflow = cs.overflow !== "visible" || cs.overflowX !== "visible" || cs.overflowY !== "visible";
      if (hasLineClamp || hasEllipsis || clipsOverflow) {
        titleProbe.style.width = `${elRect.width}px`;
        titleProbe.style.boxSizing = cs.boxSizing;
        titleProbe.style.padding = cs.padding;
        titleProbe.style.fontFamily = cs.fontFamily;
        titleProbe.style.fontSize = cs.fontSize;
        titleProbe.style.fontWeight = cs.fontWeight;
        titleProbe.style.lineHeight = cs.lineHeight;
        titleProbe.style.letterSpacing = cs.letterSpacing;
        titleProbe.style.wordBreak = cs.wordBreak;
        titleProbe.style.overflowWrap = cs.overflowWrap;
        titleProbe.style.fontKerning = cs.fontKerning;
        titleProbe.style.fontVariantNumeric = cs.fontVariantNumeric;
        titleProbe.style.fontFeatureSettings = cs.fontFeatureSettings;
        titleProbe.style.whiteSpace = hasEllipsis && cs.whiteSpace === "nowrap" ? "nowrap" : cs.whiteSpace;
        titleProbe.textContent = nameEl.textContent;

        const probeRect = titleProbe.getBoundingClientRect();
        if (titleProbe.scrollWidth > elRect.width + 1.5 || probeRect.height > elRect.height + 1.5) {
          cellTitleTruncations.push({
            cellId: id,
            reason: "computed_clamp_or_ellipsis_truncation",
            text: titleText,
            webkitLineClamp: cs.webkitLineClamp,
            textOverflow: cs.textOverflow,
            overflow: cs.overflow,
            elSize: [Math.round(elRect.width), Math.round(elRect.height)],
            naturalSize: [Math.round(titleProbe.scrollWidth), Math.round(probeRect.height)],
          });
        }
      }
    }
  } finally {
    titleProbe.remove();
  }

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
    } else if (/^커넥터\s*(?:오류|에러)\s*\d+\s*건$/.test(topBadgeText)) {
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

  const directionalWindowTapCount = [...document.querySelectorAll("[data-window-id]")].filter((winEl) => {
    const activeInWin = [...winEl.querySelectorAll('.heatmap-cell[data-cell-state="live-active"]')];
    if (activeInWin.length === 0) return false;
    let bestCell = activeInWin[0];
    let bestMeter = -1;
    for (const c of activeInWin) {
      const meterEl = c.querySelector(".cell-meter");
      const m = /--cell-meter-pct:\s*([0-9.]+)/.exec(meterEl?.getAttribute("style") ?? "");
      const pct = m ? Number(m[1]) : -1;
      if (pct > bestMeter) {
        bestMeter = pct;
        bestCell = c;
      }
    }
    const target = bestMeter >= 0 ? bestCell : null;
    if (target) {
      return (
        target.getAttribute("data-tone") === "bull" ||
        target.getAttribute("data-tone") === "bear" ||
        target.hasAttribute("data-mine")
      );
    }
    return activeInWin.some(
      (cell) =>
        cell.getAttribute("data-tone") === "bull" ||
        cell.getAttribute("data-tone") === "bear" ||
        cell.hasAttribute("data-mine"),
    );
  }).length;

  const modalOpen =
    document.querySelector(".toss-connect-modal[open], dialog[open], [aria-modal='true']:not(dialog)") !== null;
  const c01ToC09DomErrors = domErrorCells.filter((id) => !id.startsWith("C10-"));
  const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches === true;
  const finalCanvasRect = canvas.getBoundingClientRect();

  return {
    pageUrl: window.location.href,
    innerWidth: window.innerWidth,
    innerHeight: window.innerHeight,
    devicePixelRatio: window.devicePixelRatio,
    canvasCssWidth: Math.round(finalCanvasRect.width),
    canvasCssHeight: Math.round(finalCanvasRect.height),
    canvasBackingWidth: canvas.width,
    canvasBackingHeight: canvas.height,
    railLeftBox,
    railRightBox,
    centerHubBox,
    leftGutterBox,
    rightGutterBox,
    leftWindowWidthMismatch,
    rightWindowWidthMismatch,
    leftHubClearance,
    rightHubClearance,
    minCellWidth,
    minCellHeight,
    forbiddenTabCount,
    missingSingleScreenModules,
    cellTitleTruncations,
    cellTotal: allCells.length,
    verifiedCellCount: verifiedCells.length,
    liveActiveCellCount: liveActiveCells.length,
    directionalWindowTapCount,
    modalOpen,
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
    emeraldSkywayPixels,
    crimsonSkywayPixels,
    chromaticSkywayPixels: emeraldSkywayPixels + crimsonSkywayPixels,
    reducedMotion,
    scrollOverflows,
    badgeOverlaps,
    truncatedCells,
  };
};

function verifyPngCapture(filePath, vp, failures) {
  if (!fs.existsSync(filePath)) {
    failures.push(`${vp.name}: missing screenshot ${filePath}`);
    return;
  }
  const buf = fs.readFileSync(filePath);
  if (buf.length < 15_000) {
    failures.push(`${vp.name}: suspiciously small PNG (${buf.length}B) at ${filePath}`);
    return;
  }
  const sig = "89504e470d0a1a0a";
  if (buf.subarray(0, 8).toString("hex") !== sig || buf.subarray(12, 16).toString("ascii") !== "IHDR") {
    failures.push(`${vp.name}: invalid PNG/IHDR header at ${filePath}`);
    return;
  }
  const pngW = buf.readUInt32BE(16);
  const pngH = buf.readUInt32BE(20);
  const expW = Math.round(vp.width * vp.dpr);
  const expH = Math.round(vp.height * vp.dpr);
  const exactMatch = Math.abs(pngW - expW) <= 2 && Math.abs(pngH - expH) <= 2;
  // An external native HWND WebView2 session captures its physical OS DPI surface (e.g. 1.5x);
  // accept exact CSS aspect-ratio physical captures while keeping JS/Canvas DPR strict in evaluateReport.
  const hostAspectMatch =
    Boolean(CDP_HTTP) &&
    pngW >= vp.width - 2 &&
    pngH >= vp.height - 2 &&
    Math.abs(pngW / vp.width - pngH / vp.height) <= 0.005;
  if (!exactMatch && !hostAspectMatch) {
    failures.push(`${vp.name}: PNG IHDR ${pngW}x${pngH} !== expected ${expW}x${expH} (${path.basename(filePath)})`);
  }
}

function evaluateReport(vp, report, failures, { requireTauriOrigin = false } = {}) {
  console.log(
    `[${vp.name}] inner=${report.innerWidth}x${report.innerHeight}@${report.devicePixelRatio} ` +
      `rails=${report.railLeftBox?.width ?? "?"}/${report.railRightBox?.width ?? "?"} hub=${report.centerHubBox?.width ?? "?"} ` +
      `cellMin=${report.minCellWidth}x${report.minCellHeight} titleTrunc=${report.cellTitleTruncations?.length ?? -1} ` +
      `tabs=${report.forbiddenTabCount ?? -1} missingMod=${report.missingSingleScreenModules?.length ?? -1} ` +
      `cells=${report.cellTotal} V=${report.verifiedCellCount} active=${report.liveActiveCellCount} E=${report.domErrorCellCount} ` +
      `targets=${report.protectedTargetCount} occludedPx=${report.occludedCanvasPixels} maxAlpha=${report.maxProtectedAlpha} ` +
      `skywayPx=${report.activeSkywayCanvasPixels} (gutter=${report.skywayGutterPixels}, cross=${report.skywayCrossbarPixels}, orb=${report.skywayOrbPixels}, em=${report.emeraldSkywayPixels}, cr=${report.crimsonSkywayPixels}) ` +
      `overflows=${report.scrollOverflows?.length ?? -1} overlaps=${report.badgeOverlaps?.length ?? -1} truncated=${report.truncatedCells?.length ?? -1}`,
  );

  if (report.fatal) failures.push(`${vp.name}: ${report.fatal}`);
  if (requireTauriOrigin && !/^https?:\/\/tauri\.localhost\b/i.test(String(report.pageUrl ?? ""))) {
    failures.push(`${vp.name}: expected http(s)://tauri.localhost origin, got ${JSON.stringify(report.pageUrl)}`);
  }

  // Settlement & DPR backing buffer assertions
  if (Math.abs((report.innerWidth ?? 0) - vp.width) > 1 || Math.abs((report.innerHeight ?? 0) - vp.height) > 1) {
    failures.push(`${vp.name}: inner viewport ${report.innerWidth}x${report.innerHeight} !== expected ${vp.width}x${vp.height}`);
  }
  if (Math.abs((report.devicePixelRatio ?? 0) - vp.dpr) > 0.05) {
    failures.push(`${vp.name}: devicePixelRatio ${report.devicePixelRatio} !== expected ${vp.dpr}`);
  }
  const expectedCanvasDpr = Math.min(vp.dpr, 2);
  if (
    Math.abs((report.canvasBackingWidth ?? 0) - Math.round((report.canvasCssWidth ?? 0) * expectedCanvasDpr)) > 2 ||
    Math.abs((report.canvasBackingHeight ?? 0) - Math.round((report.canvasCssHeight ?? 0) * expectedCanvasDpr)) > 2
  ) {
    failures.push(
      `${vp.name}: FlowCanvas backing ${report.canvasBackingWidth}x${report.canvasBackingHeight} !== css ${report.canvasCssWidth}x${report.canvasCssHeight} * ${expectedCanvasDpr}`,
    );
  }

  // Gate 2A: Outer Rail & Compact Hub Geometry
  if (!report.railLeftBox || !report.railRightBox || !report.centerHubBox) {
    failures.push(
      `${vp.name}: missing rail/hub geometry (left=${Boolean(report.railLeftBox)}, right=${Boolean(report.railRightBox)}, hub=${Boolean(report.centerHubBox)})`,
    );
  } else {
    if (report.leftWindowWidthMismatch || report.rightWindowWidthMismatch) {
      failures.push(`${vp.name}: rail wrapper width mismatches window union width`);
    }
    if (Math.abs(report.railLeftBox.width - report.railRightBox.width) > 2) {
      failures.push(`${vp.name}: asymmetric rails ${report.railLeftBox.width}px vs ${report.railRightBox.width}px`);
    }
    if ((report.leftHubClearance ?? -1) < 7.5 || (report.rightHubClearance ?? -1) < 7.5) {
      failures.push(
        `${vp.name}: insufficient rail-to-hub clearance (left=${report.leftHubClearance}, right=${report.rightHubClearance})`,
      );
    }
    if (vp.width === 1480) {
      if (report.railLeftBox.width < 440 || report.railRightBox.width < 440) {
        failures.push(`${vp.name}: expected rail width >= 440px, got ${report.railLeftBox.width}/${report.railRightBox.width}`);
      }
      if (report.centerHubBox.width < 480) {
        failures.push(`${vp.name}: expected hub width >= 480px, got ${report.centerHubBox.width}`);
      }
      if ((report.leftGutterBox?.width ?? 0) < 8 || (report.rightGutterBox?.width ?? 0) < 8) {
        failures.push(
          `${vp.name}: expected flow gutter >= 8px, got ${report.leftGutterBox?.width ?? 0}/${report.rightGutterBox?.width ?? 0}`,
        );
      }
    } else if (vp.width === 2242) {
      if (report.railLeftBox.width < 640 || report.railRightBox.width < 640) {
        failures.push(`${vp.name}: expected rail width >= 640px, got ${report.railLeftBox.width}/${report.railRightBox.width}`);
      }
      if (report.centerHubBox.width < 640 || report.centerHubBox.width > 880) {
        failures.push(`${vp.name}: expected hub width in [640, 880], got ${report.centerHubBox.width}`);
      }
      if (report.minCellWidth < 116) {
        failures.push(`${vp.name}: expected minCellWidth >= 116px, got ${report.minCellWidth}`);
      }
      if ((report.leftGutterBox?.width ?? 0) < 12 || (report.rightGutterBox?.width ?? 0) < 12) {
        failures.push(
          `${vp.name}: expected flow gutter >= 12px, got ${report.leftGutterBox?.width ?? 0}/${report.rightGutterBox?.width ?? 0}`,
        );
      }
    } else if (vp.width === 3462) {
      if (report.railLeftBox.width < 960 || report.railRightBox.width < 960) {
        failures.push(`${vp.name}: expected rail width >= 960px, got ${report.railLeftBox.width}/${report.railRightBox.width}`);
      }
      if (report.centerHubBox.width < 920 || report.centerHubBox.width > 1350) {
        failures.push(`${vp.name}: expected hub width in [920, 1350], got ${report.centerHubBox.width}`);
      }
      if (report.minCellWidth < 178) {
        failures.push(`${vp.name}: expected minCellWidth >= 178px, got ${report.minCellWidth}`);
      }
      if ((report.leftGutterBox?.width ?? 0) < 16 || (report.rightGutterBox?.width ?? 0) < 16) {
        failures.push(
          `${vp.name}: expected flow gutter >= 16px, got ${report.leftGutterBox?.width ?? 0}/${report.rightGutterBox?.width ?? 0}`,
        );
      }
    }
  }

  // Gate 2B: 100/100 Cell-Title Zero-Truncation
  if (report.cellTitleTruncations?.length > 0) {
    failures.push(
      `${vp.name}: cell title truncation (${report.cellTitleTruncations.length}): ${JSON.stringify(report.cellTitleTruncations.slice(0, 6))}`,
    );
  }

  // Gate 2C: Tabless 7-Module Single-Screen Completeness
  if ((report.forbiddenTabCount ?? 0) !== 0) {
    failures.push(`${vp.name}: expected 0 forbidden hub tabs/tabpanels, found ${report.forbiddenTabCount}`);
  }
  if (report.missingSingleScreenModules?.length > 0) {
    failures.push(`${vp.name}: missing/clipped single-screen modules: ${report.missingSingleScreenModules.join(", ")}`);
  }

  // Gate 2D: Dual-Proof Pixel-Occlusion, Chromatic Flow FX & 4-Way Error Consistency
  if (report.cellTotal !== 100) failures.push(`${vp.name}: expected 100 cells, got ${report.cellTotal}`);
  if (report.missingGroups?.length) failures.push(`${vp.name}: missing groups: ${report.missingGroups.join("; ")}`);
  if (report.occludedCanvasPixels !== 0 || report.maxProtectedAlpha !== 0) {
    failures.push(
      `${vp.name}: PIXEL OCCLUSION DETECTED (${report.occludedCanvasPixels} px, maxAlpha=${report.maxProtectedAlpha}): ` +
        JSON.stringify(report.occlusionViolations),
    );
  }
  if (report.liveActiveCellCount > 0 && !report.reducedMotion && !report.modalOpen) {
    if (
      report.activeSkywayCanvasPixels === 0 ||
      report.skywayGutterPixels === 0 ||
      report.skywayCrossbarPixels === 0 ||
      report.skywayOrbPixels === 0
    ) {
      failures.push(
        `${vp.name}: FlowCanvas skyway is blank (gutter=${report.skywayGutterPixels}, cross=${report.skywayCrossbarPixels}, orb=${report.skywayOrbPixels}) despite ${report.liveActiveCellCount} live-active cells`,
      );
    }
    if ((report.directionalWindowTapCount ?? 0) > 0 && (report.chromaticSkywayPixels ?? 0) === 0) {
      failures.push(
        `${vp.name}: FlowCanvas rendered 0 emerald/crimson pixels despite ${report.directionalWindowTapCount} directional windows`,
      );
    }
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

async function saveScreenshotPaths(captureFn, screenshotsDir, vp, failures) {
  if (!screenshotsDir) return;
  fs.mkdirSync(screenshotsDir, { recursive: true });
  const namedPath = path.join(screenshotsDir, `${vp.name}.png`);
  await captureFn(namedPath);
  verifyPngCapture(namedPath, vp, failures);
  if (vp.dpr === 1) {
    const resPath = path.join(screenshotsDir, `${vp.width}x${vp.height}.png`);
    if (resPath !== namedPath) {
      fs.copyFileSync(namedPath, resPath);
      verifyPngCapture(resPath, vp, failures);
    }
  }
}

async function runWithPlaywright(chromium, screenshotsDir, failures, auditOpts) {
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
        } else {
          await page.goto(BASE_URL, { waitUntil: "domcontentloaded", timeout: 15_000 });
        }

        await waitForHydrationPlaywright(page);
        await page.evaluate(async () => {
          await document.fonts?.ready;
          window.dispatchEvent(new Event("resize"));
        });
        await new Promise((r) => setTimeout(r, 250));

        const report = await page.evaluate(IN_PAGE_AUDIT_FN, 16);
        evaluateReport(vp, report, failures, auditOpts);
        await saveScreenshotPaths(
          (filePath) => page.screenshot({ path: filePath, fullPage: false }),
          screenshotsDir,
          vp,
          failures,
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
    await browser.close().catch(() => {});
  }
}

async function runWithRawCdp(screenshotsDir, failures, auditOpts) {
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
      await session.evaluate(async () => {
        await document.fonts?.ready;
        window.dispatchEvent(new Event("resize"));
      });
      await new Promise((r) => setTimeout(r, 250));

      const report = await session.evaluate(IN_PAGE_AUDIT_FN, 16);
      evaluateReport(vp, report, failures, auditOpts);
      await saveScreenshotPaths(
        (filePath) => session.screenshot(filePath),
        screenshotsDir,
        vp,
        failures,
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
  const { screenshotsDir, help, requireTauriOrigin } = parseCliArgs(process.argv.slice(2));
  if (help) {
    printUsage();
    return;
  }

  const failures = [];
  const auditOpts = { requireTauriOrigin };
  const chromium = await loadPlaywrightChromium();
  if (chromium) {
    await runWithPlaywright(chromium, screenshotsDir, failures, auditOpts);
  } else {
    console.warn("Playwright package not found; falling back to native Node 22 CDP + Microsoft Edge.");
    await runWithRawCdp(screenshotsDir, failures, auditOpts);
  }

  if (failures.length > 0) {
    console.error("Wave 12 Triple-Viewport Pixel-Occlusion / UI Gate FAILED:\n  - " + failures.join("\n  - "));
    process.exit(1);
  }
  console.log("Wave 12 Triple-Viewport Pixel-Occlusion = 0 & UI Contract Gate PASSED (7/7 configs).");
  process.exit(0);
}

runAudit().catch((err) => {
  console.error(err);
  process.exit(1);
});
