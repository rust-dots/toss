#!/usr/bin/env node
/**
 * verify_data_quality.mjs — 40커넥터 실데이터 품질 자동 감사 하네스 (영아/Wave 4 QA)
 *
 * 대상: connectors/*.spec.json 전체(40개) 중 무인증 공개(READY_NO_KEY)·조건부(CONDITIONAL)
 *       라우트를 실제 HTTP/HTTPS로 프로빙하고, 응답에서 "정보의 질"을 실측한다.
 *
 * 프로빙 규칙 (스펙 계약 그대로):
 *   - KRX KIND (c09_krx_kind_today): 폼 바디 POST (body_template, euc-kr 응답 주의)
 *   - c01_upbit_ws / c01_binance_ws: probe_override_url REST 실측 (WS 직접 연결 대체)
 *   - local:// (c10_shadow_feed): LOCAL_ONLY 로 분류, 네트워크 프루브 없음
 *   - 무료/토스 키 필요(READY_WITH_FREE_KEY/READY_WITH_TOSS_KEY) 라우트 중 키 미설정:
 *     WAITING_KEY 로 분류 (네트워크 호출 안 함)
 *   - 그 외: probe_override_url || url 로 GET (기본)
 *
 * 각 응답의 품질 실측:
 *   - http_status / latency_ms
 *   - soft_error (봇차단·오류 페이지): <title>404, Access Denied, Just a moment,
 *     오류페이지, 정책브리핑 - Error 등
 *   - items_extracted: 프로토콜별 추출 가능 아이템 건수 실측
 *       rss/atom: <item>/<entry> 태그 수
 *       rest_json: JSON 파싱 후 최상위 배열 또는 items/list/observations/data[].rows 등
 *       csv: 데이터 행 수(헤더 제외, 빈 줄 제외)
 *       rest_xml: XML <item>/<entry>/<row>/<record> 수
 *       html_xhr/html_table: HTML 링크/행 파싱 (KIND: EUC-KR 테이블 행, trendforce: 기사 링크,
 *         korea.kr/FSC: 목록 링크)
 *   - noise_ratio: 추출 시도 대비 노이즈(스팸 키워드·광고·중복) 비율 근사
 *   - freshness: 최신 발행일 가능한 경우 파싱(pubDate/date) 후 최근성 판정
 *
 * 판정(threshold):
 *   PASS = 핵심 공개 라우트(READY_NO_KEY) 대다수 정상(>= 80%)
 *          && soft_error 0건 && 파싱 깨짐(프로토콜 기대 형식 파싱 실패) 0건
 *   WAITING_KEY/LOCAL_ONLY 는 판정에서 제외되되 표에는 표시된다.
 *
 * 결과: 콘솔 표 + rea-evidence/DATA_QUALITY_REPORT.json 저장
 *   exit 0 = PASS, exit 1 = FAIL
 *
 * 사용법:
 *   node scripts/verify_data_quality.mjs               # 실네트워크 프로빙 (기본)
 *   node scripts/verify_data_quality.mjs --skip-live   # 스키마·분류만 (네트워크 없음)
 *
 * Node 22 내장 모듈만 사용 (0-의존성).
 */

import fs from "fs";
import path from "path";
import process from "process";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const CONNECTORS_DIR = path.join(ROOT, "connectors");
const EVIDENCE_DIR = path.join(ROOT, "rea-evidence");
const REPORT_PATH = path.join(EVIDENCE_DIR, "DATA_QUALITY_REPORT.json");

const args = process.argv.slice(2);
const SKIP_LIVE = args.includes("--skip-live");

const PROBE_TIMEOUT_MS = 15_000;
/** 스펙 헤더에 없어도 공통으로 실어 보내는 QA 식별 UA */
const QA_UA =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36 radial-cockpit-qa/0.1";

// ---------------------------------------------------------------- 유틸

