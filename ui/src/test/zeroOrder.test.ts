/** 수동 창의 사람 확인 계약과 기존 읽기 전용 표면을 검증한다. */

import { describe, expect, it } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const srcDir = join(__dirname, "..");

function collectSources(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "node_modules" || entry.name === "dist") continue;
      out.push(...collectSources(p));
    } else if (/\.(tsx?|css|html)$/.test(entry.name) && !/\.test\.[jt]sx?$/.test(entry.name)) {
      out.push(p);
    }
  }
  return out;
}

/** 주석 제거 (라인/블록). 문자열 리터럴 내부는 간단히 보존한다(코드 검사 목적에 충분). */
function stripComments(src: string): string {
  // 블록 주석
  let out = src.replace(/\/\*[\s\S]*?\*\//g, "");
  // 라인 주석 (// …)
  out = out.replace(/^\s*\/\/.*$/gm, "");
  return out;
}

const GLOBAL_PATTERNS: Array<{ re: RegExp; why: string }> = [
  { re: /TOSS\s*LIMIT/i, why: "TOSS LIMIT 주문 모달/버튼" },
  { re: /1-CLICK\s*ROTATE/i, why: "1-CLICK ROTATE 주문 실행 버튼" },
  { re: /\b(?:submit_order|place_order|send_order|execute_auto_order|auto_trade)\b/i, why: "금지된 주문 IPC 호출" },
  { re: /\/api\/orders\b/i, why: "레거시 경로 접근" },
];
const READ_ONLY_PATTERNS: Array<{ re: RegExp; why: string }> = [
  { re: /매수\s*하기|매도\s*하기| buy now | sell now /i, why: "주문 실행 버튼" },
  { re: /주문\s*수량|order\s*qty|quantity\s*input/i, why: "주문 수량 입력" },
  { re: /체결\s*버튼/i, why: "체결 버튼" },
  { re: /주문\s*실행/i, why: "주문 실행" },
  { re: /<input[^>]*(type="(number|tel)"|주문)/i, why: "주문 관련 입력" },
];

// 추천 카드에 반드시 있어야 하는 라벨
const REQUIRED_LABEL = "참고 가이드 · 토스 주문은 직접 확인";

describe("Zero Order Surface", () => {
  const files = collectSources(srcDir);

  it("레거시 호출이 없고 읽기 전용 화면에 주문 입력이 없다", () => {
    const violations: string[] = [];
    for (const f of files) {
      const text = stripComments(readFileSync(f, "utf8"));
      const patterns = f.endsWith("ManualOrderWindow.tsx") ? GLOBAL_PATTERNS : [...GLOBAL_PATTERNS, ...READ_ONLY_PATTERNS];
      for (const { re, why } of patterns) {
        if (re.test(text)) violations.push(`${f}: ${why}`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("수동 창은 두 명시적 클릭 핸들러에서만 확인 증표를 만든다", () => {
    const manual = readFileSync(join(srcDir, "components", "ManualOrderWindow.tsx"), "utf8");
    expect(manual).not.toMatch(/\b(?:useEffect|setInterval|setTimeout)\b/);
    expect(manual.match(/\buser_confirmed\s*:\s*true\b/g)).toHaveLength(2);
    expect(manual).toMatch(/onClick=\{handleManualConfirmClick\}/);
    expect(manual).toMatch(/onClick=\{\(\) => handleCancelClick\(/);
    expect(manual).toMatch(/>\s*사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다\. 자동 주문은 없습니다\.\s*</);
    for (const source of files.filter((name) => !name.endsWith("ManualOrderWindow.tsx") && !name.endsWith("types.ts"))) {
      expect(readFileSync(source, "utf8")).not.toMatch(/\buser_confirmed\s*:\s*true\b/);
    }
  });

  it("추천 종목 카드의 참고 가이드 라벨이 존재한다", () => {
    const hub = files.find((f) => f.endsWith("KospiPrimePicks.tsx"));
    expect(hub, "KospiPrimePicks.tsx가 없다").toBeTruthy();
    const text = readFileSync(hub!, "utf8");
    expect(text).toContain(REQUIRED_LABEL);
  });

  it("참고 가격 필드는 ref_entry/ref_target/ref_stop (주문 필드 아님)만 쓴다", () => {
    const types = readFileSync(join(srcDir, "api", "types.ts"), "utf8");
    expect(types).toMatch(/ref_entry:\s*number \| null/);
    expect(types).toMatch(/ref_target:\s*number \| null/);
    expect(types).toMatch(/ref_stop:\s*number \| null/);
    expect(types).not.toMatch(/order_(qty|price|side)/);
  });
});
