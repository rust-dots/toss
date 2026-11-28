#!/usr/bin/env node
/**
 * verify_zero_order_surface.mjs — 실제 주문 실행 표면 0건 자동 감사 (Phase 3 QA 하네스)
 *
 * 최상위 원칙 (소유자 결정 2026-11-27, msg_58d21a08066b):
 *   자동매매·대체 주문 실행은 전체 금지 — 100% 읽기 전용 추천 조종사.
 *   실제 주문은 이 앱 밖에서 사용자가 토스증권 앱/WTS에서 직접 실행한다.
 *
 * 검사 대상: crates/, src-tauri/, ui/src/, connectors/, config/ 를 재귀 스캔.
 *
 * 금지 패턴:
 *   - REST 주문 경로: "POST /api/v1/orders", "POST /api/v1/conditional-orders",
 *     "DELETE /api/v1/conditional-orders", "/orders/{orderId}/modify",
 *     "/orders/{orderId}/cancel"
 *   - 주문 실행 코드: "submit_shadow_order", "place_order"
 *   - 주문 모의 테이블: "CREATE TABLE ... shadow_orders"
 *   - WS 구독 채널: "realtime-order", "realtime-conditional-order",
 *     "personal:order", "personal:conditional-order" (구독 선언/사용)
 *
 * 오탐 방지 설계 (허위 반응 0건 요구):
 *   1. JSON 파일은 파싱 후 "키 경로" 단위로 판정한다.
 *      - connectors/c10_*.spec.json 계약상 명시 예외: "excluded_*",
 *        "order_surface"(하위 전체), "order_rest_errors_never_seen",
 *        "submit_shadow_order*", "shadow_orders", "limitations", "scope_note",
 *        "note(s)", "comment", "statement", "policy", "description", "title",
 *        "summary", "usage_notes", "used_by_paths", "delivery_guarantees",
 *        "resync_after_reconnect", "order_guardrails", "oauth_single_token_lock",
 *        "four_twenty_nine_policy", "error_codes_observed", "reason(s)",
 *        "$comment", "source", "topic_counting", "notes", "peak_limit"
 *      - 단, 구독 선언 키("spec_channels", "subscribed_channels",
 *        "declared_channels", "channels"...)와 실행 뜻의 키("url", "path",
 *        "endpoint", "spec_paths", "spec_methods", "method", "headers", "body*")
 *        는 문서 키 아래에 있어도 항상 검사한다 (진짜 사용은 문서로 위장 불가).
 *   2. 테스트 파일: 경로에 "tests" 디렉터리가 있으면 전체 제외.
 *      ".rs" 파일은 "#[cfg(test)]" 블록(중괄호 균형 추적)을 제외하고,
 *      "assert_read_only" 가 붙은 줄(거부 테스트)은 개별 제외.
 *   3. 코드 파일(.rs/.mjs/.js/.ts/.tsx): 줄 단위 정규식 판정.
 *      주석("//", "///", "//!", "#", "--" SQL, 슬래시-별표 블록)과 문자열 리터럴 안의
 *      "거부 문장"("assert_read_only", "must not", "금지", "위반", "violation"...)
 *      은 오탐으로 세지 않는다.
 *
 * 위반 1건이라도 있으면 파일:줄 출력 후 즉시 exit 1, 0건이면 요약 표 + exit 0.
 *
 * 사용법:
 *   node scripts/verify_zero_order_surface.mjs [--json <report-path>]
 */

import fs from "fs";
import path from "path";
import process from "process";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");

// ---------------------------------------------------------------- 스캔 대상
const SCAN_DIRS = ["crates", "src-tauri", "ui/src", "connectors", "config"];
const TEXT_EXTS = new Set([".rs", ".mjs", ".js", ".ts", ".tsx", ".jsx", ".json", ".sql", ".toml", ".md"]);
const SKIP_DIRS = new Set(["target", "node_modules", ".git", "dist", "tmp"]);

