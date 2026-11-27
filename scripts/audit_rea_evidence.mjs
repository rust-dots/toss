#!/usr/bin/env node
/**
 * audit_rea_evidence.mjs — REA Evidence 심층 감사기 (영아/QA 워커)
 *
 * `scripts/summarize_rea_evidence.mjs`의 한계(최상위 nr.dom만 봐서 dom_len: 2가
 * 찍히는 문제)를 해결한 후속 감사기다. `rea-evidence/*.evidence.json`의 실제
 * 구조를 심층 파싱한다:
 *
 *   records[0].normalized_result.steps[].artifacts.dom.value.text  (실제 DOM)
 *   records[0].normalized_result.events.items[]                    (네트워크)
 *
 * 각 사이트별로 다음을 리포트한다:
 *   - evidence_id, final_url, 총 요청 수
 *   - XHR / FETCH / Document 요청 전체 목록 (method, status, content-type)
 *   - POST request_body (base64 → UTF-8 디코딩)
 *   - 웹소켓 사용 여부
 *   - 4xx/5xx/timeout/failure 요청
 *   - DOM 텍스트 내 CAPTCHA/Cloudflare/로그인/Error 시그널
 *
 * 출력: stdout 사람용 표 + rea-evidence/REA_AUDIT_REPORT.json
 *
 * Node.js 22 내장 모듈만 사용(0-의존성).
 */
import fs from "fs";
import path from "path";
import process from "process";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
// 워크트리/메인 어느 쪽에서 실행되든 스크립트 기준으로 evidence 디렉터리를 찾는다.
const ROOT = path.resolve(__dirname, "..");
const EVIDENCE_DIR = fs.existsSync(path.join(ROOT, "rea-evidence"))
  ? path.join(ROOT, "rea-evidence")
  : path.join(process.cwd(), "rea-evidence");
const REPORT_PATH = path.join(EVIDENCE_DIR, "REA_AUDIT_REPORT.json");

// ---------------------------------------------------------------- 유틸

function decodeBody(body) {
  if (!body || body.state !== "captured") return null;
  const out = { media_type: body.media_type ?? null, bytes: body.bytes ?? null };
  let text = null;
  if (typeof body.text === "string" && body.text.length > 0) {
    text = body.text;
  } else if (typeof body.content === "string" && body.encoding === "base64") {
    const buf = Buffer.from(body.content, "base64");
    const sample = buf.subarray(0, 1000);
    let nonPrintable = 0;
    for (const byte of sample) {
      if (byte < 9 || (byte > 13 && byte < 32)) nonPrintable++;
    }
    if (sample.length > 0 && nonPrintable / sample.length > 0.05) {
      // 압축/바이너리 본문(예: clarity.ms deflate) — 콘솔·JSON 오염 방지
      out.binary = true;
      out.hex_preview = buf.subarray(0, 48).toString("hex");
      return out;
    }
    text = buf.toString("utf8");
  }
  if (text == null) return out;
  out.text = text;
  return out;
}

function matchAll(text, regex) {
  const out = [];
  let m;
  while ((m = regex.exec(text)) !== null) out.push(m[1] ?? m[0]);
  return [...new Set(out)];
}

// ---------------------------------------------------------------- 트랜잭션 재구성

/** events.items[] 를 transaction_id 기준으로 요청/응답/본문을 페어링한다. */
function rebuildTransactions(events) {
  const txs = new Map();
  const websockets = [];
  for (const ev of events) {
    switch (ev.kind) {
      case "request": {
        txs.set(ev.transaction_id, {
          transaction_id: ev.transaction_id,
          step_index: ev.step_index ?? null,
          method: ev.method ?? null,
          url: ev.url?.url ?? null,
          origin: ev.url?.origin ?? null,
          query_params: ev.url?.query_parameter_names ?? [],
          resource_type: ev.resource_type ?? null,
          request_body: null,
          status: null,
          failure: ev.failure ?? null,
          response_headers: ev.header_names ?? null,
          redirected_from: ev.redirected_from_transaction_id ?? null,
        });
        break;
      }
      case "network-content": {
        const tx = txs.get(ev.transaction_id);
        if (tx && ev.phase === "request") {
          tx.request_body = decodeBody(ev.body);
        }
        break;
      }
      case "response": {
        const tx = txs.get(ev.transaction_id);
        if (tx) {
          tx.status = ev.status ?? tx.status;
          if (ev.failure) tx.failure = ev.failure;
          if (ev.header_names) tx.response_headers = ev.header_names;
          if (ev.url?.url) tx.url = tx.url ?? ev.url.url;
        }
        break;
      }
      case "request-unfinished": {
        const tx = txs.get(ev.transaction_id);
        if (tx) tx.unfinished = true;
        break;
      }
      default: {
        if (String(ev.kind).toLowerCase().includes("websocket")) websockets.push(ev);
        break;
      }
    }
  }
  return { txs: [...txs.values()], websockets };
}

// ---------------------------------------------------------------- 시그널 추출

