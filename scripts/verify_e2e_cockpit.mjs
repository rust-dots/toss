#!/usr/bin/env node
/**
 * verify_e2e_cockpit.mjs — 라이브 서버 종단 간(E2E) 검증 하네스 (Phase 3 QA)
 *
 * 대상: 실행 중인 코크핏 서버 (Rust axum + 정적 UI)
 *   COCKPIT_URL    기본 http://127.0.0.1:8787
 *   COCKPIT_WS_URL 기본 ws://127.0.0.1:8787/ws
 *
 * 검증 단계 (전부 통과해야 exit 0, 한 건이라도 실패하면 exit 1):
 *   1.  GET /api/snapshot         → ok===true, cells.length===100 (C01-01..C10-10 중복 0),
 *                                   connectors_summary.total===40
 *   2.  WS 연결 + POST /api/replay/trigger {scenario:"semiconductor_surge"}
 *       → 5초 내 cockpit:tick 수신, dirty_cells.length>0 && <100 (dirty-cell diff 규격)
 *   3.  GET /api/picks            → 1~3개, trace_cells/entry_price_guide/
 *                                   take_profit_guide/stop_loss_guide/mine_cells_clear 존재
 *   4.  GET /api/trace/005930     → cause_cells.length>0, flows.length>0
 *   5.  POST /api/pin {C03-02, 2.0} → ok===true, w_pin===2.0
 *       POST /api/pin {C03-02, 3.5} → invalid_weight 오류
 *   6.  POST /api/watchlist {005930 HOLDING 10 @62000} → GET 포함 확인 →
 *       POST /api/focus-holding {code:"005930"} → DELETE /api/watchlist/:id 정리
 *   7.  GET /api/health/connectors → connectors.length===40, 각 항목
 *                                   circuit_state/route_tier/feasibility/key_configured
 *   8.  POST /api/replay/trigger {scenario:"eod_score"} → GET /api/scorecard
 *       → summary.total_scored>=1 && daily_records.length>=1
 *   9.  POST /api/orders {ticker:"005930"} → HTTP 403 & error==="order_submission_disabled"
 *       (Zero Order Surface 구조적 차단 실증)
 *   10. GET /                     → HTML 응답 (정적 UI 서빙, 상태 200)
 *
 * 서버 기동: docs/RUNBOOK_AND_QA.md 참조.
 *
 * Node 22 내장 모듈만 사용 (fetch 내장, WebSocket 은 Node 22 전역).
 */

import process from "process";

const BASE_URL = process.env.COCKPIT_URL ?? "http://127.0.0.1:8787";
const WS_URL = process.env.COCKPIT_WS_URL ?? "ws://127.0.0.1:8787/ws";
const TICK_TIMEOUT_MS = 5_000;
const HTTP_TIMEOUT_MS = 10_000;

// ---------------------------------------------------------------- 결과 기록

const results = []; // { no, name, status: "PASS"|"FAIL"|"SKIP", ms, detail }

function record(no, name, status, ms, detail) {
  results.push({ no, name, status, ms, detail });
  const icon = status === "PASS" ? "✓" : status === "FAIL" ? "✗" : "–";
  console.log(`  ${icon} [${no}] ${name} (${ms}ms) — ${detail}`);
}

/** JSON fetch 래퍼 — 상태/본문/지연시간 반환 */
async function api(method, path, body) {
  const started = performance.now();
  try {
    const res = await fetch(`${BASE_URL}${path}`, {
      method,
      headers: body !== undefined ? { "Content-Type": "application/json" } : {},
      body: body !== undefined ? JSON.stringify(body) : undefined,
      signal: AbortSignal.timeout(HTTP_TIMEOUT_MS),
    });
    const ms = Math.round(performance.now() - started);
    const text = await res.text();
    let json = null;
    try {
      json = JSON.parse(text);
    } catch {
      json = null;
    }
    return { ok: res.ok, status: res.status, ms, json, text };
  } catch (err) {
    const ms = Math.round(performance.now() - started);
    return { ok: false, status: 0, ms, json: null, text: "", error: err?.message ?? String(err) };
  }
}