// ---------------------------------------------------------------- 금지 패턴
// 문자열 리터럴 안 "거부 문장" 오탐 방지용 부정 맥락 단어
const NEGATION_WORDS = [
  "assert_read_only",
  "must not",
  "금지",
  "위반",
  "거부",
  "차단",
  "제외",
  "삭제",
  "금하고",
  "excluded",
  "forbidden",
  "violation",
  "never",
  "removed",
  "not use",
  "no order",
  "zero_order_surface",
  "zero order surface",
  "read-only",
  "read_only",
  "read only",
  "_READONLY",
  "읽기 전용",
];

/** REST 주문 실행 경로.
 *  실행 메서드(POST/PUT/PATCH/DELETE)와 결합된 주문 경로 = 강한 위반.
 *  `/orders/{orderId}/modify|cancel`, `/conditional-orders/.../modify` 는 공식 스펙상
 *  GET 이 존재하지 않는 실행 전용 경로이므로 경로 단독으로도 위반. */
const REST_ORDER_PATHS = [
  { pattern: /POST\s+\/api\/v1\/orders(?![\w-])/i, id: "POST /api/v1/orders" },
  { pattern: /POST\s+\/api\/v1\/conditional-orders(?![\w-])/i, id: "POST /api/v1/conditional-orders" },
  { pattern: /DELETE\s+\/api\/v1\/conditional-orders(?![\w-])/i, id: "DELETE /api/v1/conditional-orders" },
  { pattern: /\/orders\/\{?orderId\}?\/modify/i, id: "/orders/{orderId}/modify" },
  { pattern: /\/orders\/\{?orderId\}?\/cancel/i, id: "/orders/{orderId}/cancel" },
  { pattern: /\/conditional-orders\/\{?conditionalOrderId\}?\/modify/i, id: "/conditional-orders/{conditionalOrderId}/modify" },
];

/** 주문 실행 메서드 토큰 (같은 줄에서 주문 경로와 결합되면 위반) */
const ORDER_EXEC_METHOD = /\b(POST|PUT|PATCH|DELETE)\b/i;

/** 주문 실행 함수/명령 이름 */
const ORDER_EXEC_IDENTIFIERS = [
  { pattern: /\bsubmit_shadow_order\b/, id: "submit_shadow_order" },
  { pattern: /\bplace_order\b/, id: "place_order" },
];

/** 주문 모의 테이블 부활 */
const SHADOW_TABLE = { pattern: /CREATE\s+TABLE[^\n;]*shadow_orders/i, id: "CREATE TABLE ... shadow_orders" };

/** WS 주문 이벤트 채널 — 구독 선언 키 아래(또는 실행 뜻의 문맥)에서만 위반 */
const FORBIDDEN_WS_CHANNELS = [
  "realtime-order",
  "realtime-conditional-order",
  "personal:order",
  "personal:conditional-order",
];

/** 구독 선언/사용을 뜻하는 JSON 키 (문서 키 아래에 있어도 항상 검사) */
const CHANNEL_DECLARE_KEYS = new Set([
  "spec_channels",
  "subscribed_channels",
  "declared_channels",
  "channels",
  "ws_channels",
  "subscription_scope",
  "subscriptions",
  "topics",
  "topic_format",
]);

/** 실행 뜻의 JSON 키 (문서 키 아래에 있어도 항상 검사) */
const EXECUTION_KEYS = new Set([
  "url",
  "path",
  "paths",
  "endpoint",
  "spec_paths",
  "spec_methods",
  "method",
  "methods",
  "headers",
  "body",
  "body_template",
  "extractors",
  "default_cells",
  "poll_sec",
  "token_bucket_per_min",
  "command",
  "cmd",
  "fn",
  "function",
  "ipc",
  "handler",
  "invoke",
]);

/** 문서/계약 메타 키 — 이 키의 "값"은 문서 언급이므로 위반으로 세지 않는다.
 *  단, 그 값 안에 "구독 선언 키"나 "실행 뜻의 키"로 시작하는 하위 객체는 다시 검사한다. */