const CHALLENGE_PATTERNS = [
  { id: "captcha", re: /\b(?:captcha|recaptcha|hcaptcha|turnstile)\b/i },
  { id: "cloudflare", re: /\bcloudflare\b/i },
  { id: "login_wall", re: /(?:로그인|login)/i },
  { id: "error_page", re: /\berror\b|오류|에러/i },
  { id: "paywall", re: /(?:유료|구독|paywall|subscribe)/i },
];

/**
 * steps[].artifacts.dom.value.text 에서 실제 DOM 텍스트를 모두 모은다.
 * (summarize 스크립트가 못 찾던 바로 그 위치)
 */
function collectDomText(steps) {
  const parts = [];
  for (const step of steps ?? []) {
    const art = step?.artifacts?.dom;
    const text = art?.value?.text;
    if (art?.state === "captured" && typeof text === "string") parts.push(text);
  }
  return parts.join("\n");
}

function extractSignals(domText) {
  const signals = [];
  for (const { id, re } of CHALLENGE_PATTERNS) {
    const hits = domText.match(new RegExp(re.source, "gi"));
    if (hits && hits.length > 0) {
      signals.push({ signal: id, count: hits.length });
    }
  }
  return signals;
}

function extractTitle(domText) {
  const m = domText.match(/<title[^>]*>([^<]*)<\/title>/i);
  return m ? m[1].trim() : null;
}

function extractFeedHints(domText) {
  const hrefs = matchAll(
    domText,
    /href=["']([^"']*(?:rss|feed|atom|\.xml|openapi\.json|asyncapi\.json)[^"']*)["']/gi
  );
  const forms = matchAll(domText, /<form[^>]+action=["']([^"']+)["']/gi);
  const ajaxHints = matchAll(domText, /["'](\/[A-Za-z0-9_./-]+(?:\.do|\.json|\.xml|api\/[^"']{2,}))["']/g);
  return {
    feed_or_spec_hrefs: hrefs.slice(0, 20),
    form_actions: forms.slice(0, 10),
    ajax_path_hints: [...new Set(ajaxHints)].slice(0, 30),
  };
}

// ---------------------------------------------------------------- 감사 본체

function auditOne(filePath) {
  const raw = JSON.parse(fs.readFileSync(filePath, "utf8"));
  const rec = raw.records?.[0] ?? {};
  const nr = rec.normalized_result ?? {};
  const events = nr.events?.items ?? [];
  const steps = nr.steps ?? [];
  const { txs, websockets } = rebuildTransactions(events);
  const domText = collectDomText(steps);

  const byType = (t) => txs.filter((tx) => tx.resource_type === t);
  const interesting = txs.filter(
    (tx) =>
      ["document", "xhr", "fetch", "websocket"].includes(tx.resource_type) ||
      /json|xml|rss|feed|api|ajax|openapi|asyncapi/i.test(tx.url ?? "")
  );

  const badRequests = txs.filter(
    (tx) =>
      (tx.status && (tx.status >= 400 || tx.status === 0)) ||
      tx.failure ||
      tx.unfinished
  );

  const postBodies = txs
    .filter((tx) => tx.method === "POST" && tx.request_body)
    .map((tx) => ({
      transaction_id: tx.transaction_id,
      url: tx.url,
      media_type: tx.request_body.media_type,
      bytes: tx.request_body.bytes,
      binary: Boolean(tx.request_body.binary),
      text: tx.request_body.text ?? (tx.request_body.binary ? `(바이너리 본문, hex ${tx.request_body.hex_preview}…)` : null),
    }));

  const problems = [];
  if ((nr.completeness?.status ?? "unknown") !== "complete") {
    problems.push(`completeness=${nr.completeness?.status ?? "unknown"}`);
  }
  if (badRequests.length > 0) {
    problems.push(`${badRequests.length}개 요청 4xx/5xx/unfinished`);
  }

  return {
    file: path.basename(filePath),
    evidence_id: rec.evidence_id ?? null,
    scenario_sha256: rec.parameters?.scenario_sha256 ?? null,
    browser: {
      product: nr.browser?.product ?? null,
      version: nr.browser?.version ?? null,
      mode: nr.browser?.mode ?? null,
    },
    completeness: nr.completeness?.status ?? "unknown",
    duration_ms: nr.duration_ms ?? null,
    final_url: nr.steps?.at(-1)?.after_url?.url ?? nr.steps?.at(-1)?.before_url?.url ?? txs[0]?.url ?? null,
    dom_capture_location: "records[0].normalized_result.steps[].artifacts.dom.value.text",
    dom_chars_total: domText.length,
    dom_title: extractTitle(domText),
    total_requests: txs.length,
    request_breakdown: {
      document: byType("document").length,
      xhr: byType("xhr").length,
      fetch: byType("fetch").length,
      image: byType("image").length,
      script: byType("script").length,
      stylesheet: byType("stylesheet").length,
      other: txs.filter((t) => !["document", "xhr", "fetch", "image", "script", "stylesheet"].includes(t.resource_type)).length,
    },
    websockets: {
      used: websockets.length > 0,
      count: websockets.length,
      urls: [...new Set(websockets.map((w) => w.url?.url ?? w.url ?? null))].filter(Boolean),
    },
    requests_xhr_fetch_document: interesting
      .filter((tx) => ["document", "xhr", "fetch", "websocket"].includes(tx.resource_type))
      .map((tx) => ({
        method: tx.method,
        status: tx.status,
        resource_type: tx.resource_type,
        url: tx.url,
        content_type_header: tx.response_headers?.includes("content-type") ? "(헤더명만 캡처됨)" : undefined,
      })),
    post_request_bodies: postBodies,
    failed_or_slow: badRequests.map((tx) => ({
      method: tx.method,
      status: tx.status ?? null,
      failure: tx.failure ?? null,
      unfinished: Boolean(tx.unfinished),
      url: tx.url,
    })),
    dom_signals: extractSignals(domText),
    dom_extracts: extractFeedHints(domText),
    limitations: rec.limitations ?? [],
    problems,
  };
}

