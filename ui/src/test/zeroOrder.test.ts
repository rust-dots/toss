/**
 * Zero Order Surface 검사 — UI 어디에도 주문 관련 텍스트·버튼·입력이 없어야 한다.
 * 작업 지시: 매수/매도 주문 버튼, TOSS LIMIT 주문 모달, 1-CLICK ROTATE 주문 실행 버튼,
 * 주문 수량 입력·체결 버튼 금지. 추천 카드는 "참고 가이드" 라벨만.
 * 검사 대상은 코드 본문(주석·문자열 리터럴의 설명문 제외)으로, 주석의 부재 선언은 위반이 아니다.
 */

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

/** 금지된 주문 관련 패턴 (버튼 라벨·모달·입력). */
const FORBIDDEN_PATTERNS: Array<{ re: RegExp; why: string }> = [
  { re: /TOSS\s*LIMIT/i, why: "TOSS LIMIT 주문 모달/버튼" },
  { re: /1-CLICK\s*ROTATE/i, why: "1-CLICK ROTATE 주문 실행 버튼" },
  { re: /매수\s*하기|매도\s*하기| buy now | sell now /i, why: "주문 실행 버튼" },
  { re: /주문\s*수량|order\s*qty|quantity\s*input/i, why: "주문 수량 입력" },
  { re: /체결\s*버튼/i, why: "체결 버튼" },
  { re: /주문\s*실행/i, why: "주문 실행" },
  { re: /<input[^>]*(type="(number|tel)"|주문)/i, why: "주문 관련 입력" },
  { re: /invoke\(\s*["'](submit_order|place_order|send_order)["']/i, why: "주문 IPC 호출" },
];

// 추천 카드에 반드시 있어야 하는 라벨
const REQUIRED_LABEL = "참고 가이드 (실제 주문은 토스 앱/WTS에서 직접 수행)";

describe("Zero Order Surface", () => {
  const files = collectSources(srcDir);

  it("주문 관련 텍스트·버튼·입력이 소스 코드(주석 제외) 어디에도 없다", () => {
    const violations: string[] = [];
    for (const f of files) {
      const text = stripComments(readFileSync(f, "utf8"));
      for (const { re, why } of FORBIDDEN_PATTERNS) {
        if (re.test(text)) violations.push(`${f}: ${why}`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("추천 종목 카드의 참고 가이드 라벨이 존재한다", () => {
    const hub = files.find((f) => f.endsWith("HubTabs.tsx"));
    expect(hub, "HubTabs.tsx가 없다").toBeTruthy();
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