/** Soft Error / 봇차단 페이지 판정용 패턴 (본문 4KB 내 검사) */
const SOFT_ERROR_PATTERNS = [
  { re: /<title>[^<]*\b404\b[^<]*<\/title>/i, id: "<title>404" },
  { re: /Access Denied/i, id: "Access Denied" },
  { re: /Just a moment\.\.\./i, id: "Just a moment (Cloudflare)" },
  { re: /오류페이지/i, id: "오류페이지" },
  { re: /정책브리핑\s*-\s*Error/i, id: "정책브리핑 Error 페이지" },
  { re: /Attention Required!|Cloudflare Ray ID/i, id: "Cloudflare challenge" },
  { re: /ERROR: The requested URL could not be retrieved/i, id: "Squid error" },
];

function truncate(text, n) {
  const s = String(text ?? "");
  return s.length > n ? s.slice(0, n) + "…" : s;
}

function classifyFormat(contentType, bodyText) {
  const ct = (contentType ?? "").toLowerCase();
  if (/\bjson\b/i.test(ct) || /^\s*[[{]/.test(bodyText ?? "")) return "JSON";
  if (/\bxml\b/i.test(ct) || /^\s*<\?xml/i.test(bodyText ?? "") || /^\s*<(rss|feed)\b/i.test(bodyText ?? "")) return "XML";
  if (/\bcsv\b/i.test(ct) || /^[^,\n]+,[^,\n]+,/.test((bodyText ?? "").split(/\r?\n/)[0] ?? "")) return "CSV";
  if (/text\/html|<html|<!doctype html/i.test(ct + " " + (bodyText ?? "").slice(0, 200))) return "HTML";
  return "TEXT";
}

/** 스펙 헤더의 ${VAR} / {VAR} 플레이스홀더 치환 (QA 기본값 포함) */
function resolveHeaders(spec) {
  const headers = { "User-Agent": QA_UA, Accept: "*/*", ...(spec.headers ?? {}) };
  for (const [k, v] of Object.entries(headers)) {
    if (typeof v !== "string") continue;
    let s = v;
    s = s.replace(/\$\{BROWSER_UA\}/g, QA_UA);
    s = s.replace(/\{BROWSER_UA\}/g, QA_UA);
    s = s.replace(/\$\{SEC_USER_AGENT\}/g, process.env.SEC_USER_AGENT || "radial-cockpit-qa/0.1 (data-quality-audit; contact@example.com)");
    s = s.replace(/\{SEC_USER_AGENT\}/g, process.env.SEC_USER_AGENT || "radial-cockpit-qa/0.1 (data-quality-audit; contact@example.com)");
    headers[k] = s;
  }
  return headers;
}

/** body_template 의 {TODAY_YYYY-MM-DD}, {YYYYMM} 등 날짜 플레이스홀더 치환 */
function resolveBody(spec) {
  if (spec.method !== "POST") return undefined;
  let body = typeof spec.body_template === "string" ? spec.body_template : null;
  if (body == null) return undefined;
  const now = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const ymd = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  const ymdComp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}`;
  const ym = `${now.getFullYear()}${pad(now.getMonth() + 1)}`;
  body = body
    .replaceAll("{TODAY_YYYY-MM-DD}", ymd)
    .replaceAll("{TODAY}", ymdComp)
    .replaceAll("{YYYYMM}", ym)
    .replaceAll("{YYYY-MM-DD}", ymd);
  return body;
}

// ---------------------------------------------------------------- 추출기 (프로토콜별)

/** RSS/Atom: <item> 또는 <entry> 태그 수 + 최신 pubDate */
function extractFromXml(text) {
  const items = (text.match(/<(?:item|entry)[\s>]/gi) ?? []).length;
  const dates = [...text.matchAll(/<(?:pubDate|published|updated|dc:date)>([^<]+)<\/(?:pubDate|published|updated|dc:date)>/gi)]
    .map((m) => m[1].trim())
    .filter(Boolean);
  let latestDate = null;
  for (const d of dates) {
    const t = Date.parse(d);
    if (!Number.isNaN(t) && (latestDate === null || t > latestDate.t)) latestDate = { t, raw: d };
  }
  return { count: items, latestDate };
}

/** CSV: 헤더 제외 데이터 행 수 */
function extractFromCsv(text) {
  const lines = text.split(/\r?\n/).filter((l) => l.trim().length > 0);
  const header = lines[0] ?? "";
  const isNumericRow = (l) =>
    l.split(",").some((c) => /^[.\-+\d]/.test(c.trim()) || /^\d{4}-\d{2}-\d{2}/.test(c.trim()));
  let count = 0;
  for (let i = 1; i < lines.length; i++) {
    if (lines[i] === header) continue;
    if (isNumericRow(lines[i])) count++;
  }
  return { count };
}

/** JSON: 최상위/공통 래퍼 배열 탐색으로 아이템 수 실측 */
function extractFromJson(text, spec) {
  let j;
  try {
    j = JSON.parse(text);
  } catch {
    return { parseBroken: true, count: 0, latestDate: null };
  }
  // 중첩 래퍼 경로(chart.result[0], data.response[0] 등) 대응: extractors 힌트 우선
  // - root 힌트 또는 심볼/가격 필드의 "$.chart.result[0].meta.regularMarketPrice" 경로에서 역산
  const rootHint =
    (typeof spec?.extractors?.root === "string" && spec.extractors.root) ||
    (typeof spec?.extractors?.price === "string" && spec.extractors.price.includes(".meta.")
      ? spec.extractors.price.replace(/\.\w+\.[\w.]+$/, "")
      : null);
  if (rootHint) {
    const segs = rootHint.replace(/^\$\.?/, "").split(".");
    let cur = j;
    for (const seg of segs) {
      if (seg.endsWith("[0]")) {
        cur = cur?.[seg.slice(0, -3)];
        if (Array.isArray(cur)) cur = cur[0];
      } else {
        cur = cur?.[seg];
      }
      if (cur == null) break;
    }
    if (cur && typeof cur === "object") {
      const meta = cur.meta ?? cur;
      const hasQuote =
        (meta.regularMarketPrice ?? meta.price ?? meta.lastPrice ?? meta.currentContent) != null ||
        (cur.timestamp ?? cur.indicators) != null;
      if (hasQuote) {
        const tMs = meta.regularMarketTime ? meta.regularMarketTime * 1000 : null;
        return {
          count: 1,
          latestDate: tMs ? { t: tMs, raw: new Date(tMs).toISOString() } : null,
          wrapper: `$.${rootHint}`,
        };
      }
    }
  }
  // 단일 시세/상태 객체 응답(binance ticker/price, 업비트 1건 등): 가격 필드 1건으로 인정
  const singleQuote =
    j &&
    typeof j === "object" &&
    !Array.isArray(j) &&
    ["price", "trade_price", "last", "lastPrice", "regularMarketPrice", "c"].some((k) => k in j);
  if (singleQuote) {
    return { count: 1, latestDate: null, wrapper: "$(single quote)" };
  }
  // 병렬 컬럼 구조(SEC EDGAR filings.recent.{form[],filingDate[]}): 동일 길이 문자열/값 배열 2개 이상 = 아이템 N건
  if (j && typeof j === "object" && !Array.isArray(j)) {
    const parallel = findParallelColumns(j, 0);
    if (parallel) {
      let latestDate = null;
      const dateCol = parallel.cols.find((c) => /date|time/i.test(c.name) && parallel.len > 0);
      if (dateCol?.arr?.[0]) {
        const t = Date.parse(String(dateCol.arr[0]));
        if (!Number.isNaN(t)) latestDate = { t, raw: String(dateCol.arr[0]) };
      }
      return { count: parallel.len, latestDate, wrapper: `$(parallel columns @ ${parallel.path})` };
    }
  }
  const candidates = [];
  const pushArray = (v, pathLabel) => {
    if (Array.isArray(v) && v.length > 0) candidates.push({ arr: v, pathLabel });
  };
  if (Array.isArray(j)) pushArray(j, "$");
  if (j && typeof j === "object") {
    for (const key of ["items", "list", "observations", "results", "result", "data", "response", "body", "row", "rows", "records", "docs", "studies", "meta"]) {
      const v = j[key];
      if (Array.isArray(v)) pushArray(v, `$.${key}`);
      else if (v && typeof v === "object" && !Array.isArray(v)) {
        // data: { lineDataList: [...] } 같은 중첩 래퍼 1단계 더
        for (const k2 of ["lineDataList", "items", "list", "rows", "row", "result", "data"]) {
          if (Array.isArray(v[k2])) pushArray(v[k2], `$.${key}.${k2}`);
        }
      }
    }
  }
  if (candidates.length === 0) return { count: 0, latestDate: null, wrapper: null };
  // "객체 배열" 우선 — 아이템으로 인정
  const objArr = candidates.find((c) => c.arr.every((x) => x && typeof x === "object" && !Array.isArray(x)));
  const best = objArr ?? candidates[0];
  // 최신성: date/time 계열 필드 스캔
  let latestDate = null;
  for (const item of best.arr.slice(0, 50)) {
    if (!item || typeof item !== "object") continue;
    for (const [k, v] of Object.entries(item)) {
      if (/date|time/i.test(k) && typeof v === "string" && v.length >= 8) {
        const t = Date.parse(v) || (v.match(/^\d{8}$/) ? Date.parse(`${v.slice(0, 4)}-${v.slice(4, 6)}-${v.slice(6, 8)}`) : NaN);
        if (!Number.isNaN(t) && (latestDate === null || t > latestDate.t)) latestDate = { t, raw: v };
      }
    }
    if (latestDate) break;
  }
  return { count: best.arr.length, latestDate, wrapper: best.pathLabel };
}

/** GDELT lastupdate.txt 등 매니페스트: http 링크 라인 수 = 아이템 */
function extractFromManifest(text) {
  const lines = text.split(/\r?\n/).filter((l) => l.includes("http"));
  return { count: lines.length };
}

/** 병렬 컬럼 구조 탐지: 같은 객체 안 동일 길이(>=3)의 배열 2개 이상 (SEC EDGAR filings.recent 등) */
function findParallelColumns(node, depth) {
  if (depth > 3 || !node || typeof node !== "object" || Array.isArray(node)) return null;
  const arrs = Object.entries(node).filter(([, v]) => Array.isArray(v) && v.length >= 3 && v.every((x) => typeof x === "string" || x == null || typeof x === "number"));
  if (arrs.length >= 2) {
    const len = arrs[0][1].length;
    if (arrs.every(([, v]) => v.length === len)) {
      return { len, cols: arrs.map(([name, arr]) => ({ name, arr })), path: arrs.map(([n]) => n).join(",") };
    }
  }
  for (const v of Object.values(node)) {
    if (v && typeof v === "object" && !Array.isArray(v)) {
      const found = findParallelColumns(v, depth + 1);
      if (found) return found;
    }
  }
  return null;
}

/** KIND(EUC-KR 테이블 행) + 일반 HTML: 링크·행 파싱 */
function extractFromHtml(text, siteId) {
  // EUC-KR(KIND) 응답은 charset 힌트로 이미 디코딩을 시도했다. 구조 카운트로 품질을 잡는다.
  const tableRows = (text.match(/<tr[\s>]/gi) ?? []).length;
  const anchors = [...text.matchAll(/<a\s[^>]*href="([^"]+)"|<a\s[^>]*onclick="([^"]+)"/gi)];
  const detailAnchors = anchors.filter((m) => {
    const payload = `${m[1] ?? ""} ${m[2] ?? ""}`;
    return /rcept_no|openDisclsViewer|dialogOpen|pressReleaseView|\/no010101\/|press-releases\/|presscenter\/news\/\d{8}/.test(payload);
  }).length;
  const detailLinks =
    siteId === "c09_krx_kind_today"
      ? (text.match(/openDisclsViewer\('/g) ?? []).length
      : detailAnchors;
  const dates = [...text.matchAll(/20\d{2}[-.\/]\d{2}[-.\/]\d{2}/g)].map((m) => m[0]);
  let latestDate = null;
  for (const d of dates) {
    const t = Date.parse(d.replace(/\./g, "-").replace(/\//g, "-"));
    if (!Number.isNaN(t) && (latestDate === null || t > latestDate.t)) latestDate = { t, raw: d };
  }
  const count =
    siteId === "c09_krx_kind_today"
      ? detailLinks
      : Math.max(detailLinks, Math.min(Math.max(tableRows - 1, 0), 300));
  return { count: Math.max(0, count), latestDate, tableRows, anchorCount: anchors.length };
}

/** 노이즈/스팸 휴리스틱: 광고·무관 키워드·빈 제목 비율 근사 */
function estimateNoise(text, format, items) {
  const t = (text ?? "").slice(0, 20_000);
  const spamHits = (t.match(/(광고|advertising|sponsor|casino|pill|viagra|crypto airdrop|porn|loan shark)/gi) ?? []).length;
  const base = Math.max(items, 1);
  const ratio = Math.min(1, spamHits / base);
  return { spamHits, noise_ratio: Math.round(ratio * 1000) / 1000 };
}

// ---------------------------------------------------------------- 프로브

/**
 * 라우트 분류:
 *   LOCAL_ONLY   — local:// 스펙 (네트워크 없음)
 *   WAITING_KEY  — 키 필요 라우트 중 필수 키 미설정
 *   PROBE        — 실네트워크 프로빙 대상
 */
function classifyRoute(spec) {
  if (spec.protocol === "shadow_local" || spec.method === "LOCAL" || String(spec.url).startsWith("local://")) {
    return "LOCAL_ONLY";
  }
  const required = (spec.auth_env ?? []).filter((n) => n !== "BROWSER_UA" && n !== "SEC_USER_AGENT");
  if (required.length > 0 && required.some((n) => !process.env[n])) {
    return "WAITING_KEY";
  }
  return "PROBE";
}

async function probeRoute(spec, bodyOverride) {
  const override = spec.probe_override_url || spec.url;
  const method = spec.method === "POST" ? "POST" : "GET";
  const headers = resolveHeaders(spec);
  const body = bodyOverride ?? resolveBody(spec);
  if (body != null && !Object.keys(headers).some((h) => h.toLowerCase() === "content-type")) {
    headers["Content-Type"] = "application/x-www-form-urlencoded";
  }
  const started = performance.now();
  try {
    const res = await fetch(override, {
      method,
      headers,
      body,
      redirect: "follow",
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    });
    const ms = Math.round(performance.now() - started);
    const buf = await res.arrayBuffer();
    // EUC-KR(KIND) 응답 디코딩: charset 힌트 기반 (Node TextDecoder 다른 라벨 대응)
    let text;
    const ct = res.headers.get("content-type") ?? "";
    if (/euc-?kr|cp949|ks_c_5601/i.test(ct) || /euc-?kr|cp949/i.test(override)) {
      try {
        text = new TextDecoder("euc-kr").decode(buf);
      } catch {
        text = Buffer.from(buf).toString("utf8");
      }
    } else {
      text = Buffer.from(buf).toString("utf8");
    }
    const sample = text.slice(0, 1_048_576);
    const format = classifyFormat(ct, sample);
    return { ok: res.ok, status: res.status, ms, ct, format, text: sample, finalUrl: res.url };
  } catch (err) {
    const ms = Math.round(performance.now() - started);
    const reason =
      err?.name === "TimeoutError" || err?.name === "AbortError"
        ? `timeout(${PROBE_TIMEOUT_MS}ms)`
        : err?.cause?.code ?? err?.message ?? String(err);
    return { ok: false, status: 0, ms, ct: "", format: null, text: "", error: reason };
  }
}

// ---------------------------------------------------------------- 품질 판정

function assessQuality(spec, result, expectFormat) {
  const { text, format, status } = result;
  const softError = SOFT_ERROR_PATTERNS.find((p) => p.re.test(text.slice(0, 4096)));
  let extract = { count: 0, latestDate: null };
  let parseBroken = false;

  if (result.ok && !softError && text) {
    if (format === "JSON") extract = extractFromJson(text, spec);
    else if (format === "XML") extract = extractFromXml(text);
    else if (format === "CSV") extract = extractFromCsv(text);
    else if (format === "HTML") extract = extractFromHtml(text, spec.site_id);
    else if (spec.extractors?.format === "lastupdate_txt" || /lastupdate\.txt/i.test(result.finalUrl ?? "")) {
      extract = extractFromManifest(text);
    } else extract = { count: 0, latestDate: null };
    parseBroken = extract.parseBroken === true;
  }

  // 프로토콜 기대 형식과 실측 형식 불일치 = 파싱 깨짐 (soft error 는 별도)
  // probe URL 이 HTML 페이지(보도자료 목록 등)를 가리키면 HTML 응답이 정상이다.
  const probeIsHtmlPage =
    /\/(press-releases|presscenter|no010101|pressReleaseList|briefing)/i.test(result.finalUrl ?? "") &&
    !/\.(xml|rss|json|csv)(\?|$)/i.test(result.finalUrl ?? "");
  const formatMismatch =
    result.ok &&
    !softError &&
    expectFormat &&
    format &&
    !expectFormat.includes(format) &&
    !(spec.protocol === "html_xhr" && ["HTML", "JSON", "TEXT"].includes(format)) &&
    !(probeIsHtmlPage && format === "HTML");

  const noise = estimateNoise(text, format, extract.count);

  // 최신성: 최근 7일 내 발행물이 있으면 fresh
  const now = Date.now();
  const freshWithin7d = extract.latestDate ? now - extract.latestDate.t <= 7 * 24 * 3600 * 1000 : null;

  const problems = [];
  if (!result.ok && status !== 200) problems.push(`HTTP ${result.status || "ERR"}`);
  if (softError) problems.push(`soft_error: ${softError.id}`);
  if (parseBroken) problems.push("JSON 파싱 실패");
  if (formatMismatch) problems.push(`형식 불일치: 기대 ${expectFormat.join("/")} 실측 ${format}`);
  if (result.ok && !softError && extract.count === 0 && !result.error) problems.push("items_extracted=0");

  return {
    items_extracted: extract.count,
    extract_wrapper: extract.wrapper ?? null,
    latest_date: extract.latestDate?.raw ?? null,
    fresh_within_7d: freshWithin7d,
    soft_error: softError ? softError.id : null,
    parse_broken: parseBroken,
    format_mismatch: formatMismatch,
    noise_ratio: noise.noise_ratio,
    spam_hits: noise.spamHits,
    problems,
  };
}

/** 프로토콜 → 기대 응답 형식 (formatMismatch 판정용) */
function expectFormats(spec, probeUrl) {
  // probe_override_url 이 매니페스트/HTML 페이지면 그 형식이 정상 응답이다.
  if (spec.extractors?.format === "lastupdate_txt" || /lastupdate\.txt/i.test(probeUrl ?? "")) {
    return ["TEXT", "CSV"];
  }
  switch (spec.protocol) {
    case "rss":
    case "atom":
      return ["XML"];
    case "rest_json":
      return ["JSON"];
    case "rest_xml":
      return ["XML"];
    case "csv":
      return ["CSV"];
    case "html_xhr":
    case "html_table":
      return ["HTML", "JSON"];
    default:
      return null;
  }
}

// ---------------------------------------------------------------- 메인

async function main() {
  const line = "─".repeat(112);
  console.log(line);
  console.log("  실데이터 품질 자동 감사 — connectors/*.spec.json (무인증 공개·조건부 라이브 프로빙)");
  console.log(line);
  console.log(`  모드: ${SKIP_LIVE ? "--skip-live (네트워크 없음, 분류만)" : "라이브 프로빙"}`);
  console.log(line);

  const files = fs
    .readdirSync(CONNECTORS_DIR)
    .filter((f) => f.endsWith(".spec.json"))
    .sort();
  const rows = [];
  const nowIso = new Date().toISOString();

  for (const f of files) {
    let spec;
    try {
      spec = JSON.parse(fs.readFileSync(path.join(CONNECTORS_DIR, f), "utf8"));
    } catch (err) {
      rows.push({ site_id: f, file: f, route_class: "SPEC_ERROR", verdict: "FAIL", problems: [`스펙 파싱 실패: ${err.message}`] });
      continue;
    }

    const routeClass = classifyRoute(spec);
    const row = {
      site_id: spec.site_id ?? f,
      file: f,
      category: spec.category,
      protocol: spec.protocol,
      feasibility: spec.feasibility,
      route_class: routeClass === "PROBE" ? "LIVE_PROBE" : routeClass,
      probe_url: spec.probe_override_url || spec.url,
      verdict: null,
      http_status: null,
      latency_ms: null,
      items_extracted: null,
      extract_wrapper: null,
      latest_date: null,
      fresh_within_7d: null,
      soft_error: null,
      parse_broken: false,
      format_mismatch: false,
      noise_ratio: null,
      problems: [],
    };

    if (SKIP_LIVE) {
      row.verdict = routeClass === "PROBE" ? "SKIP" : routeClass === "LOCAL_ONLY" ? "LOCAL_ONLY" : "WAITING_KEY";
      rows.push(row);
      continue;
    }

    if (routeClass === "LOCAL_ONLY") {
      row.verdict = "LOCAL_ONLY";
      row.problems = [];
      rows.push(row);
      continue;
    }
    if (routeClass === "WAITING_KEY") {
      const required = (spec.auth_env ?? []).filter((n) => n !== "BROWSER_UA" && n !== "SEC_USER_AGENT");
      const missing = required.filter((n) => !process.env[n]);
      row.verdict = "WAITING_KEY";
      row.problems = [];
      row.waiting_keys = missing;
      rows.push(row);
      continue;
    }

    let result = await probeRoute(spec);
    // KIND 당일 공시: 장외시간(자정~새벽)·주말에는 당일 0행이 정상 동작이다.
    // 스펙 limitation("selDate=전일 처리 로직 필요") 계약에 따라 어제 날짜로 1회 폴백 프로브.
    if (spec.site_id === "c09_krx_kind_today" && result.ok) {
      const kindText = result.text ?? "";
      if (!(kindText.match(/openDisclsViewer\('/g) ?? []).length) {
        const y = new Date(Date.now() - 24 * 3600 * 1000);
        const pad = (n) => String(n).padStart(2, "0");
        const ymd = `${y.getFullYear()}-${pad(y.getMonth() + 1)}-${pad(y.getDate())}`;
        const bodyFallback = String(spec.body_template ?? "").replaceAll("{TODAY_YYYY-MM-DD}", ymd);
        if (bodyFallback) {
          const fallback = await probeRoute(spec, bodyFallback);
          if (fallback.ok) result = fallback;
        }
      }
    }
    row.http_status = result.status || null;
    row.latency_ms = result.ms;
    if (result.error) {
      row.verdict = "FAIL";
      row.problems = [`네트워크 오류: ${result.error}`];
      rows.push(row);
      continue;
    }
    const q = assessQuality(spec, result, expectFormats(spec, spec.probe_override_url || spec.url));
    Object.assign(row, {
      items_extracted: q.items_extracted,
      extract_wrapper: q.extract_wrapper,
      latest_date: q.latest_date,
      fresh_within_7d: q.fresh_within_7d,
      soft_error: q.soft_error,
      parse_broken: q.parse_broken,
      format_mismatch: q.format_mismatch,
      noise_ratio: q.noise_ratio,
    });
    row.verdict = q.problems.length === 0 ? "OK" : "FAIL";
    row.problems = q.problems;
    rows.push(row);
  }

  // ---- threshold 판정
  const probes = rows.filter((r) => r.route_class === "LIVE_PROBE");
  const noKeyProbes = probes.filter((r) => r.feasibility === "READY_NO_KEY");
  const noKeyOk = noKeyProbes.filter((r) => r.verdict === "OK").length;
  const softErrors = rows.filter((r) => r.soft_error);
  const parseBroken = rows.filter((r) => r.parse_broken || r.format_mismatch);
  const netErrors = rows.filter((r) => r.verdict === "FAIL" && (r.problems ?? []).some((p) => p.startsWith("네트워크 오류")));

  const noKeyHealthy = noKeyProbes.length === 0 ? true : noKeyOk / noKeyProbes.length >= 0.8;
  const pass =
    SKIP_LIVE
      ? true // --skip-live: 네트워크 없이 분류·스키마 정리만 — 품질 판정 대상 없음
      : noKeyHealthy && softErrors.length === 0 && parseBroken.length === 0;
  const skipLiveVerdict = SKIP_LIVE ? "SKIP" : null;

  // ---- 요약 통계
  const summary = {
    generated_at: nowIso,
    tool: "scripts/verify_data_quality.mjs",
    mode: SKIP_LIVE ? "skip-live" : "live",
    total_specs: files.length,
    live_probed: probes.length,
    ready_no_key_probed: noKeyProbes.length,
    ready_no_key_ok: noKeyOk,
    waiting_key: rows.filter((r) => r.route_class === "WAITING_KEY").length,
    local_only: rows.filter((r) => r.route_class === "LOCAL_ONLY").length,
    ok_count: probes.filter((r) => r.verdict === "OK").length,
    fail_count: rows.filter((r) => r.verdict === "FAIL").length,
    soft_error_count: softErrors.length,
    parse_broken_count: parseBroken.length,
    network_error_count: netErrors.length,
    threshold: {
      rule: "READY_NO_KEY 라우트 >=80% 정상 && soft_error 0건 && 파싱 깨짐 0건",
      no_key_ok_ratio: noKeyProbes.length ? Math.round((noKeyOk / noKeyProbes.length) * 1000) / 10 : null,
      soft_errors_zero: softErrors.length === 0,
      parse_broken_zero: parseBroken.length === 0,
    },
    verdict: skipLiveVerdict ?? (pass ? "PASS" : "FAIL"),
  };

  // ---- 리포트 저장
  fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
  fs.writeFileSync(
    REPORT_PATH,
    JSON.stringify({ ...summary, results: rows }, null, 2) + "\n",
    "utf8"
  );

  // ---- 콘솔 표
  const pad = (s, n) => String(s ?? "").padEnd(n);
  const padS = (s, n) => String(s ?? "").padStart(n);
  console.log("");
  console.log("  [라우트 분류·프로브 결과 표]");
  console.log(
    `  ${pad("site_id", 24)}${pad("feas", 22)}${pad("분류", 12)}${pad("HTTP", 6)}${padS("ms", 6)}  ${pad("items", 6)}${pad("soft_err", 10)}${pad("판정", 10)}문제`
  );
  for (const r of rows) {
    const cls =
      r.route_class === "LIVE_PROBE" ? "LIVE" :
      r.route_class === "LOCAL_ONLY" ? "LOCAL" :
      r.route_class === "WAITING_KEY" ? "KEY대기" : r.route_class;
    console.log(
      `  ${pad(r.site_id, 24)}${pad(r.feasibility ?? "", 22)}${pad(cls, 12)}${pad(r.http_status ?? "-", 6)}${padS(r.latency_ms ?? "-", 6)}  ${pad(r.items_extracted ?? "-", 6)}${pad(r.soft_error ?? "-", 10)}${pad(r.verdict, 10)}${(r.problems ?? []).join("; ").slice(0, 60)}`
    );
  }

  console.log("");
  console.log("  [품질 요약]");
  console.log(`  스펙 ${summary.total_specs}개 = 라이브 ${summary.live_probed} + 키대기 ${summary.waiting_key} + 로컬 ${summary.local_only}`);
  console.log(`  라이브 OK ${summary.ok_count} / FAIL ${summary.fail_count} (네트워크 오류 ${summary.network_error_count} 포함)`);
  console.log(`  READY_NO_KEY 정상률: ${summary.threshold.no_key_ok_ratio == null ? "n/a" : `${summary.threshold.no_key_ok_ratio}% (${summary.ready_no_key_ok}/${summary.ready_no_key_probed})`} (기준 >=80%)`);
  console.log(`  Soft Error: ${summary.soft_error_count}건 (기준 0건)`);
  console.log(`  파싱 깨짐/형식 불일치: ${summary.parse_broken_count}건 (기준 0건)`);
  console.log(`  최신성 확보(7일 내 발행): ${rows.filter((r) => r.fresh_within_7d).length}개 라우트`);

  console.log(line);
  if (SKIP_LIVE) {
    console.log("  결론: SKIP — --skip-live 모드 (네트워크 프로빙 없이 라우트 분류만 수행)");
  } else if (summary.verdict === "PASS") {
    console.log("  결론: PASS — 실데이터 품질 계약 준수 (핵심 공개 라우트 대다수 정상, Soft Error/파싱 깨짐 0건)");
  } else {
    console.log("  결론: FAIL — 아래 라우트 확인 필요:");
    for (const r of rows.filter((x) => x.verdict === "FAIL")) {
      console.log(`    ✗ ${r.site_id}: ${(r.problems ?? []).join("; ")}`);
    }
  }
  console.log(`  리포트 저장: ${path.relative(ROOT, REPORT_PATH)}`);
  console.log(line);

  process.exitCode = pass ? 0 : 1;
}

main().catch((err) => {
  console.error("verify_data_quality 비정상 종료:", err?.message ?? err);
  process.exitCode = 1;
});