// ---------------------------------------------------------------- 메인

function main() {
  const files = fs
    .readdirSync(EVIDENCE_DIR)
    .filter((f) => f.endsWith(".evidence.json"))
    .sort();

  if (files.length === 0) {
    console.error(`[audit] evidence 파일이 없습니다: ${EVIDENCE_DIR}`);
    process.exitCode = 1;
    return;
  }

  const report = {
    generated_at: new Date().toISOString(),
    tool: "scripts/audit_rea_evidence.mjs",
    evidence_dir: path.relative(ROOT, EVIDENCE_DIR) || EVIDENCE_DIR,
    count: files.length,
    targets: {},
  };

  for (const f of files) {
    const key = f.replace(/\.evidence\.json$/, "");
    report.targets[key] = auditOne(path.join(EVIDENCE_DIR, f));
  }

  fs.writeFileSync(REPORT_PATH, JSON.stringify(report, null, 2), "utf8");

  // ---- stdout 사람용 표
  const line = "=".repeat(100);
  console.log(line);
  console.log(`REA EVIDENCE AUDIT  (${report.generated_at})  — 파일 ${report.count}건 → ${path.basename(REPORT_PATH)}`);
  console.log(line);

  for (const [key, t] of Object.entries(report.targets)) {
    console.log(`\n=== ${key} ===`);
    console.log(`  evidence_id    : ${t.evidence_id}`);
    console.log(`  final_url      : ${t.final_url}`);
    console.log(`  브라우저        : ${t.browser.product} ${t.browser.version ?? ""} (${t.browser.mode})`);
    console.log(`  completeness   : ${t.completeness}  duration: ${t.duration_ms}ms`);
    console.log(
      `  요청 수         : 총 ${t.total_requests} (document ${t.request_breakdown.document} / xhr ${t.request_breakdown.xhr} / fetch ${t.request_breakdown.fetch} / image ${t.request_breakdown.image} / script ${t.request_breakdown.script})`
    );
    console.log(`  웹소켓          : ${t.websockets.used ? `사용 (${t.websockets.count})` : "미사용"}`);
    console.log(`  DOM 캡처        : ${t.dom_chars_total}자 (${t.dom_capture_location})`);
    console.log(`  DOM <title>    : ${t.dom_title ?? "(없음)"}`);

    if (t.dom_signals.length > 0) {
      const sig = t.dom_signals.map((s) => `${s.signal}×${s.count}`).join(", ");
      console.log(`  ⚠ 시그널        : ${sig}`);
    }

    if (t.dom_extracts.feed_or_spec_hrefs.length > 0) {
      console.log("  피드/스펙 href  :");
      for (const h of t.dom_extracts.feed_or_spec_hrefs) console.log(`    - ${h}`);
    }

    console.log("  XHR/FETCH/Document 요청:");
    for (const r of t.requests_xhr_fetch_document) {
      console.log(`    [${r.status ?? "----"}] ${String(r.method).padEnd(4)} (${String(r.resource_type).padEnd(8)}) ${r.url}`);
    }

    if (t.post_request_bodies.length > 0) {
      console.log("  POST 본문 (디코딩):");
      for (const b of t.post_request_bodies) {
        const preview = String(b.text ?? "").replace(/\s+/g, " ").slice(0, 160);        console.log(`    tx ${b.transaction_id} → ${b.url}`);
        console.log(`      media=${b.media_type} bytes=${b.bytes}`);
        console.log(`      body: ${preview}${String(b.text ?? "").length > 160 ? " …" : ""}`);
      }
    }

    if (t.failed_or_slow.length > 0) {
      console.log(`  실패/4xx/5xx/unfinished (${t.failed_or_slow.length}건):`);
      for (const f2 of t.failed_or_slow.slice(0, 10)) {
        console.log(`    [${f2.status ?? "----"}] ${f2.method} ${f2.url} ${f2.failure ? `failure=${f2.failure}` : ""}`);
      }
      if (t.failed_or_slow.length > 10) console.log(`    … 외 ${t.failed_or_slow.length - 10}건 (JSON 리포트 참조)`);
    }

    if (t.problems.length > 0) console.log(`  ⚠ 문제: ${t.problems.join("; ")}`);
  }

  console.log(`\n리포트 저장 완료: ${REPORT_PATH}`);
}

main();