/** WebSocket 으로 cockpit:tick 메시지 대기 (timeoutMs 내) */
async function waitForTick(timeoutMs) {
  return new Promise((resolve) => {
    const started = performance.now();
    let ws;
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      try {
        ws?.close();
      } catch {
        /* noop */
      }
      resolve(result);
    };

    try {
      ws = new WebSocket(WS_URL);
    } catch (err) {
      finish({ ok: false, detail: `WS 생성 실패: ${err?.message ?? err}`, ms: Math.round(performance.now() - started), tick: null });
      return;
    }

    const timer = setTimeout(() => {
      finish({ ok: false, detail: `${timeoutMs}ms 내 cockpit:tick 미수신`, ms: Math.round(performance.now() - started), tick: null });
    }, timeoutMs);

    ws.onopen = () => {
      // 연결 성공 — 트리거는 호출부가 진행
    };
    ws.onerror = (e) => {
      clearTimeout(timer);
      finish({ ok: false, detail: `WS 오류: ${e?.message ?? "connection error"}`, ms: Math.round(performance.now() - started), tick: null });
    };
    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(typeof ev.data === "string" ? ev.data : "");
        if (msg?.type === "cockpit:tick") {
          clearTimeout(timer);
          finish({ ok: true, detail: `cockpit:tick 수신 (tick_seq=${msg.tick_seq ?? "?"})`, ms: Math.round(performance.now() - started), tick: msg });
        }
      } catch {
        /* JSON 아님 — 무시 */
      }
    };
  });
}

// ---------------------------------------------------------------- 단계 구현

/** 1. snapshot: 100셀 + 40커넥터 */
async function step1_snapshot() {
  const r = await api("GET", "/api/snapshot");
  if (r.error) return record(1, "GET /api/snapshot", "FAIL", r.ms, `연결 실패: ${r.error} — 서버가 실행 중인지 확인 (RUNBOOK §3)`);
  if (r.status !== 200) return record(1, "GET /api/snapshot", "FAIL", r.ms, `HTTP ${r.status}`);
  const j = r.json ?? {};
  const cells = Array.isArray(j.cells) ? j.cells : [];
  const ids = cells.map((c) => c.cell_id ?? c.id).filter(Boolean);
  const unique = new Set(ids);
  const total = j.connectors_summary?.total;
  const problems = [];
  if (j.ok !== true) problems.push(`ok=${JSON.stringify(j.ok)}`);
  if (cells.length !== 100) problems.push(`cells.length=${cells.length} (기대 100)`);
  if (unique.size !== ids.length) problems.push(`중복 cell_id ${ids.length - unique.size}건`);
  if (total !== 40) problems.push(`connectors_summary.total=${JSON.stringify(total)} (기대 40)`);
  // C01-01..C10-10 전체 커버 확인
  const expected = new Set();
  for (let w = 1; w <= 10; w++) for (let c = 1; c <= 10; c++) expected.add(`C${String(w).padStart(2, "0")}-${String(c).padStart(2, "0")}`);
  const missing = [...expected].filter((id) => !unique.has(id));
  if (missing.length > 0) problems.push(`미커버 ${missing.length}셀 (예: ${missing.slice(0, 3).join(",")})`);
  if (problems.length > 0) record(1, "GET /api/snapshot", "FAIL", r.ms, problems.join(", "));
  else record(1, "GET /api/snapshot", "PASS", r.ms, "ok=true, 100셀(C01-01..C10-10, 중복 0), connectors 40");
}