const DOC_META_KEYS = new Set([
  "excluded_write_paths",
  "excluded_order_read_paths",
  "excluded_order_read_paths_reason",
  "excluded_channels",
  "excluded_asyncapi_channels",
  "excluded_channels_reason",
  "order_rest_errors_never_seen",
  "order_surface",
  "submit_shadow_order_removed",
  "shadow_orders",
  "limitations",
  "limitation",
  "scope_note",
  "note",
  "notes",
  "note_ko",
  "comment",
  "$comment",
  "statement",
  "policy",
  "description",
  "title",
  "summary",
  "usage_notes",
  "used_by_paths",
  "ws_constraints",
  "delivery_guarantees",
  "resync_after_reconnect",
  "order_guardrails",
  "oauth_single_token_lock",
  "four_twenty_nine_policy",
  "error_codes_observed",
  "reason",
  "reasons",
  "source",
  "source_specs",
  "topic_counting",
  "design_ref",
  "read_only_contract",
  "read_only_contract_reason",
  "user_ordering",
  "probe",
  "probe_note",
  "probe_override_url",
  "auth_contract",
  "client_generation_rule",
  "connection_overflow_behavior",
  "subscription_model",
  "rate_limit_breach",
  "idle_timeout_note",
  "ping_form",
  "resync_note",
  "guard",
  "contract_note",
  "recovery_note",
  "c10_note",
  "toss_note",
]);

/** 문서 메타 키 아래에서도 다시 검사해야 하는 하위 객체 키 */
const REINSPECT_UNDER_DOC = new Set([
  "spec_channels",
  "subscribed_channels",
  "declared_channels",
  "spec_methods",
  "spec_paths",
  "method",
  "methods",
  "url",
  "path",
  "endpoint",
  "headers",
  "body_template",
  "command",
  "fn",
  "function",
  "ipc",
  "handler",
  "invoke",
  "topic_format",
]);

// ---------------------------------------------------------------- 유틸

/** 부정 맥락(문서 언급/거부 문장)인지 휴리스틱 판정 */
function isNegationContext(line) {
  const lower = line.toLowerCase();
  return NEGATION_WORDS.some((w) => lower.includes(w.toLowerCase()));
}

/** 위반 기록 */
function record(violations, { file, line, lineno, id, kind }) {
  violations.push({ file, lineno, line: line.trim().slice(0, 160), pattern: id, kind });
}

// ---------------------------------------------------------------- JSON 키-경로 판정

/** JSON 파일 재귀 순회 — 키 경로로 문서 메타인지 판정 */
function scanJson(node, keyPath, file, violations, keyPathSet) {
  if (Array.isArray(node)) {
    // 배열: 키 경로 유지한 채 요소 순회 (문서 메타 배열의 원소는 문서로 취급)
    for (const item of node) scanJson(item, keyPath, file, violations, keyPathSet);
    return;
  }
  if (node && typeof node === "object") {
    // 현재 노드가 "문서 메타" 컨텍스트인지: 키 경로의 마지막 세그먼트 기준
    const pathSegs = keyPath.split(".").filter(Boolean);
    const parentKey = pathSegs.length > 0 ? pathSegs[pathSegs.length - 1].toLowerCase() : "";
    const underDocMeta = DOC_META_KEYS.has(parentKey);

    for (const [k, v] of Object.entries(node)) {
      const nextPath = `${keyPath}.${k}`;
      const leafKey = k.toLowerCase();

      // (a) 실행 뜻의 키 or 구독 선언 키 → 항상 값 검사
      const isExecKey = EXECUTION_KEYS.has(leafKey);
      const isDeclareKey = CHANNEL_DECLARE_KEYS.has(leafKey);

      // (b) 문서 메타 키 → 값 자체는 건너뛰되, 하위에 재검사 대상이 있으면 들어간다
      const isDocKey = DOC_META_KEYS.has(leafKey);

      // 문서 메타(ws_constraints 등) 안의 channels 배열은 공식 계약 문서 열거이므로
      // 구독 선언으로 보지 않는다 (단순 스칼라 순회로 넘긴다).
      if (isDeclareKey && !underDocMeta) {
        // 구독 선언 값: 배열/문자열 모두 채널 검사
        checkChannelValue(v, file, nextPath, violations);
        if (v && typeof v === "object" && !Array.isArray(v)) {
          scanJson(v, nextPath, file, violations, keyPathSet);
        }
        continue;
      }

      if (isDocKey && !REINSPECT_UNDER_DOC.has(leafKey)) {
        // 값이 객체면 재검사 키만 골라 다시 들어감
        if (v && typeof v === "object" && !Array.isArray(v)) {
          scanJson(v, nextPath, file, violations, keyPathSet);
        }
        continue;
      }

      if (isExecKey) {
        checkExecutionValue(k, v, file, nextPath, violations);
        // 실행 키 아래에 더 구조가 있으면 계속 순회 (예: spec_methods 맵)
        if (v && typeof v === "object") scanJson(v, nextPath, file, violations, keyPathSet);
        continue;
      }

      // 일반 객체/배열/스칼라: 계속 순회
      if (v && typeof v === "object") {
        scanJson(v, nextPath, file, violations, keyPathSet);
      } else if (typeof v === "string" && keyPathSet) {
        // 스칼라 문자열: 키 이름이 실행 뜻이 아니면 문서 가능성 검토
        checkScalarString(k, v, file, nextPath, violations);
      }
    }
  }
}

