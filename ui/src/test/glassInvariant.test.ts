/**
 * 불변식 검사 — 설계서 §5.6-5:
 * `backdrop-filter: blur`는 .window-frame(10)에만 적용.
 * .heatmap-cell(100개) 등 그 외 요소에는 절대 금지.
 */

import { describe, expect, it } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const srcDir = join(__dirname, "..");
const cssFiles = collectCss(srcDir);

function collectCss(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "node_modules" || entry.name === "dist") continue;
      out.push(...collectCss(p));
    } else if (entry.name.endsWith(".css")) {
      out.push(p);
    }
  }
  return out;
}

function readAll(): string {
  return cssFiles
    .map((f) => readFileSync(f, "utf8"))
    .join("\n")
    // 주석 제거 후 검사 (주석의 한글이 파서 오검출을 일으키지 않도록)
    .replace(/\/\*[\s\S]*?\*\//g, "");
}

/** CSS에서 backdrop-filter 선언을 담은 규칙의 선택자 목록을 추출. */
function selectorsWithBackdropFilter(css: string): string[] {
  const selectors: string[] = [];
  const ruleRe = /([^{}]+)\{([^{}]*)\}/g;
  let m: RegExpExecArray | null;
  while ((m = ruleRe.exec(css)) !== null) {
    const body = m[2];
    if (/backdrop-filter\s*:/i.test(body)) {
      selectors.push(m[1].trim());
    }
  }
  return selectors;
}

describe("glassmorphism 성능 불변식", () => {
  it("backdrop-filter를 사용하는 선택자는 .window-frame뿐이다", () => {
    const css = readAll();
    const selectors = selectorsWithBackdropFilter(css);
    expect(selectors).toEqual([".window-frame"]);
  });

  it(".heatmap-cell 규칙(및 그 조합)에는 backdrop-filter가 없다", () => {
    const css = readAll();
    for (const sel of selectorsWithBackdropFilter(css)) {
      expect(sel).not.toMatch(/heatmap-cell/i);
    }
  });

  it("CSS 내 backdrop-filter 선언 총 개수는 4개 이하다", () => {
    const css = readAll().replace(/\/\*[\s\S]*?\*\//g, "");
    const count = (css.match(/backdrop-filter\s*:/gi) ?? []).length;
    expect(count).toBeLessThanOrEqual(4);
  });
});

describe("레이아웃 구성", () => {
  it("10개 창(grid-area C01..C10)과 중앙 허브가 CSS 그리드에 정의되어 있다", () => {
    const css = readAll();
    expect(css).toMatch(/\.radial-root\s*\{/);
    // grid-template-areas 선언 본문만 추출해 area 토큰을 검사한다
    const areasMatch = css.match(/grid-template-areas\s*:\s*([^;]+);/);
    expect(areasMatch, "grid-template-areas 선언이 없다").toBeTruthy();
    const tokens = new Set(areasMatch![1].match(/[A-Za-z0-9]+/g) ?? []);
    for (const area of ["C01", "C02", "C03", "C04", "C05", "C06", "C07", "C08", "C09", "C10", "hub", "gutterL", "gutterR"]) {
      expect(tokens.has(area), `grid area 토큰 누락: ${area}`).toBe(true);
    }
    expect(css).toMatch(/grid-area:\s*hub/);
    expect(css).toContain('--signal-green: #00E676');
    expect(css).toContain('--signal-red: #FF5252');
    expect(css).not.toContain("repeating-linear-gradient");
    expect(css).toContain("var(--rail-width) var(--conduit-w) minmax(0, 1fr) var(--conduit-w) var(--rail-width)");
  });

  it("허브 바닥과 불투명 카드 사이에 캔버스를 그린다", () => {
    const css = readAll();
    expect(css).toMatch(/\.center-hub::before \{[^}]*z-index: 0;[^}]*background: var\(--bg-panel\)/);
    expect(css).toMatch(/\.flow-canvas \{[^}]*position: absolute;[^}]*z-index: 1;/);
    expect(css).toMatch(/\.window-frame \{[^}]*z-index: 2;[^}]*background-color: var\(--bg-panel\)/);
    expect(css).toMatch(/\.scc-item \{[^}]*z-index: 2;[^}]*background-color: var\(--bg-panel\)/);
    expect(css.match(/\.center-hub \{[^}]*\}/g)?.join("")).not.toMatch(/z-index|isolation|filter|transform/);
  });
});