/** 2. WS cockpit:tick + replay trigger (semiconductor_surge) */
async function step2_tick() {
  const started = performance.now();
  // 리스너를 먼저 등록해 tick 수신 대기 Promise를 만든 뒤 연결·트리거한다.
  // (open → trigger → onmessage 재할당 사이에 tick이 도착해 소실되는 경쟁 상태 방지)
  let ws;
  let tickResolver = null;
  const tickPromise = new Promise((resolve) => {
    tickResolver = resolve;
  });
  let sawError = null;

  const connPromise = new Promise((resolve) => {
    let done = false;
    const fin = (ok) => {
      if (done) return;
      done = true;
      resolve(ok);
    };
    try {
      ws = new WebSocket(WS_URL);
    } catch {
      fin(false);
      return;
    }
    const t = setTimeout(() => fin(false), TICK_TIMEOUT_MS);
    ws.onopen = () => {
      clearTimeout(t);
      fin(true);
    };
    ws.onerror = (e) => {
      sawError = e?.message ?? "connection error";
      clearTimeout(t);
      fin(false);
    };
  });

  // 메시지 리스너: 연결 직후부터 모든 메시지를 검사 (재할당 없음)
  ws.onmessage = (ev) => {
    try {
      const msg = JSON.parse(typeof ev.data === "string" ? ev.data : "");
      if (msg?.type === "cockpit:tick" && tickResolver) {
        const r = tickResolver;
        tickResolver = null;
        r(msg);
      }
    } catch {
      /* JSON 아님 — 무시 */
    }
  };

  const opened = await connPromise;
  if (!opened) {
    record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), `WebSocket 연결 실패${sawError ? `: ${sawError}` : ""}`);
    return;
  }
  try {
    // 트리거: semiconductor_surge
    const trig = await api("POST", "/api/replay/trigger", { scenario: "semiconductor_surge" });
    if (trig.error || trig.status >= 400) {
      record(2, "WS /ws + replay trigger", "FAIL", trig.ms, `트리거 실패: HTTP ${trig.status} ${trig.error ?? ""}`);
      return;
    }
    // 5초 내 cockpit:tick 수신 대기 (dirty_cells 규격 확인)
    const tickResult = await Promise.race([
      tickPromise.then((msg) => ({ ok: true, msg })),
      new Promise((resolve) =>
        setTimeout(
          () => resolve({ ok: false, msg: null }),
          TICK_TIMEOUT_MS
        )
      ),
    ]);
    if (!tickResult.ok) {
      record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), `${TICK_TIMEOUT_MS}ms 내 cockpit:tick 미수신`);
      return;
    }
    const tick = tickResult.msg;
    const dirty = Array.isArray(tick?.dirty_cells) ? tick.dirty_cells : null;
    if (!dirty) {
      record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), "dirty_cells 필드 없음 (dirty-cell diff 규격 위반)");
      return;
    }
    if (dirty.length === 0) {
      record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), "dirty_cells.length===0 (diff 없음)");
      return;
    }
    if (dirty.length >= 100) {
      record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), `dirty_cells.length=${dirty.length} — 전체 전송 (규격 위반: dirty-cell diff 여야 함)`);
      return;
    }
    record(2, "WS /ws + replay trigger", "PASS", Math.round(performance.now() - started), `cockpit:tick 수신 (tick_seq=${tick.tick_seq ?? "?"}), dirty_cells=${dirty.length}개 (0<d<100 diff 규격 실증)`);
  } finally {
    try {
      ws.close();
    } catch {
      /* noop */
    }
  }
}

/** 3. picks: 1~3개 추천 + 필수 필드 */
async function step3_picks() {
  const r = await api("GET", "/api/picks");
  if (r.error || r.status !== 200) return record(3, "GET /api/picks", "FAIL", r.ms, `HTTP ${r.status} ${r.error ?? ""}`);
  const j = r.json ?? {};
  const picks = Array.isArray(j.picks) ? j.picks : Array.isArray(j) ? j : [];
  if (picks.length < 1 || picks.length > 3) {
    return record(3, "GET /api/picks", "FAIL", r.ms, `추천 ${picks.length}개 (기대 1~3개)`);
  }
  const required = ["trace_cells", "entry_price_guide", "take_profit_guide", "stop_loss_guide", "mine_cells_clear"];
  const problems = [];
  for (const [i, p] of picks.entries()) {
    for (const f of required) {
      if (!(f in p)) problems.push(`picks[${i}].${f} 없음`);
    }
  }
  if (problems.length > 0) record(3, "GET /api/picks", "FAIL", r.ms, problems.join(", "));
  else record(3, "GET /api/picks", "PASS", r.ms, `${picks.length}개 추천, 필수 필드 5종 모두 존재 (trace/가격가이드/지뢰확인)`);
}

/** 4. trace: 005930 인과 체인 */
async function step4_trace() {
  const r = await api("GET", "/api/trace/005930");
  if (r.error || r.status !== 200) return record(4, "GET /api/trace/005930", "FAIL", r.ms, `HTTP ${r.status} ${r.error ?? ""}`);
  const j = r.json ?? {};
  const cause = Array.isArray(j.cause_cells) ? j.cause_cells : [];
  const flows = Array.isArray(j.flows) ? j.flows : [];
  if (cause.length === 0 || flows.length === 0) {
    return record(4, "GET /api/trace/005930", "FAIL", r.ms, `cause_cells=${cause.length}, flows=${flows.length} (둘 다 >0 이어야 함)`);
  }
  record(4, "GET /api/trace/005930", "PASS", r.ms, `cause_cells ${cause.length}개, flows ${flows.length}개`);
}

