#!/usr/bin/env node
/**
 * verify_routes.mjs — 전체 최단 루트 자동 검증 하네스 (영아/QA 워커)
 *
 * 검사 항목:
 *   1. connectors/*.spec.json (route_schema.json 제외) 필수 필드·패턴 검증
 *   2. c10_toss_openapi_rest.spec.json.spec_paths  ↔ specs/tossinvest/openapi.json.paths  100% 대조
 *      c10_toss_openapi_ws.spec.json.spec_channels ↔ specs/tossinvest/asyncapi.json.channels 대조
 *   3. config/cell_catalog.json 존재 시 C01-01~C10-10 100셀 커버 여부 검사
 *   4. READY_NO_KEY / CONDITIONAL 커넥터 라이브 HTTP 프로브
 *      (probe_override_url || url, 타임아웃 10초, User-Agent 포함,
 *       상태코드·응답시간 ms·형식 JSON/XML/CSV/HTML 판정·샘플 1건 추출)
 *   5. 콘솔 요약 표 + rea-evidence/ROUTE_HEALTH_REPORT.json 저장
 *
 * 종료 코드: 스키마 위반 또는 Toss 스펙 불일치가 1건이라도 있으면 1,
 *           --strict-100cells에서 100셀 미커버면 1. 그 외 0.
 *
 * 사용법:
 *   node scripts/verify_routes.mjs                 # 스키마 + (파일 있으면) 셀 자동 검사 + 라이브 프로브
 *   node scripts/verify_routes.mjs --skip-live     # 오프라인(스키마·스펙 대조)만 검증
 *   node scripts/verify_routes.mjs --strict-100cells  # 100셀 전부 커버되지 않으면 실패
 *
 * Node.js 22 내장 모듈만 사용(0-의존성).
 */
import fs from "fs";
import path from "path";
import process from "process";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const CONNECTORS_DIR = path.join(ROOT, "connectors");
const SPECS_DIR = path.join(ROOT, "specs", "tossinvest");
const CONFIG_DIR = path.join(ROOT, "config");
const EVIDENCE_DIR = path.join(ROOT, "rea-evidence");
const REPORT_PATH = path.join(EVIDENCE_DIR, "ROUTE_HEALTH_REPORT.json");

const args = process.argv.slice(2);
const SKIP_LIVE = args.includes("--skip-live");
const STRICT_100CELLS = args.includes("--strict-100cells");

// route_schema.json의 required + 패턴/enum을 그대로 반영한 경량 검증기
const REQUIRED_FIELDS = [
  "site_id",
  "category",
  "domain",
  "protocol",
  "route_tier",
  "feasibility",
  "method",
  "url",
  "poll_sec",
  "trust_weight",
  "auth_env",
  "extractors",
  "default_cells",
  "token_bucket_per_min",
];

const ENUMS = {
  protocol: ["rest_json", "rest_xml", "rss", "atom", "csv", "ws_json", "html_xhr", "html_table", "shadow_local"],
  route_tier: ["T0_OFFICIAL_WS", "T0_OFFICIAL_REST", "T1_OFFICIAL_FEED", "T2_REA_PUBLIC_XHR", "T3_FALLBACK"],
  feasibility: ["READY_NO_KEY", "READY_WITH_FREE_KEY", "READY_WITH_TOSS_KEY", "CONDITIONAL"],
  method: ["GET", "POST", "WS", "LOCAL"],
};

const CELL_RE = /^C(0[1-9]|10)-(0[1-9]|10)$/;
const CATEGORY_RE = /^C(0[1-9]|10)$/;

// ---- Zero Order Surface (소유자 확정 원칙: 자동매매·앱 내 주문 일체 제외) ----
// 앱이 하는 것은 추천 종목 제시까지만이며, 주문 실행/정정/취소 경로는 커넥터에
// 선언하는 순간 검증 실패(exit 1)로 처리한다. 100% 읽기 전용만 허용한다.
const ZERO_ORDER_PRINCIPLE =
  "자동매매·앱 내 주문 일체 제외 — 추천 종목 제시까지만 (100% 읽기 전용)";