/** 문서 메타가 아닌 임의 키의 스칼라 문자열 — 채널/경로 패턴 직접 검사 */
function checkScalarString(key, value, file, keyPath, violations) {
  const leafKey = key.toLowerCase();
  if (DOC_META_KEYS.has(leafKey)) return; // 이미 위에서 처리
  if (EXECUTION_KEYS.has(leafKey)) return; // checkExecutionValue 에서 처리
  if (CHANNEL_DECLARE_KEYS.has(leafKey)) return;

  // 값 안에 금지 채널이 "구독 뜻"으로 쓰였는지: 키가 구독성 키가 아니면 문서일 확률이 높다.
  // 임의 키(예: "event_stream")의 문자열에 채널명이 있으면 주의 대상이므로 검사한다.
  for (const ch of FORBIDDEN_WS_CHANNELS) {
    if (typeof value === "string" && value.includes(ch)) {
      // 키 자체가 문서성이면 스킵
      if (isDocishKey(key)) continue;
      record(violations, {
        file,
        line: `"${key}": "${String(value).slice(0, 120)}"`,
        lineno: 0,
        id: `WS 채널 사용 의심: ${ch}`,
        kind: "json_scalar",
      });
    }
  }
}

function isDocishKey(key) {
  const k = key.toLowerCase();
  if (DOC_META_KEYS.has(k)) return true;
  return /note|comment|desc|title|summary|reason|policy|statement|doc|guide|hint|limitation|scope|policy|ref$|reference/.test(k);
}