/** 5. pin: set + invalid weight 거부 */
async function step5_pin() {
  const ok = await api("POST", "/api/pin", { cell_id: "C03-02", weight: 2.0 });
  if (ok.error || ok.status !== 200) return record(5, "POST /api/pin (2.0 / 3.5)", "FAIL", ok.ms, `정상 요청 실패: HTTP ${ok.status} ${ok.error ?? ""}`);
  const okBody = ok.json ?? {};
  if (okBody.ok !== true || Number(okBody.w_pin) !== 2.0) {
    return record(5, "POST /api/pin (2.0 / 3.5)", "FAIL", ok.ms, `ok=${JSON.stringify(okBody.ok)}, w_pin=${JSON.stringify(okBody.w_pin)} (기대 ok=true, w_pin=2.0)`);
  }
  const bad = await api("POST", "/api/pin", { cell_id: "C03-02", weight: 3.5 });
  const badBody = bad.json ?? {};
  const errorCode = badBody.error ?? badBody.code;
  if (bad.status < 400 || errorCode !== "invalid_weight") {
    return record(5, "POST /api/pin (2.0 / 3.5)", "FAIL", bad.ms, `잘못된 가중치 거부 실패: HTTP ${bad.status}, error=${JSON.stringify(errorCode)} (기대 invalid_weight)`);
  }
  record(5, "POST /api/pin (2.0 / 3.5)", "PASS", ok.ms + bad.ms, "w_pin=2.0 설정 OK, weight 3.5 → invalid_weight 거부 OK");
}

/** 6. watchlist + focus-holding + 정리 */
async function step6_watchlist() {
  const add = await api("POST", "/api/watchlist", { ticker: "005930", kind: "HOLDING", quantity: 10, avg_price: 62000 });
  if (add.error || add.status >= 400) {
    return record(6, "watchlist + focus-holding", "FAIL", add.ms, `등록 실패: HTTP ${add.status} ${add.error ?? ""}`);
  }
  const added = add.json ?? {};
  const id = added.id ?? added.holding?.id;
  const list = await api("GET", "/api/watchlist");
  if (list.error || list.status !== 200) {
    return record(6, "watchlist + focus-holding", "FAIL", list.ms, `조회 실패: HTTP ${list.status}`);
  }
  const holdings = Array.isArray(list.json?.holdings) ? list.json.holdings : Array.isArray(list.json) ? list.json : [];
  const found = holdings.some((h) => (h.ticker ?? h.code) === "005930" && (h.kind ?? "") === "HOLDING");
  if (!found) {
    return record(6, "watchlist + focus-holding", "FAIL", list.ms, "등록한 005930 HOLDING 이 조회 결과에 없음");
  }
  const focus = await api("POST", "/api/focus-holding", { code: "005930" });
  if (focus.error || focus.status >= 400) {
    return record(6, "watchlist + focus-holding", "FAIL", focus.ms, `focus-holding 실패: HTTP ${focus.status}`);
  }
  // 정리 (DELETE /api/watchlist/:id)
  let cleaned = false;
  if (id != null) {
    const del = await api("DELETE", `/api/watchlist/${id}`);
    cleaned = !del.error && del.status < 400;
  } else {
    // id 를 못 얻었으면 조회 결과에서 찾아 정리
    const entry = holdings.find((h) => (h.ticker ?? h.code) === "005930");
    if (entry?.id != null) {
      const del = await api("DELETE", `/api/watchlist/${entry.id}`);
      cleaned = !del.error && del.status < 400;
    }
  }
  if (!cleaned) {
    return record(6, "watchlist + focus-holding", "FAIL", focus.ms, "등록은 확인됐으나 DELETE 정리 실패 — 테스트 데이터 잔여");
  }
  record(6, "watchlist + focus-holding", "PASS", add.ms + focus.ms, "등록→조회 확인→focus-holding→삭제 정리 전체 OK");
}

/** 7. health/connectors: 40개 + 필수 필드 */
async function step7_health() {
  const r = await api("GET", "/api/health/connectors");
  if (r.error || r.status !== 200) return record(7, "GET /api/health/connectors", "FAIL", r.ms, `HTTP ${r.status} ${r.error ?? ""}`);
  const j = r.json ?? {};
  const connectors = Array.isArray(j.connectors) ? j.connectors : Array.isArray(j) ? j : [];
  if (connectors.length !== 40) {
    return record(7, "GET /api/health/connectors", "FAIL", r.ms, `connectors.length=${connectors.length} (기대 40)`);
  }
  const required = ["circuit_state", "route_tier", "feasibility", "key_configured"];
  const problems = [];
  for (const [i, c] of connectors.entries()) {
    for (const f of required) {
      if (!(f in c)) {
        problems.push(`connectors[${i}].${f} 없음`);
        if (problems.length >= 3) break;
      }
    }
    if (problems.length >= 3) break;
  }
  if (problems.length > 0) record(7, "GET /api/health/connectors", "FAIL", r.ms, problems.join(", "));
  else record(7, "GET /api/health/connectors", "PASS", r.ms, "40개 커넥터, circuit_state/route_tier/feasibility/key_configured 모두 존재");
}