const FORBIDDEN_ORDER_PATH_PATTERNS = ["/orders", "/conditional-orders", "/modify", "/cancel"];
// WS는 시세·호가 관측 채널만 허용한다(주문 이벤트 채널 금지, connection 포함 전면 금지 —
// 연결 수립은 런타임 WS 클라이언트의 몫이며 커넥터 데이터 채널에서 선언하지 않는다).
const ALLOWED_WS_CHANNELS = new Set(["realtime-trade", "realtime-orderbook"]);

const violations = []; // { file, field, message } — exit code 1
const warnings = []; // 사람에게 알릴 경고

function addViolation(file, field, message) {
  violations.push({ file, field, message });
}
function addWarning(message) {
  warnings.push(message);
}

// ---------------------------------------------------------------- 스키마 검증

function validateSpec(spec, file) {
  const errs = [];
  for (const field of REQUIRED_FIELDS) {
    if (!(field in spec) || spec[field] === undefined || spec[field] === null) {
      errs.push(`필수 필드 누락: ${field}`);
    }
  }
  if (errs.length > 0) return errs; // 누락 시 이후 비교 불가

  if (typeof spec.site_id !== "string" || spec.site_id.length === 0) errs.push("site_id는 빈 문자열이 아닌 문자열이어야 함");
  if (typeof spec.category !== "string" || !CATEGORY_RE.test(spec.category)) {
    errs.push(`category가 ^C(0[1-9]|10)$ 패턴에 맞지 않음: ${JSON.stringify(spec.category)}`);
  }
  if (typeof spec.domain !== "string" || spec.domain.length === 0) errs.push("domain은 빈 문자열이 아닌 문자열이어야 함");
  for (const [field, allowed] of Object.entries(ENUMS)) {
    if (!allowed.includes(spec[field])) {
      errs.push(`${field} 허용값 아님: ${JSON.stringify(spec[field])} (허용: ${allowed.join(", ")})`);
    }
  }
  const isLocalShadow = spec.protocol === "shadow_local" && spec.method === "LOCAL";
  if (typeof spec.url !== "string" || (!/^https?:\/\/|^wss?:\/\//.test(spec.url) && !(isLocalShadow && /^local:\/\//.test(spec.url)))) {
    errs.push(`url이 http(s)/ws(s) 형식이 아님: ${JSON.stringify(spec.url)}`);
  }
  const routeBlob = `${spec.url}\n${spec.domain}\n${spec.probe_override_url ?? ""}`;
  const forbiddenRoute = [
    [/finance\.yahoo\.com/i, "비공식 Yahoo 차트 호스트"],
    [/en\.sse\.net\.cn/i, "SSE 내부 XHR"],
    [/kind\.krx\.co\.kr/i, "KRX KIND HTML/XHR"],
    [/trendforce\.com/i, "TrendForce HTML 스크랩"],
    [/\/api\/int\//i, "내부 비공개 API"],
    [/ne-press\.json/i, "비공식 XHR"],
    [/widgets\/latest\.json/i, "비공식 XHR"],
  ];
  for (const [re, why] of forbiddenRoute) {
    if (re.test(routeBlob)) errs.push(`금지 수집 경로(${why}): ${spec.site_id}`);
  }
  if (spec.protocol === "html_xhr" || spec.protocol === "html_table") {
    errs.push(`HTML 스크랩 프로토콜 금지: ${spec.protocol}`);
  }
  for (const name of Object.keys(spec.headers ?? {})) {
    if (/^(x-requested-with|referer)$/i.test(name)) errs.push(`헤더 위장 금지: ${name}`);
  }
  if (typeof spec.poll_sec !== "number" || spec.poll_sec < 0) errs.push("poll_sec는 0 이상 숫자여야 함");
  if (typeof spec.trust_weight !== "number" || spec.trust_weight < 0 || spec.trust_weight > 1) {
    errs.push("trust_weight는 0~1 숫자여야 함");
  }
  if (!Array.isArray(spec.auth_env) || spec.auth_env.some((e) => typeof e !== "string")) {
    errs.push("auth_env는 문자열 배열이어야 함");
  }
  if (typeof spec.extractors !== "object" || spec.extractors === null || Array.isArray(spec.extractors)) {
    errs.push("extractors는 객체여야 함");
  }
  if (
    !Array.isArray(spec.default_cells) ||
    spec.default_cells.length < 1 ||
    spec.default_cells.some((c) => typeof c !== "string" || !CELL_RE.test(c))
  ) {
    errs.push("default_cells는 1개 이상의 C01-01~C10-10 셀 ID 배열이어야 함");
  }
  if (typeof spec.token_bucket_per_min !== "number" || spec.token_bucket_per_min < 0) {
    errs.push("token_bucket_per_min는 0 이상 숫자여야 함");
  }
  return errs;
}

// ---------------------------------------------------------------- 셀 커버리지

/** 셀 카탈로그에서 셀 ID 집합을 유연하게 추출한다(문자열 배열/객체 배열/중첩 모두). */
function collectCatalogCells(catalog) {
  const ids = new Set();
  const visit = (node) => {
    if (typeof node === "string") {
      const m = node.match(CELL_RE);
      if (m) ids.add(m[0]);
      return;
    }
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }
    if (node && typeof node === "object") {
      for (const key of ["cell_id", "id", "cell", "cells", "items", "catalog"]) {
        if (key in node) visit(node[key]);
      }
      if (!("cell_id" in node || "id" in node || "cell" in node)) {
        for (const v of Object.values(node)) visit(v);
      }
    }
  };
  visit(catalog);
  return ids;
}

function allCellIds() {
  const ids = [];
  for (let c = 1; c <= 10; c++) {
    for (let r = 1; r <= 10; r++) {
      ids.push(`C${String(c).padStart(2, "0")}-${String(r).padStart(2, "0")}`);
    }
  }
  return ids;
}

// ---------------------------------------------------------------- 라이브 프로브

const PROBE_TIMEOUT_MS = 10_000;
const USER_AGENT =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36 radial-cockpit-qa/0.1";

function classifyFormat(contentType, bodyText) {
  const ct = (contentType ?? "").toLowerCase();
  if (/\bjson\b/i.test(ct) || /^\s*[[{]/.test(bodyText ?? "")) return "JSON";
  if (/\bxml\b/i.test(ct) || /^\s*<\?xml/i.test(bodyText ?? "") || /^\s*<rss\b/i.test(bodyText ?? "")) return "XML";
  if (/\bcsv\b/i.test(ct) || /^[^,\n]+,[^,\n]+,/.test((bodyText ?? "").split("\n")[0] ?? "")) return "CSV";
  if (/text\/html|<html|<!doctype html/i.test(ct + " " + (bodyText ?? "").slice(0, 200))) return "HTML";
  return "TEXT";
}

/** JSON 응답에서 샘플 레코드 1건을 뽑는다. */
function sampleFromJson(parsed) {
  if (Array.isArray(parsed)) return parsed[0] ?? null;
  if (parsed && typeof parsed === "object") {
    for (const key of ["data", "result", "results", "items", "list", "response", "output", "body"]) {
      const v = parsed[key];
      if (Array.isArray(v) && v.length > 0) return v[0];
      if (v && typeof v === "object") return v;
    }
    return parsed;
  }
  return null;
}

function truncate(text, n) {
  const s = String(text ?? "");
  return s.length > n ? s.slice(0, n) + "…" : s;
}

async function probeConnector(spec) {
  const url = spec.probe_override_url || spec.url;
  if (spec.method === "LOCAL" || spec.protocol === "shadow_local") {
    return {
      status: "LOCAL_ONLY",
      http_status: null,
      ms: 0,
      format: "LOCAL",
      sample: "local synthetic feed (READ-ONLY)",
      url,
    };
  }
  const method = spec.method === "POST" ? "POST" : "GET";
  const headers = { "User-Agent": USER_AGENT, Accept: "*/*", ...(spec.headers ?? {}) };
  for (const [k, v] of Object.entries(headers)) {
    if (typeof v === "string") {
      if (v.includes("${BROWSER_UA}")) headers[k] = v.replace(/\$\{BROWSER_UA\}/g, USER_AGENT);
      else if (v.includes("${SEC_USER_AGENT}")) headers[k] = v.replace(/\$\{SEC_USER_AGENT\}/g, process.env.SEC_USER_AGENT || USER_AGENT);
    }
  }

  // auth_env 중 환경변수가 없는 것이 있으면 키 없이는 프루브 무의미 → 스킵 사유로 기록
  // BROWSER_UA와 SEC_USER_AGENT는 검증기의 기본 User-Agent로 자동 충족한다.
  const requiredAuthEnv = (spec.auth_env ?? []).filter((name) => name !== "BROWSER_UA" && name !== "SEC_USER_AGENT");
  const missingEnv = requiredAuthEnv.filter((name) => !process.env[name]);
  if (requiredAuthEnv.length > 0 && missingEnv.length === requiredAuthEnv.length && spec.feasibility !== "READY_NO_KEY") {
    return { status: "SKIPPED", http_status: null, ms: null, format: null, sample: null, note: `인증 환경변수 없음: ${requiredAuthEnv.join(", ")}`, url };
  }

  let body;
  if (method === "POST") {
    if (typeof spec.body_template === "string") body = spec.body_template;
    else if (spec.body_template && typeof spec.body_template === "object") body = JSON.stringify(spec.body_template);
    if (body != null && !Object.keys(headers).some((h) => h.toLowerCase() === "content-type")) {
      headers["Content-Type"] = "application/x-www-form-urlencoded";
    }
  }

  const started = performance.now();
  try {
    const res = await fetch(url, {
      method,
      headers,
      body,
      redirect: "follow",
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    });
    const ms = Math.round(performance.now() - started);
    const text = (await res.text()).slice(0, 65_536);
    const format = classifyFormat(res.headers.get("content-type"), text);
    let sample = null;
    if (format === "JSON") {
      try {
        sample = sampleFromJson(JSON.parse(text));
      } catch {
        sample = null;
      }
    }
    if (sample == null) sample = truncate(text.replace(/\s+/g, " "), 240);
    return {
      status: res.ok ? "OK" : `HTTP_${res.status}`,
      http_status: res.status,
      ms,
      format,
      final_url: res.url,
      sample: truncate(sample, 400),
      url,
    };
  } catch (err) {
    const ms = Math.round(performance.now() - started);
    const reason = err?.name === "TimeoutError" ? `timeout(${PROBE_TIMEOUT_MS}ms)` : err?.cause?.code ?? err?.message ?? String(err);
    return { status: "ERROR", http_status: null, ms, format: null, sample: null, note: reason, url };
  }
}

// ---------------------------------------------------------------- Zero Order Surface

/** 허용된 데이터 채널(시세·호가)만 선언했는지 — 주문 이벤트 채널은 전면 금지다. */
function checkZeroOrderSurface(spec, file) {
  const errs = [];

  // (1) REST: spec_paths 및 url에 주문 실행/정정/취소 쓰기 경로가 있으면 즉시 실패
  for (const p of spec.spec_paths ?? []) {
    const hit = FORBIDDEN_ORDER_PATH_PATTERNS.find((pat) => p.includes(pat));
    if (hit) {
      errs.push(`Zero Order Surface 위반: spec_paths에 주문 경로 포함 금지 (${p}) — 패턴 '${hit}'`);
    }
  }
  {
    const hit = FORBIDDEN_ORDER_PATH_PATTERNS.find((pat) => String(spec.url ?? "").includes(pat));
    if (hit) {
      errs.push(`Zero Order Surface 위반: url에 주문 경로 포함 금지 (${spec.url}) — 패턴 '${hit}'`);
    }
  }

  // (2) WS: realtime-trade / realtime-orderbook 만 허용 (주문 이벤트 채널 금지)
  for (const ch of spec.spec_channels ?? []) {
    if (!ALLOWED_WS_CHANNELS.has(ch)) {
      errs.push(
        `Zero Order Surface 위반: 허용되지 않는 WS 채널 '${ch}' — ${ZERO_ORDER_PRINCIPLE}; 허용: ${[...ALLOWED_WS_CHANNELS].join(", ")}`
      );
    }
  }

  // (3) method: WS/LOCAL 데이터 소스는 관측 전용이나, POST로 '주문'을 보내는 형태를 원천 차단
  if (spec.method === "POST" && /order|cancel|modify|execution/i.test(String(spec.url ?? ""))) {
    errs.push(`Zero Order Surface 위반: POST + 주문성 URL 조합 (${spec.url})`);
  }

  return errs;
}

// ---------------------------------------------------------------- 메인

async function main() {
  const report = {
    generated_at: new Date().toISOString(),
    tool: "scripts/verify_routes.mjs",
    options: { skip_live: SKIP_LIVE, strict_100cells: STRICT_100CELLS },
    schema_checks: [],
    toss_spec_checks: { openapi: null, asyncapi: null },
    cell_coverage: null,
    probes: [],
    summary: {},
    violations,
    warnings,
  };

  // ---- 1. connectors/*.spec.json 스키마 검증
  const specFiles = fs
    .readdirSync(CONNECTORS_DIR)
    .filter((f) => f.endsWith(".spec.json"))
    .sort();

  if (specFiles.length === 0) {
    addWarning("connectors/*.spec.json 이 0개 — 커넥터 명세가 아직 작성되지 않았습니다(스키마 검증 생략).");
  }

  const specs = [];
  for (const f of specFiles) {
    const file = path.join("connectors", f);
    let spec;
    try {
      spec = JSON.parse(fs.readFileSync(path.join(CONNECTORS_DIR, f), "utf8"));
    } catch (err) {
      addViolation(file, "(json)", `JSON 파싱 실패: ${err.message}`);
      continue;
    }
    const errs = validateSpec(spec, file);
    for (const e of errs) addViolation(file, "(schema)", e);
    if (errs.length === 0) specs.push(spec);
    report.schema_checks.push({
      file,
      ok: errs.length === 0,
      errors: errs,
      site_id: spec?.site_id ?? null,
      category: spec?.category ?? null,
      protocol: spec?.protocol ?? null,
      route_tier: spec?.route_tier ?? null,
      feasibility: spec?.feasibility ?? null,
    });
  }

  // ---- 2. Toss OpenAPI/AsyncAPI 스펙 대조
  const openapiPath = path.join(SPECS_DIR, "openapi.json");
  const asyncapiPath = path.join(SPECS_DIR, "asyncapi.json");
  const openapiPaths = fs.existsSync(openapiPath)
    ? Object.keys(JSON.parse(fs.readFileSync(openapiPath, "utf8")).paths ?? {})
    : null;
  const asyncChannels = fs.existsSync(asyncapiPath)
    ? Object.keys(JSON.parse(fs.readFileSync(asyncapiPath, "utf8")).channels ?? {})
    : null;

  const restSpecFile = specFiles.find((f) => f === "c10_toss_openapi_rest.spec.json");
  if (restSpecFile && openapiPaths) {
    const spec = JSON.parse(fs.readFileSync(path.join(CONNECTORS_DIR, restSpecFile), "utf8"));
    const declared = spec.spec_paths ?? [];
    const missing = declared.filter((p) => !openapiPaths.includes(p));
    const zeroErrs = checkZeroOrderSurface(spec, restSpecFile);
    for (const e of zeroErrs) addViolation(path.join("connectors", restSpecFile), "zero_order_surface", e);
    report.toss_spec_checks.openapi = {
      file: path.join("connectors", restSpecFile),
      declared_count: declared.length,
      openapi_paths_count: openapiPaths.length,
      missing_in_openapi: missing,
      zero_order_surface: { ok: zeroErrs.length === 0, errors: zeroErrs },
      ok: missing.length === 0 && zeroErrs.length === 0,
    };
    if (declared.length === 0) {
      addWarning(`${restSpecFile} 에 spec_paths 가 비어 있어 OpenAPI 대조를 생략했습니다.`);
    } else if (missing.length > 0) {
      for (const p of missing) {
        addViolation(path.join("connectors", restSpecFile), "spec_paths", `OpenAPI paths에 존재하지 않는 경로: ${p}`);
      }
    }
  } else if (restSpecFile && !openapiPaths) {
    addWarning("specs/tossinvest/openapi.json 이 없어 c10_toss_openapi_rest 대조를 생략했습니다.");
  }

  const wsSpecFile = specFiles.find((f) => f === "c10_toss_openapi_ws.spec.json");
  if (wsSpecFile && asyncChannels) {
    const spec = JSON.parse(fs.readFileSync(path.join(CONNECTORS_DIR, wsSpecFile), "utf8"));
    const declared = spec.spec_channels ?? [];
    const missing = declared.filter((c) => !asyncChannels.includes(c));
    const zeroErrs = checkZeroOrderSurface(spec, wsSpecFile);
    for (const e of zeroErrs) addViolation(path.join("connectors", wsSpecFile), "zero_order_surface", e);
    report.toss_spec_checks.asyncapi = {
      file: path.join("connectors", wsSpecFile),
      declared_count: declared.length,
      asyncapi_channels_count: asyncChannels.length,
      missing_in_asyncapi: missing,
      zero_order_surface: { ok: zeroErrs.length === 0, errors: zeroErrs },
      ok: missing.length === 0 && zeroErrs.length === 0,
    };
    if (declared.length === 0) {
      addWarning(`${wsSpecFile} 에 spec_channels 가 비어 있어 AsyncAPI 대조를 생략했습니다.`);
    } else if (missing.length > 0) {
      for (const c of missing) {
        addViolation(path.join("connectors", wsSpecFile), "spec_channels", `AsyncAPI channels에 존재하지 않는 채널: ${c}`);
      }
    }
  } else if (wsSpecFile && !asyncChannels) {
    addWarning("specs/tossinvest/asyncapi.json 이 없어 c10_toss_openapi_ws 대조를 생략했습니다.");
  }
  if (!restSpecFile && !wsSpecFile) {
    addWarning("c10_toss_openapi_{rest,ws}.spec.json 이 아직 없어 Toss 스펙 대조를 생략했습니다.");
  }

  // Zero Order Surface 폴백: Toss 스펙 파일이 없으면 검증 대상이 없어 검사가
  // 건너뛰어지므로, 존재만 확인하고 선언 유무와 무관하게 정책 위반을 잡는다.
  for (const tossFile of ["c10_toss_openapi_rest.spec.json", "c10_toss_openapi_ws.spec.json"]) {
    const p = path.join(CONNECTORS_DIR, tossFile);
    if (!fs.existsSync(p) || (restSpecFile && tossFile === restSpecFile) || (wsSpecFile && tossFile === wsSpecFile)) continue;
    try {
      const spec = JSON.parse(fs.readFileSync(p, "utf8"));
      for (const e of checkZeroOrderSurface(spec, tossFile)) {
        addViolation(path.join("connectors", tossFile), "zero_order_surface", e);
      }
    } catch {
      // JSON 파싱 오류는 앞선 스키마 검증에서 이미 처리된다.
    }
  }

  // ---- 3. 100셀 커버리지
  const catalogPath = path.join(CONFIG_DIR, "cell_catalog.json");
  const requiredCells = new Set(allCellIds());
  if (fs.existsSync(catalogPath)) {
    let catalog;
    try {
      catalog = JSON.parse(fs.readFileSync(catalogPath, "utf8"));
    } catch (err) {
      addViolation(path.relative(ROOT, catalogPath), "(json)", `JSON 파싱 실패: ${err.message}`);
      catalog = null;
    }
    if (catalog) {
      const catalogCells = collectCatalogCells(catalog);
      const covered = new Set();
      for (const spec of specs) {
        for (const c of spec.default_cells ?? []) covered.add(c);
      }
      const missing = [...requiredCells].filter((c) => !covered.has(c));
      const notInCatalog = [...covered].filter((c) => !catalogCells.has(c) && catalogCells.size > 0);
      report.cell_coverage = {
        catalog_file: path.relative(ROOT, catalogPath),
        catalog_cells: catalogCells.size,
        covered_cells: covered.size,
        missing_cells: missing,
        cells_not_in_catalog: notInCatalog,
        coverage_pct: Math.round((100 - missing.length) / 100 * 1000) / 10,
        complete: missing.length === 0,
      };
      if (missing.length > 0) {
        if (STRICT_100CELLS) {
          addViolation("(cell coverage)", "default_cells", `100셀 중 ${missing.length}셀 미커버: ${missing.slice(0, 10).join(", ")}${missing.length > 10 ? " …" : ""}`);
        } else {
          addWarning(`100셀 중 ${missing.length}셀 미커버(--strict-100cells 로 재실행하면 실패 처리): ${missing.slice(0, 10).join(", ")}${missing.length > 10 ? " …" : ""}`);
        }
      }
    }
  } else {
    addWarning("config/cell_catalog.json 이 없어 100셀 커버리지 검사를 생략했습니다(경고만 출력).");
  }

  // ---- 4. 라이브 프로브 (READY_NO_KEY + CONDITIONAL)
  if (SKIP_LIVE) {
    report.probes.push(...specs.map((s) => ({ site_id: s.site_id, status: "SKIPPED", note: "--skip-live" })));
  } else {
    const probeTargets = specs.filter((s) => s.feasibility === "READY_NO_KEY" || s.feasibility === "CONDITIONAL");
    for (const spec of probeTargets) {
      const result = await probeConnector(spec);
      report.probes.push({ site_id: spec.site_id, feasibility: spec.feasibility, ...result });
    }
  }

  // ---- 5. 요약 + 리포트 저장
  const okSpecs = report.schema_checks.filter((s) => s.ok).length;
  const probeOk = report.probes.filter((p) => p.status === "OK").length;
  const probeFail = report.probes.filter((p) => p.status !== "OK" && p.status !== "SKIPPED").length;
  const probeSkip = report.probes.filter((p) => p.status === "SKIPPED").length;
  report.summary = {
    spec_files: specFiles.length,
    schema_ok: okSpecs,
    schema_violations: violations.filter((v) => v.field === "(schema)" || v.field === "(json)").length,
    toss_spec_violations: violations.filter((v) => v.field === "spec_paths" || v.field === "spec_channels").length,
    zero_order_surface_violations: violations.filter((v) => v.field === "zero_order_surface").length,
    cell_coverage_pct: report.cell_coverage?.coverage_pct ?? null,
    probes_total: report.probes.length,
    probes_ok: probeOk,
    probes_failed: probeFail,
    probes_skipped: probeSkip,
    probes_local: report.probes.filter((p) => p.status === "LOCAL_ONLY").length,
    exit_code: violations.length > 0 || (STRICT_100CELLS && report.cell_coverage && !report.cell_coverage.complete) ? 1 : 0,
  };

  fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
  fs.writeFileSync(REPORT_PATH, JSON.stringify(report, null, 2), "utf8");

  // ---- 콘솔 표
  const pad = (s, n) => String(s ?? "").padEnd(n);
  const line = "=".repeat(104);
  console.log(line);
  console.log(
    `ROUTE VERIFICATION  (${report.generated_at})` +
      (SKIP_LIVE ? "  [오프라인 모드 --skip-live]" : "  [라이브 프로브 포함]") +
      (STRICT_100CELLS ? "  [엄격 100셀]" : "")
  );
  console.log(line);

  console.log("\n[1] 커넥터 스키마 검증 (connectors/*.spec.json)");
  if (specFiles.length === 0) {
    console.log("  (대상 없음 — 경고 참조)");
  } else {
    console.log(`  ${pad("site_id", 26)}${pad("category", 9)}${pad("protocol", 12)}${pad("tier", 20)}${pad("feasibility", 22)}판정`);
    for (const s of report.schema_checks) {
      console.log(
        `  ${pad(s.site_id ?? "(파싱실패)", 26)}${pad(s.category ?? "-", 9)}${pad(s.protocol ?? "-", 12)}${pad(s.route_tier ?? "-", 20)}${pad(s.feasibility ?? "-", 22)}${s.ok ? "OK" : "위반 " + s.errors.length + "건"}`
      );
    }
  }

  console.log("\n[2] Toss 공식 스펙 대조 (Zero Order Surface: 100% 읽기 전용)");
  const o = report.toss_spec_checks.openapi;
  const a = report.toss_spec_checks.asyncapi;
  console.log(`  openapi.json  : ${o ? (o.ok ? `OK — spec_paths ${o.declared_count}개 모두 존재 (paths 총 ${o.openapi_paths_count}개), 주문 경로 없음 ✅` : `불일치 ${o.missing_in_openapi.length}건: ${o.missing_in_openapi.slice(0, 5).join(", ")}${o.zero_order_surface?.errors.length ? ` / Zero Order 위반 ${o.zero_order_surface.errors.length}건` : ""}`) : "(대상 없음 — 생략)"}`);
  console.log(`  asyncapi.json : ${a ? (a.ok ? `OK — spec_channels ${a.declared_count}개 모두 존재 (channels 총 ${a.asyncapi_channels_count}개), 시세·호가 채널만 사용 ✅` : `불일치 ${a.missing_in_asyncapi.length}건: ${a.missing_in_asyncapi.slice(0, 5).join(", ")}${a.zero_order_surface?.errors.length ? ` / Zero Order 위반 ${a.zero_order_surface.errors.length}건` : ""}`) : "(대상 없음 — 생략)"}`);

  console.log("\n[3] 100셀 커버리지");
  const cc = report.cell_coverage;
  console.log(
    cc
      ? `  커버 ${cc.covered_cells}/100 (${cc.coverage_pct}%) — ${cc.complete ? "전부 커버 ✅" : `미커버 ${cc.missing_cells.length}셀`}`
      : "  (cell_catalog.json 없음 — 경고만 출력)"
  );

  console.log("\n[4] 라이브 프로브 (READY_NO_KEY / CONDITIONAL)");
  if (SKIP_LIVE) {
    console.log("  --skip-live: 프로브 생략");
  } else if (report.probes.length === 0) {
    console.log("  (대상 커넥터 없음)");
  } else {
    console.log(`  ${pad("site_id", 26)}${pad("feasibility", 22)}${pad("상태", 12)}${pad("HTTP", 7)}${pad("ms", 8)}${pad("형식", 6)}URL`);
    for (const p of report.probes) {
      console.log(
        `  ${pad(p.site_id, 26)}${pad(p.feasibility ?? "", 22)}${pad(p.status, 12)}${pad(p.http_status ?? "-", 7)}${pad(p.ms ?? "-", 8)}${pad(p.format ?? "-", 6)}${p.url ?? ""}`
      );
      if (p.note) console.log(`    ↳ note: ${p.note}`);
      if (p.sample) console.log(`    ↳ sample: ${truncate(p.sample, 200)}`);
    }
  }

  if (warnings.length > 0) {
    console.log(`\n[경고] ${warnings.length}건`);
    for (const w of warnings) console.log(`  ⚠ ${w}`);
  }

  if (violations.length > 0) {
    console.log(`\n[스키마/스펙 위반] ${violations.length}건 → exit 1`);
    for (const v of violations) console.log(`  ✗ ${v.file} [${v.field}] ${v.message}`);
  } else {
    console.log("\n스키마·Toss 스펙 위반 0건 ✅");
  }

  console.log(`\n리포트 저장: ${REPORT_PATH}`);
  console.log(`종료 코드: ${report.summary.exit_code}`);
  process.exitCode = report.summary.exit_code;
}

main().catch((err) => {
  console.error("[verify_routes] 치명 오류:", err);
  process.exitCode = 1;
});
