#!/usr/bin/env node
// Usage: node scripts/verify_zero_order_surface.mjs [--json <report-path>]
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../", import.meta.url));
const SCAN_DIRS = ["crates", "src-tauri", "ui/src", "connectors", "config"];
const SCAN_FILES = ["scripts/openbot_runner.mjs", "scripts/verify_e2e_cockpit.mjs"];
const SOURCE_EXTS = new Set([
  ".rs", ".mjs", ".js", ".mts", ".cjs", ".ts", ".tsx", ".jsx", ".json",
  ".sql", ".toml", ".md", ".css", ".html",
]);
const SKIP_DIRS = new Set(["target", "node_modules", ".git", "dist", "tmp"]);

const HARD_DENY_PATH = /^(?:crates\/cockpit-(?:collector|parsers|engine)\/|crates\/cockpit-app\/src\/background\.rs$|scripts\/openbot_runner\.mjs$)/;
const MANUAL_PATHS = new Set([
  "crates/cockpit-toss/src/order.rs",
  "crates/cockpit-toss/src/lib.rs",
  "crates/cockpit-app/src/service.rs",
  "crates/cockpit-app/src/server.rs",
  "src-tauri/src/lib.rs",
  "connectors/c10_toss_openapi_rest.spec.json",
  "ui/src/api/types.ts",
  "ui/src/api/client.ts",
  "ui/src/components/ManualOrderWindow.tsx",
  "ui/src/components/SectorOrderDeck.tsx",
]);
const MANUAL_TEST_PATH = /^(?:crates\/cockpit-(?:toss|app)\/tests\/|src-tauri\/tests\/|ui\/src\/test\/|scripts\/verify_e2e_cockpit\.mjs$)/;
const MANUAL_WINDOW = "ui/src/components/ManualOrderWindow.tsx";
const WINDOW_NOTICE = "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.";