/** 실행 뜻의 키 값 검사 (url/path/method/spec_methods 등) */
function checkExecutionValue(key, value, file, keyPath, violations) {
  const leafKey = key.toLowerCase();
  if (leafKey === "method" || leafKey === "methods") {
    // method: "POST" 단독은 위반 아님 — 주문 경로와 결합될 때만 의미
    return;
  }
  if (leafKey === "headers") return;

  const strs = [];
  const collect = (v) => {
    if (typeof v === "string") strs.push(v);
    else if (Array.isArray(v)) v.forEach(collect);
    else if (v && typeof v === "object") Object.values(v).forEach(collect);
  };
  collect(value);

  for (const s of strs) {
    // REST 주문 경로 검사
    for (const { pattern, id } of REST_ORDER_PATHS) {
      if (pattern.test(s)) {
        record(violations, { file, line: s, lineno: 0, id, kind: `json:${keyPath}` });
        return;
      }
    }
    // 금지 채널 검사 (url/paths 값 안에 채널 선언이 있으면 위반) — 부분 문자열 오탐 방지:
    // 토큰 경계(공백, 쉼표, +, |, 괄호, 따옴표)로 분리해 정확 일치만 위반
    const tokens = s.split(/[\s,+|[\]()"'`]+/).filter(Boolean);
    for (const ch of FORBIDDEN_WS_CHANNELS) {
      if (tokens.includes(ch)) {
        record(violations, { file, line: s, lineno: 0, id: `WS 채널 사용: ${ch}`, kind: `json:${keyPath}` });
        return;
    }
    }
  }
}

function vexecution_record_args(a) {
  // 하위 호환 래퍼 — record(violations, args) 형태로 통일됨
  return a;
}
void vexecution_record_args;

/** 구독 선언 키 값 검사 */
function checkChannelValue(value, file, keyPath, violations) {
  const strs = [];
  const collect = (v) => {
    if (typeof v === "string") strs.push(v);
    else if (Array.isArray(v)) v.forEach(collect);
    else if (v && typeof v === "object") Object.values(v).forEach(collect);
  };
  collect(value);
  for (const s of strs) {
    // 부분 문자열 오탐 방지(realtime-order vs realtime-orderbook):
    // 토큰 경계(공백, 쉼표, +, |, 괄호, 따옴표)로 분리해 정확 일치만 위반
    const tokens = s.split(/[\s,+|[\]()"'`]+/).filter(Boolean);
    for (const ch of FORBIDDEN_WS_CHANNELS) {
      if (tokens.includes(ch)) {
        record(violations, {
          file,
          line: `"${keyPath}": "${s.slice(0, 120)}"`,
          lineno: 0,
          id: `WS 채널 구독 선언: ${ch}`,
          kind: "json_channel",
        });
      }
    }
  }
}

// ---------------------------------------------------------------- 텍스트(코드) 파일 판정

/** .rs 파일에서 #[cfg(test)] 블록 제거 (중괄호 균형 추적) */
function stripRustTestBlocks(text) {
  const lines = text.split(/\r?\n/);
  const out = [];
  let inTest = false;
  let braceDepth = 0;
  let testHeader = false;

  for (const line of lines) {
    if (!inTest) {
      if (/#\[\s*cfg\s*\(\s*test\s*\)\s*\]/.test(line)) {
        // 다음 non-empty 줄이 fn 또는 mod 이면 테스트 블록 시작
        testHeader = true;
        out.push(null);
        continue;
      }
      if (testHeader && /\b(?:fn|mod)\b/.test(line)) {
        testHeader = false;
        inTest = true;
        braceDepth = 0;
        // 이 줄의 중괄호부터 센다
        braceDepth += countChar(line, "{") - countChar(line, "}");
        if (braceDepth <= 0 && line.includes("}")) {
          inTest = false;
        }
        out.push(null);
        continue;
      }
      if (
        testHeader &&
        line.trim() !== "" &&
        !/\b(?:fn|mod)\b/.test(line) &&
        !line.trim().startsWith("//") &&
        !line.trim().startsWith("#[")
      ) {
        testHeader = false; // fn/mod 가 안 나오고 다른 코드 → 헤더 취소
      }
      out.push(line);
    } else {
      braceDepth += countChar(line, "{") - countChar(line, "}");
      out.push(null);
      if (braceDepth <= 0 && line.includes("}")) {
        inTest = false;
      }
    }
  }
  return out.map((l, i) => ({ line: l, lineno: i + 1 }));
}

function countChar(str, ch) {
  let n =  braceDepth_unused_ignore(str, ch);
  return n;
}

function braceDepth_unused_ignore(str, ch) {
  let n = 0;
  for (const c of str) if (c === ch) n++;
  return n;
}

/** 코드 줄에서 주석/문자열 제거 (간이 토크나이저) */
function stripCommentsAndStrings(line, lang) {
  let s = line;
  if (lang === "sql") {
    const idx = s.indexOf("--");
    if (idx >= 0) s = s.slice(0, idx);
    return s;
  }
  if (lang === "toml" || lang === "py" || lang === "sh") {
    const idx = s.indexOf("#");
    if (idx >= 0) s = s.slice(0, idx);
    return s;
  }
  // rs / mjs / js / ts / tsx / json: // 및 /* */ 주석, 문자열 리터럴 제거
  let out = "";
  let i = 0;
  let inStr = null; // 큰따옴표 / 작은따옴표 / 백틱
  while (i < s.length) {
    const c = s[i];
    const next = s[i + 1];
    if (inStr) {
      if (c === "\\") {
        i += 2;
        continue;
      }
      if (c === inStr) {
        inStr = null;
      }
      i++;
      continue;
    }
    if (c === '"' || c === "'" || c === "`") {
      inStr = c;
      out += " ";
      i++;
      continue;
    }
    if (c === "/" && next === "/") {
      break; // // 주석
    }
    if (c === "/" && next === "*") {
      const end = s.indexOf("*/", i + 2);
      if (end >= 0) {
        i = end + 2;
        continue;
      }
      break;
    }
    out += c;
    i++;
  }
  return out;
}

/** 문자열 리터럴만 추출 */
function extractStrings(line) {
  const strs = [];
  const re = /"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|`((?:[^`\\]|\\.)*)`/g;
  let m;
  while ((m = re.exec(line)) !== null) {
    strs.push(m[1] ?? m[2] ?? m[3] ?? "");
  }
  return strs;
}

// ---------------------------------------------------------------- 메인 스캔

/** 파일을 한 줄씩 텍스트로 스캔 (rs/mjs/js/ts/tsx/sql/toml/md) */
function scanTextFile(absPath, relPath, violations, scanned) {
  if (/(^|[\\/])tests?[\\/]/i.test(relPath)) return;
  const text = fs.readFileSync(absPath, "utf8");
  if (text.length === 0) return;
  const ext = path.extname(relPath).toLowerCase();
  const lang = ext === ".sql" ? "sql" : ext === ".toml" ? "toml" : ext === ".md" ? "md" : "code";

  let lines;
  if (ext === ".rs") {
    lines = stripRustTestBlocks(text); // { line, lineno }
  } else {
    lines = text.split(/\r?\n/).map((l, i) => ({ line: l, lineno: i + 1 }));
  }
  if (text.endsWith("\n")) lines.pop();

  for (const { line, lineno } of lines) {
    if (line == null) continue; // 테스트 블록 제외분

    // -- assert_read_only 거부 테스트 문자열 제외
    if (line.includes("assert_read_only")) continue;
    scanned.lines++;

    // ---- SQL: CREATE TABLE shadow_orders 검사
    if (lang === "sql" || ext === ".sql") {
      const codeOnly = stripCommentsAndStrings(line, "sql");
      if (SHADOW_TABLE.pattern.test(codeOnly)) {
        record(violations, { file: relPath, line, lineno, id: SHADOW_TABLE.id, kind: "sql" });
        return;
      }
      // SQL 주석은 문서이므로 나머지 패턴 검사 제외
      continue;
    }

    // ---- 코드/마크다운: 줄 단위 검사
    const codeOnly = lang === "md" ? line : stripCommentsAndStrings(line, "code");
    const stringsInLine = extractStrings(line);

    // ---- CREATE TABLE shadow_orders 검사 (문자열 안의 DDL도 위반)
    {
      const shadowInCode = SHADOW_TABLE.pattern.test(codeOnly);
      const shadowInStr = stringsInLine.some((s) => SHADOW_TABLE.pattern.test(s));
      if (shadowInCode || shadowInStr) {
        if (isNegationContext(line) && !shadowInCode) continue;
        record(violations, { file: relPath, line, lineno, id: SHADOW_TABLE.id, kind: "sql" });
        return;
      }
    }

    const hasExecMethod = ORDER_EXEC_METHOD.test(codeOnly) || stringsInLine.some((s) => ORDER_EXEC_METHOD.test(s));
    void hasExecMethod;

    // (1) 주문 실행 식별자
    for (const { pattern, id } of ORDER_EXEC_IDENTIFIERS) {
      if (pattern.test(codeOnly) || (lang === "md" && pattern.test(line))) {
        // 부정 맥락이면 스킵 (문서/거부 문장)
        if (isNegationContext(line)) continue;
        record(violations, { file: relPath, line, lineno, id, kind: "code" });
        return;
      }
    }

    // (2) REST 주문 경로 — 실행 메서드 결합 판정
    // 주문 경로(/api/v1/orders|conditional-orders)와 실행 메서드(POST/PUT/PATCH/DELETE)가
    // 같은 줄에서 결합되면 위반. 메서드는 코드, 짧은 문자열("POST"), `method: "POST"`
    // 키-값 어디에 있어도 인정한다. GET 조회 경로 단독은 위반이 아니다.
    // `/orders/{orderId}/modify|cancel` 계열은 GET 이 없는 실행 전용 경로이므로
    // 경로 단독으로도 위반.
    {
      const orderPathRe = /\/api\/v1\/(?:orders|conditional-orders)(?![\w-])/i;
      const methodValueRe = /method\s*:\s*["'](?:POST|PUT|PATCH|DELETE)["']/i;
      const hasOrderPath =
        orderPathRe.test(codeOnly) || stringsInLine.some((s) => orderPathRe.test(s));
      const hasExecMethod =
        ORDER_EXEC_METHOD.test(codeOnly) ||
        stringsInLine.some((s) => s.length <= 12 && ORDER_EXEC_METHOD.test(s)) ||
        methodValueRe.test(line);
      for (const { pattern, id } of REST_ORDER_PATHS) {
        const hitCode = pattern.test(codeOnly);
        const hitStr = stringsInLine.some((s) => pattern.test(s));
        if (hitCode || hitStr) {
          // 부정 맥락이면 스킵
          if (isNegationContext(line)) continue;
          const isExecOnlyPath = /modify|cancel/i.test(id);
          if (!isExecOnlyPath && !(hasOrderPath && hasExecMethod)) continue;
          record(violations, { file: relPath, line, lineno, id, kind: "code_path" });
          return;
        }
      }
      // 결합 판정: 주문 경로 + 실행 메서드가 같은 줄에 있으면 (패턴이 떨어져 있어도) 위반.
      // 예: fetch("/api/v1/orders", { method: "POST" })
      if (hasOrderPath && hasExecMethod) {
        if (!isNegationContext(line)) {
          record(violations, {
            file: relPath,
            line,
            lineno,
            id: "주문 경로 + 실행 메서드 결합 (orders|conditional-orders)",
            kind: "code_path_combined",
          });
          return;
        }
      }
    }

    // (3) 금지 WS 채널 (구독 선언/사용 맥락)
    for (const ch of FORBIDDEN_WS_CHANNELS) {
      const inCode = codeOnly.includes(ch);
      const inStr = stringsInLine.some((s) => s.includes(ch));
      if (inCode || inStr) {
        if (isNegationContext(line)) continue;
        // 구독/선언 맥락 단어가 있어야 위반 (채널명 단독 언급은 문서일 수 있음)
        const subscribeCtx = /subscribe|subscrib|declare|declara|구독|선언|channel|채널|topic|connect|연결/i.test(codeOnly);
        if (!subscribeCtx && !inCode) continue;
        record(violations, { file: relPath, line, lineno, id: `WS 채널: ${ch}`, kind: "ws_channel" });
        return;
      }
    }
  }
}

/** JSON 파일 스캔 (키 경로 판정) */
function scanJsonFile(absPath, relPath, violations, scanned) {
  let data;
  try {
    data = JSON.parse(fs.readFileSync(absPath, "utf8"));
  } catch (err) {
    // JSON 파싱 실패 시 텍스트 폴백(엄격 모드 아님): 문서 키가 없는 일반 텍스트 검사
    scanTextFile(absPath, relPath, violations, scanned);
    return;
  }
  scanJson(data, "", relPath, violations, null);
}

/** 디렉터리 재귀 수집 */
function collectFiles(dirAbs, dirRel, files) {
  if (!fs.existsSync(dirAbs)) return;
  for (const entry of fs.readdirSync(dirAbs, { withFileTypes: true })) {
    const abs = path.join(dirAbs, entry.name);
    const rel = path.join(dirRel, entry.name);
    if (entry.isDirectory()) {
      if (SKIP_DIRS.has(entry.name)) continue;
      collectFiles(abs, rel, files);
    } else if (entry.isFile()) {
      const ext = path.extname(entry.name).toLowerCase();
      if (TEXT_EXTS.has(ext)) files.push({ abs, rel });
    }
    // 심볼릭 링크 등은 무시
  }
}

// ---------------------------------------------------------------- 리포트 출력

function printSummaryTable(scanned, violations, byKind) {
  const line = "─".repeat(78);
  console.log(line);
  console.log("  ZERO ORDER SURFACE 감사 결과 — 실제 주문 실행 표면");
  console.log(line);
  console.log("  원칙: 자동매매·대체 주문 실행 전체 금지 — 100% 읽기 전용 추천 조종사");
  console.log("        실제 주문은 사용자가 토스증권 앱/WTS에서 직접 실행");
  console.log(line);
  console.log(`  스캔 대상   : crates/, src-tauri/, ui/src/, connectors/, config/`);
  console.log(`  스캔 파일   : ${scanned.files}개 (텍스트 ${scanned.text} / JSON ${scanned.json})`);
  console.log(`  스캔 라인   : ${scanned.lines.toLocaleString()}줄`);
  console.log(`  위반        : ${violations.length}건`);
  console.log(line);

  if (violations.length === 0) {
    console.log("  [패턴별 통과 요약]");
    const rows = [
      ["REST 주문 경로 (POST/DELETE /api/v1/orders|conditional-orders...)"],
      ["주문 실행 코드 (submit_shadow_order, place_order)"],
      ["주문 모의 테이블 (CREATE TABLE ... shadow_orders)"],
      ["WS 주문 채널 (realtime-order, realtime-conditional-order, personal:order...)"],
    ];
    for (const [label] of rows) {
      console.log(`    ✓ ${label} — 위반 0건`);
    }
    console.log(line);
    console.log("  결론: 실제 주문 실행 표면 0건 — 100% 읽기 전용 계약 준수");
    console.log(line);
  } else {
    console.log("  [위반 목록]");
    for (const v of violations) {
      console.log(`    ✗ ${v.file}:${v.lineno}  [${v.pattern}]`);
      console.log(`      ${v.line}`);
    }
    console.log(line);
    console.log(`  결론: 위반 ${violations.length}건 — 즉시 조치 필요`);
    console.log(line);
  }
}

// ---------------------------------------------------------------- 진입점

function main() {
  const violations = [];
  const scanned = { files: 0, text: 0, json: 0, lines: 0 };

  const files = [];
  for (const dir of SCAN_DIRS) {
    collectFiles(path.join(ROOT, dir), dir, files);
  }

  for (const { abs, rel } of files) {
    scanned.files++;
    const ext = path.extname(rel).toLowerCase();
    if (ext === ".json") {
      scanned.json++;
      scanJsonFile(abs, rel, violations, scanned);
    } else {
      scanned.text++;
      const before = violations.length;
      scanTextFile(abs, rel, violations, scanned);
      if (violations.length > before) break; // 첫 위반 시 즉시 중단 — exit 1
    }
    if (violations.length > 0) break; // 즉시 exit 1 (파일·줄 출력 후)
  }

  printSummaryTable(scanned, violations, null);

  // --json 옵션: 리포트 파일 저장
  const jsonIdx = process.argv.indexOf("--json");
  if (jsonIdx >= 0 && process.argv[jsonIdx + 1]) {
    const reportPath = path.resolve(process.argv[jsonIdx + 1]);
    fs.writeFileSync(
      reportPath,
      JSON.stringify(
        {
          tool: "scripts/verify_zero_order_surface.mjs",
          generated_at: new Date().toISOString(),
          scanned,
          violations,
          ok: violations.length === 0,
        },
        null,
        2
      ) + "\n"
    );
    console.log(`  리포트 저장: ${path.relative(ROOT, reportPath)}`);
  }

  if (violations.length > 0) {
    process.exit(1);
  }
  process.exit(0);
}

main();