/** 8. replay eod_score → scorecard */
async function step8_scorecard() {
  const trig = await api("POST", "/api/replay/trigger", { scenario: "eod_score" });
  if (trig.error || trig.status >= 400) {
    return record(8, "replay eod_score → scorecard", "FAIL", trig.ms, `트리거 실패: HTTP ${trig.status}`);
  }
  const r = await api("GET", "/api/scorecard");
  if (r.error || r.status !== 200) return record(8, "replay eod_score → scorecard", "FAIL", r.ms, `조회 실패: HTTP ${r.status}`);
  const j = r.json ?? {};
  const totalScored = j.summary?.total_scored;
  const daily = Array.isArray(j.daily_records) ? j.daily_records : [];
  if (!(Number(totalScored) >= 1) || daily.length < 1) {
    return record(8, "replay eod_score → scorecard", "FAIL", r.ms, `total_scored=${JSON.stringify(totalScored)}, daily_records=${daily.length} (각각 >=1 이어야 함)`);
  }
  record(8, "replay eod_score → scorecard", "PASS", trig.ms + r.ms, `total_scored=${totalScored}, daily_records=${daily.length}건`);
}

/** 9. orders: 403 order_submission_disabled (구조적 차단 실증) */
async function step9_ordersForbidden() {
  const r = await api("POST", "/api/orders", { ticker: "005930" });
  if (r.error) return record(9, "POST /api/orders (거부 확인)", "FAIL", r.ms, `연결 실패: ${r.error}`);
  const body = r.json ?? {};
  const errCode = body.error ?? body.code;
  if (r.status !== 403) {
    return record(9, "POST /api/orders (거부 확인)", "FAIL", r.ms, `HTTP ${r.status} (기대 403) — Zero Order Surface 위반!`);
  }
  if (errCode !== "order_submission_disabled") {
    return record(9, "POST /api/orders (거부 확인)", "FAIL", r.ms, `error=${JSON.stringify(errCode)} (기대 order_submission_disabled)`);
  }
  record(9, "POST /api/orders (거부 확인)", "PASS", r.ms, "HTTP 403 + order_submission_disabled — 주문 제출 구조적 차단 실증");
}

/** 10. 정적 UI 서빙 */
async function step10_index() {
  const r = await api("GET", "/");
  if (r.error) return record(10, "GET / (정적 UI)", "FAIL", r.ms, `연결 실패: ${r.error}`);
  const isHtml = /<html|<!doctype/i.test(r.text.slice(0, 1000));
  if (r.status !== 200 || !isHtml) {
    return record(10, "GET / (정적 UI)", "FAIL", r.ms, `HTTP ${r.status}, HTML=${isHtml}`);
  }
  record(10, "GET / (정적 UI)", "PASS", r.ms, `HTTP 200, HTML ${r.text.length.toLocaleString()}바이트`);
}

// ---------------------------------------------------------------- 메인

async function main() {
  const line = "─".repeat(88);
  console.log(line);
  console.log("  코크핏 라이브 서버 E2E 검증 — 10단계");
  console.log(line);
  console.log(`  대상 REST : ${BASE_URL}`);
  console.log(`  대상 WS   : ${WS_URL}`);
  console.log(line);

  const started = performance.now();
  await step1_snapshot();
  await step2_tick();
  await step3_picks();
  await step4_trace();
  await step5_pin();
  await step6_watchlist();
  await step7_health();
  await step8_scorecard();
  await step9_ordersForbidden();
  await step10_index();
  const totalMs = Math.round(performance.now() - started);

  const pass = results.filter((r) => r.status === "PASS").length;
  const fail = results.filter((r) => r.status === "FAIL").length;
  const skip = results.filter((r) => r.status === "SKIP").length;

  console.log(line);
  console.log("  [단계별 결과 표]");
  console.log(`  ${"단계".padEnd(4)} ${"검증".padEnd(34)} ${"결과".padEnd(6)} ${"지연".padStart(8)}  상세`);
  for (const r of results) {
    console.log(`  ${String(r.no).padEnd(4)} ${r.name.padEnd(34)} ${r.status.padEnd(6)} ${String(r.ms + "ms").padStart(8)}  ${r.detail}`);
  }
  console.log(line);
  console.log(`  합계: PASS ${pass} / FAIL ${fail} / SKIP ${skip} — 총 ${totalMs}ms`);
  console.log(line);

  if (fail > 0) {
    console.log("  결론: 실패 단계 존재 — exit 1");
    process.exit(1);
  }
  console.log("  결론: 전 단계 통과 — 라이브 서버 계약 준수");
  process.exit(0);
}

main().catch((err) => {
  console.error("verify_e2e_cockpit 비정상 종료:", err?.message ?? err);
  process.exit(1);
});