const GLOBAL_BAN = /(?<![\w-])(?:conditional-orders|realtime-conditional-order|realtime-order|personal:order|personal:conditional-order)(?![\w-])|\b(?:place_order|submit_shadow_order|shadow_orders|auto_trade|autoTrade|execute_auto_order)\b|(?:[/-]|(?<![\w-]))orders\/(?:[^\s"'`]*\/)?modify(?![\w-])/i;
const MANUAL_MARKER = /\b(?:TossOrderClient|ManualOrderConfirmation|user_confirmed|submit_manual_order|cancel_manual_order|get_toss_order_readiness)\b|\/api\/v1\/orders(?![\w-])|\/api\/toss\/(?:manual-orders|order-readiness)(?![\w-])|(?<![\w-])(?:buying-power|sellable-quantity)(?![\w-])/i;
const LEGACY_ROUTE = /\/api\/orders(?![\w-])/i;
const UI_BAN = /\b1-CLICK\s*ROTATE\b|\bTOSS\s*LIMIT\b|\binvoke\s*(?:<[^<>]+>\s*)?\(\s*["'](?:submit_order|send_order)["']/i;
const UI_CONFIRMATION = /(?:["']user_confirmed["']|\buser_confirmed\b)\s*:\s*true\b/;

// These are the existing deny-list entries and rejection fixtures. Keep each
// exception tied to its expression and file, including in tests.
const READ_ONLY_REFS = new Map([
  ["crates/cockpit-toss/src/rest.rs", [
    /const BANNED_SEGMENTS: &\[&str\] = &\[[\s\S]*?\];/g,
    /for p in \[[\s\S]*?\]\s*\{\s*let err = assert_read_only_path\(p\)\.expect_err\(p\);\s*assert!\(matches!\(err, TossError::OrderSurfaceForbidden\(_\)\)\);/g,
  ]],
  ["crates/cockpit-toss/src/ws.rs", [
    /validate_topic_type\("personal:(?:conditional-)?order"\)\.expect_err\("must refuse"\)/g,
    /let text = r#"\{"type":"message","topic":"personal:order:3","data":\{\}\}"#;\s*let err = parse_inbound\(text\)\.expect_err\("must refuse"\);/g,
  ]],
  ["crates/cockpit-toss/tests/mock_toss_e2e.rs", [
    /\.get_json_public_for_tests\("\/api\/v1\/conditional-orders"\)\s*\.await\s*\.unwrap_err\(\)/g,
    /WsSubscriptionPlan::new\("personal:(?:conditional-)?order", vec!\["3"\.into\(\)\]\)\.unwrap_err\(\)/g,
    /let text = r#"\{"type":"message","topic":"personal:order:3","data":\{\}\}"#;\s*let err = cockpit_toss::ws::parse_inbound\(text\)\.unwrap_err\(\);/g,
  ]],
]);
const READ_ONLY_SEGMENTS = new Set(["conditional-orders", "buying-power", "sellable-quantity"]);
const READ_ONLY_TEST_PATHS = new Set([
  "/api/v1/orders", "/api/v1/orders/123", "/api/v1/orders/123/modify",
  "/api/v1/orders/123/cancel", "/api/v1/orders?status=OPEN",
  "/api/v1/conditional-orders", "/api/v1/conditional-orders/5/modify",
  "/api/v1/buying-power", "/api/v1/sellable-quantity",
]);

function blank(text) {
  return text.replace(/[^\r\n]/g, " ");
}

function sourceView(source, file, keepStrings) {
  const comments = file.endsWith(".toml") ? /#[^\r\n]*/
    : file.endsWith(".sql") ? /--[^\r\n]*|\/\*[\s\S]*?\*\//
      : /\/\/[^\r\n]*|\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->/;
  const strings = /r(#+)"[\s\S]*?"\1|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\\r\n])*'|`(?:\\[\s\S]|[^`\\])*`/;
  const tokens = new RegExp(`${strings.source}|(?:${comments.source})`, "g");
  return source.replace(tokens, (token) => {
    const isComment = /^(?:\/\/|\/\*|<!--|--|#)/.test(token);
    return keepStrings && !isComment ? token : blank(token);
  });
}

function scanPattern(source, pattern, kind) {
  const match = pattern.exec(source);
  return match && { index: match.index, kind, pattern: match[0] };
}

function maskReadOnlyReferences(source, active, file) {
  for (const pattern of READ_ONLY_REFS.get(file) ?? []) {
    source = source.replace(pattern, (reference) => {
      if (!file.endsWith("/rest.rs")) return blank(reference);
      const allowed = reference.startsWith("const ") ? READ_ONLY_SEGMENTS : READ_ONLY_TEST_PATHS;
      return reference.replace(/"([^"\r\n]*)"/g, (literal, value) =>
        allowed.has(value) ? blank(literal) : literal);
    });
  }
  if (file === "crates/cockpit-collector/tests/load_real_specs.rs") {
    // The current collector test checks that the connector URL rejects this segment.
    source = source.replace(
      /(!lower_url\.contains\("\/orders"\)\s*&& !lower_url\.contains\(")\/conditional-orders("\)\s*&& !lower_url\.contains\("\/modify"\))/g,
      (reference, before, after, index) => active.slice(index, index + reference.length) === reference
        ? before + blank("/conditional-orders") + after : reference,
    );
  }
  if (file === "ui/src/test/zeroOrder.test.ts") {
    // Regex patterns are inputs to the UI's prohibition test.
    source = source.replace(/(\{\s*re:\s*)(\/(?:\\.|\[(?:\\.|[^\]\\])*\]|[^/\\\r\n])+\/[a-z]*)(?=\s*,\s*why:)/g,
      (_, prefix, regex) => prefix + blank(regex));
  }
  if (file === "src-tauri/tests/contract.rs" || file === "src-tauri/src/lib.rs") {
    source = source.replace(/assert!\(\s*!\s*\w+\.contains\(\s*"(?:place_order|auto_trade)"\s*\)/g, blank);
    source = source.replace(/for (\w+) in \[(?:(?:\s*"[\w-]+"\s*,?)+)\]\s*\{\s*assert!\(\s*!\s*\w+\.contains\(\s*\1\s*\)/g, blank);
  }
  return source;
}

function closingBrace(syntax, opening) {
  let depth = 0;
  for (let index = opening; index < syntax.length; index++) {
    if (syntax[index] === "{") depth++;
    if (syntax[index] === "}" && --depth === 0) return index;
  }
  return -1;
}

function* blocks(syntax, startPattern) {
  for (const match of syntax.matchAll(startPattern)) {
    const start = match.index + match[0].length - 1;
    const end = closingBrace(syntax, start);
    if (end !== -1) yield { start, end, name: match[1], declaration: match.index };
  }
}

function maskLegacyReferences(active, syntax, file) {
  if (file === "crates/cockpit-app/src/server.rs") {
    for (const { start, end } of blocks(syntax, /\bfn\s+orders_forbidden\s*\(\s*\)\s*->\s*Response\s*\{/g)) {
      const body = active.slice(start + 1, end);
      if (/^\s*error_json\(\s*StatusCode::FORBIDDEN\s*,\s*"order_submission_disabled"\s*,?\s*\)\s*$/.test(body)) {
        return active.replace(/(\.route\(\s*")\/api\/orders(?:\/\*rest|\/\{\*rest\})?("\s*,\s*any\(\s*orders_forbidden\s*\)\s*,?\s*\))/g, blank);
      }
    }
    return active;
  }

  const testBlocks = new Map([
    ["crates/cockpit-app/tests/api_contract.rs", /\bfn\s+orders_are_structurally_forbidden\s*\(\s*\)\s*\{/g],
    ["src-tauri/tests/contract.rs", /\bfn\s+\w+\s*\(\s*\)\s*\{/g],
    ["ui/src/test/zeroOrder.test.ts", /\b(?:it|test)\s*\(\s*,\s*(?:async\s+)?\(\s*\)\s*=>\s*\{/g],
    ["scripts/verify_e2e_cockpit.mjs", /\bfunction\s+step9_ordersForbidden\s*\(\s*\)\s*\{/g],
  ]);
  const startPattern = testBlocks.get(file);
  if (!startPattern) return active;

  for (const { start, end } of blocks(syntax, startPattern)) {
    const body = active.slice(start, end);
    const checksStatus = /(?:assert_eq!\([^;\n]*status[^;\n]*,\s*(?:403|StatusCode::FORBIDDEN)\b|expect\([^;\n]*status[^;\n]*\)\.toBe\(\s*403\s*\)|\bstatus\s*!==\s*403\b)/.test(body);
    const checksError = /(?:assert_eq!\([^;\n]*"error"[^;\n]*,\s*"order_submission_disabled"|expect\([^;\n]*error[^;\n]*\)\.toBe\(\s*"order_submission_disabled"\s*\)|\berrCode\s*!==\s*"order_submission_disabled")/.test(body);
    if (!checksStatus || !checksError) continue;
    const checked = body.replace(/\/api\/orders(?![\w/-])/g, blank);
    // Current integration test also probes the prohibited modify subpath.
    const withSubpath = file === "crates/cockpit-app/tests/api_contract.rs"
      ? checked.replace(/(\.post\(format!\("\{base\})\/api\/orders\/123\/modify("\)\)\s*\.send\(\)\s*\.await\s*\.unwrap\(\);\s*assert_eq!\(res\.status\(\)\.as_u16\(\), 403\);)/g,
        (_, before, after) => before + blank("/api/orders/123/modify") + after)
      : checked;
    active = active.slice(0, start) + withSubpath + active.slice(end);
  }
  return active;
}

function clickExpressions(syntax) {
  const expressions = [];
  const attribute = />|\bonClick\s*=\s*\{|\{/g;
  for (const tag of syntax.matchAll(/<[A-Za-z][\w.:-]*(?=[\s/>])/g)) {
    attribute.lastIndex = tag.index + tag[0].length;
    for (let match = attribute.exec(syntax); match && match[0] !== ">"; match = attribute.exec(syntax)) {
      const start = attribute.lastIndex - 1;
      const end = closingBrace(syntax, start);
      if (end === -1) break;
      if (match[0] !== "{") expressions.push({ start, end, text: syntax.slice(start + 1, end).trim() });
      attribute.lastIndex = end + 1;
    }
  }
  return expressions;
}

function visibleWindowNotice(active) {
  const notice = WINDOW_NOTICE.replaceAll(".", "\\.");
  if (new RegExp(`>\\s*(?:${notice}|\\{\\s*["']${notice}["']\\s*\\})\\s*<`).test(active)) return true;
  for (const { 1: name } of active.matchAll(new RegExp(`\\bconst\\s+([\\w$]+)\\s*=\\s*["']${notice}["']`, "g"))) {
    if (new RegExp(`>\\s*\\{\\s*${name.replaceAll("$", "\\$")}\\s*\\}\\s*<`).test(active)) return true;
  }
  return false;
}

function checkManualWindow(source, active, syntax) {
  const timer = scanPattern(source, /\b(?:useEffect|setInterval|setTimeout)\b/, "manual_window");
  if (timer) return timer;

  const clicks = clickExpressions(syntax);
  const arrow = /^(?:async\s+)?(?:\([^{}]*\)|[\w$]+)\s*=>\s*/;
  const handlerNames = new Set(clicks.flatMap(({ text }) => {
    if (/^[A-Za-z_$][\w$]*$/.test(text)) return [text];
    const body = text.replace(arrow, "").trim().replace(/^\{\s*|\s*;?\s*\}$/g, "");
    const call = /^(?:(?:return|void|await)\s+)*([A-Za-z_$][\w$]*)\s*\([^{};]*\)\s*;?$/.exec(body);
    return arrow.test(text) && call ? [call[1]] : [];
  }));
  const handlers = [
    ...clicks.filter(({ text }) => arrow.test(text)),
    ...[...blocks(syntax, /\bfunction\s+([\w$]+)\s*\([^{}]*?\)\s*(?::\s*[^{}=]+)?\{/g)]
      .filter(({ name }) => handlerNames.has(name)),
    ...[...blocks(syntax, /\b(?:const|let)\s+([\w$]+)\s*=\s*(?:async\s+)?(?:\([^{}]*?\)|\w+)\s*(?::\s*[^{}=]+)?=>\s*\{/g)]
      .filter(({ name }) => handlerNames.has(name)),
  ];

  const confirmations = [...active.matchAll(new RegExp(UI_CONFIRMATION, "g"))];
  const outsideClick = confirmations.find(({ index }) => !handlers.some(({ start, end }) => start < index && index < end));
  if (outsideClick || confirmations.length === 0) {
    return { index: outsideClick?.index ?? 0, kind: "manual_window", pattern: "user_confirmed: true requires a click handler" };
  }
  for (const { name, declaration, start, end } of handlers) {
    if (!name || !confirmations.some(({ index }) => start < index && index < end)) continue;
    const calls = syntax.matchAll(new RegExp(`(?<![\\w$])${name.replaceAll("$", "\\$")}\\s*\\(`, "g"));
    for (const { index } of calls) {
      if (declaration <= index && index < start) continue;
      if (clicks.some((click) => click.start < index && index < click.end)) continue;
      return { index, kind: "manual_window", pattern: `${name}() must be called from onClick` };
    }
  }
  if (!visibleWindowNotice(active)) {
    return { index: 0, kind: "manual_window", pattern: WINDOW_NOTICE };
  }
  return null;
}

// Published Toss rate-limit references and explicit exclusions are inert JSON
// fields. Check the exact field and token; nested active fields still get scanned.
function publishedReference(file, field, token) {
  const wsExclusion = /^(?:realtime-order|realtime-conditional-order)$/.test(token);
  if (file === "connectors/c10_toss_openapi_ws.spec.json") {
    if (/^(?:order_surface\.excluded_channels|excluded_asyncapi_channels|read_only_contract\.excluded_channels)\.\[\]$/.test(field)) return wsExclusion;
    if (field === "read_only_contract.statement") return /^(?:personal:order|personal:conditional-order)$/.test(token);
    return field === "limitations.[]" && wsExclusion;
  }
  if (file === "connectors/c10_toss_openapi_rest.spec.json") {
    if (/^order_surface\.excluded_(?:write_paths|order_read_paths)\.\[\]$/.test(field)) {
      return /^(?:conditional-orders|\/orders\/\{orderId\}\/modify)$/.test(token);
    }
    return /^(?:order_surface\.excluded_channels|limitations)\.\[\]$/.test(field) && wsExclusion;
  }
  if (file === "connectors/registry.json") {
    return field === "connectors.[].limitations.[]" && wsExclusion;
  }
  if (file === "connectors/c10_shadow_feed.spec.json") {
    return /^(?:extractors\.shadow_orders(?:\.scope_note)?|extractors\.shadow_orders\.submit_shadow_order_removed)$/.test(field)
      && /^(?:shadow_orders|submit_shadow_order)$/.test(token);
  }
  if (file === "config/toss_rate_limits.json") {
    if (/^rest_rate_limit_groups_tps\.(?:ORDER|ORDER_HISTORY|ORDER_INFO|CONDITIONAL_ORDER|CONDITIONAL_ORDER_HISTORY)\.used_by_paths\.\[\]$/.test(field)) {
      return /^(?:\/api\/v1\/orders|\/orders\/\{orderId\}\/modify|conditional-orders|buying-power|sellable-quantity)$/.test(token);
    }
    if (field === "rest_rate_limit_groups_tps.ORDER_INFO.peak_limit.note") return /^(?:buying-power|sellable-quantity)$/.test(token);
    if (field === "ws_constraints.channels.[]") return wsExclusion;
    if (/^ws_constraints\.(?:topic_counting|delivery_guarantees\.personal:(?:conditional-)?order)$/.test(field)) {
      return /^(?:personal:order|personal:conditional-order)$/.test(token);
    }
    return field === "ws_constraints.resync_after_reconnect" && /^(?:\/api\/v1\/orders|conditional-orders)$/.test(token);
  }
  return false;
}

function scanJson(source, file, patterns) {
  try {
    JSON.parse(source);
  } catch {
    return { index: 0, kind: "json", pattern: "invalid JSON" };
  }
  // Walk the source tokens to retain locations and inspect duplicate keys too.
  const tokens = source.matchAll(/"(?:\\.|[^"\\])*"|[{}[\]:,]|[^\s{}[\]:,"]+/g);
  let next = tokens.next().value;
  const take = () => {
    const token = next;
    next = tokens.next().value;
    return token;
  };
  function check(token, field) {
    const value = JSON.parse(token[0]);
    const fieldPath = field.map((key) => key === null ? "[]" : key.replace(/[.[\]\\]/g, "\\$&")).join(".");
    for (const [kind, pattern] of patterns) {
      for (const match of value.matchAll(new RegExp(pattern, "g" + pattern.flags))) {
        if (kind !== "hard_deny" && publishedReference(file, fieldPath, match[0])) continue;
        return { index: token.index, kind, pattern: match[0] };
      }
    }
    return null;
  }
  function visit(field) {
    const token = take();
    if (token[0] === "{" || token[0] === "[") {
      const object = token[0] === "{";
      const closing = object ? "}" : "]";
      while (next[0] !== closing) {
        const key = object ? take() : null;
        const child = [...field, key ? JSON.parse(key[0]) : null];
        if (key) take(); // colon
        const hit = (key && check(key, child)) || visit(child);
        if (hit) return hit;
        if (next[0] === ",") take();
      }
      take();
    } else if (token[0].startsWith('"')) {
      return check(token, field);
    }
    return null;
  }
  return visit([]);
}

function scanFile(source, file) {
  const hardDeny = HARD_DENY_PATH.test(file);
  const isManualPath = MANUAL_PATHS.has(file) || MANUAL_TEST_PATH.test(file);
  const patterns = [
    [hardDeny ? "hard_deny" : "global_ban", GLOBAL_BAN],
    ["legacy_route", LEGACY_ROUTE],
  ];
  if (hardDeny || !isManualPath) patterns.push([hardDeny ? "hard_deny" : "manual_allow_list", MANUAL_MARKER]);
  if (file.startsWith("ui/src/") && !MANUAL_TEST_PATH.test(file)) patterns.push(["ui_ban", UI_BAN]);
  if (file.toLowerCase().endsWith(".json")) return scanJson(source, file, patterns);

  const active = sourceView(source, file, true);
  const syntax = sourceView(source, file, false);
  const referencesMasked = maskReadOnlyReferences(hardDeny ? source : active, active, file);
  const searchable = maskLegacyReferences(referencesMasked, syntax, file);
  for (const [kind, pattern] of patterns) {
    const hit = scanPattern(searchable, pattern, kind);
    if (hit) return hit;
  }
  if (file === MANUAL_WINDOW) return checkManualWindow(source, active, syntax);
  if (file === "ui/src/api/client.ts" || file === "ui/src/components/SectorOrderDeck.tsx") {
    return scanPattern(active, UI_CONFIRMATION, "manual_window");
  }
  return null;
}

function* collectFiles(dir) {
  if (!fs.existsSync(path.join(ROOT, dir))) return;
  for (const entry of fs.readdirSync(path.join(ROOT, dir), { withFileTypes: true })) {
    const file = path.posix.join(dir, entry.name);
    if (entry.isDirectory() && !SKIP_DIRS.has(entry.name)) {
      yield* collectFiles(file);
    } else if (entry.isFile() && SOURCE_EXTS.has(path.extname(entry.name).toLowerCase())) {
      yield file;
    }
  }
}

function printSummary(scanned, violations) {
  const separator = "─".repeat(78);
  console.log(separator);
  console.log("  Zero Unattended Auto-Trading 감사 결과");
  console.log(separator);
  console.log(`  스캔 대상   : ${[...SCAN_DIRS.map((dir) => dir + "/"), ...SCAN_FILES].join(", ")}`);
  console.log(`  스캔 파일   : ${scanned.files}개 (텍스트 ${scanned.text} / JSON ${scanned.json})`);
  console.log(`  스캔 라인   : ${scanned.lines.toLocaleString()}줄`);
  console.log(`  위반        : ${violations.length}건`);
  if (violations.length) {
    const [hit] = violations;
    console.log(`    ✗ ${hit.file}:${hit.lineno}  [${hit.kind}: ${hit.pattern}]`);
    console.log(`      ${hit.line}`);
  } else {
    console.log("  결론: 무인 자동매매 표면 0건. 수동 확인 주문은 허용 목록에서만 사용.");
  }
  console.log(separator);
}

const scanned = { files: 0, text: 0, json: 0, lines: 0 };
const violations = [];
for (const file of [...SCAN_DIRS.flatMap((dir) => [...collectFiles(dir)]), ...SCAN_FILES]) {
  const absolute = path.join(ROOT, file);
  if (!fs.existsSync(absolute)) continue;
  const source = fs.readFileSync(absolute, "utf8");
  const lines = source.split(/\r?\n/);
  scanned.files++;
  scanned[file.toLowerCase().endsWith(".json") ? "json" : "text"]++;
  scanned.lines += lines.length;
  const hit = scanFile(source, file);
  if (hit) {
    const lineno = source.slice(0, hit.index).split("\n").length;
    violations.push({ file, lineno, line: lines[lineno - 1].trim().slice(0, 160), pattern: hit.pattern, kind: hit.kind });
    break;
  }
}

printSummary(scanned, violations);
const reportArg = process.argv.indexOf("--json");
if (reportArg !== -1 && process.argv[reportArg + 1]) {
  const reportPath = path.resolve(process.argv[reportArg + 1]);
  const report = {
    tool: "scripts/verify_zero_order_surface.mjs",
    generated_at: new Date().toISOString(),
    scanned,
    violations,
    ok: violations.length === 0,
  };
  fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + "\n");
  console.log(`  리포트 저장: ${path.relative(ROOT, reportPath)}`);
}
process.exitCode = violations.length ? 1 : 0;
