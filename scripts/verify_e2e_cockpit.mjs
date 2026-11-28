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
 *                                   connectors_summary.total===40,
 *                                   ok+degraded+waiting_key===total,
 *                                   (있을 때) by_window C01..C10 상태 검증,
 *                                   Wave 10: 셀 collection_status(VERIFIED_LIVE|ERROR)·
 *                                   error_reason_code·verified_sources·last_verified_at,
 *                                   global_money_flow 계약 검증
 *   2.  WS 연결 + POST /api/replay/trigger {scenario:"semiconductor_surge"}
 *       → 5초 내 cockpit:tick 수신, dirty_cells.length>0 && <100 (dirty-cell diff 규격)
 *   3.  GET /api/picks            → 1~2개 (--live-all-error 시 0~2개),
 *                                   trace_cells/entry_price_guide/
 *                                   take_profit_guide/stop_loss_guide/mine_cells_clear 존재,
 *                                   ETF/ETN/레버리지/인버스/KOSDAQ/우선주 0건
 *   4.  GET /api/trace/005930     → cause_cells.length>0, flows.length>0
 *   5.  POST /api/pin {C03-02, 2.0} → ok===true, w_pin===2.0
 *       POST /api/pin {C03-02, 3.5} → invalid_weight 오류
 *   6.  POST /api/watchlist {005930 HOLDING 10 @62000} → GET 포함 확인 →
 *       POST /api/focus-holding {code:"005930"} → DELETE /api/watchlist/:id 정리
 *   7.  GET /api/health/connectors → connectors.length===40, 각 항목
 *                                   circuit_state/route_tier/feasibility/key_configured
 *       + GET /api/health/summary → HTTP 200, total===40, error_count>=0,
 *                                   verified_live_ok>=0, by_window C01..C10 상태 검증
 *   8.  POST /api/replay/trigger {scenario:"eod_score"} → GET /api/scorecard
 *       → summary.total_scored>=1 && daily_records.length>=1
 *   9.  POST /api/orders {ticker:"005930"} → HTTP 403 & error==="order_submission_disabled"
 *       (Zero Order Surface 구조적 차단 실증)
 *   10. GET /                     → HTML 응답 (정적 UI 서빙, 상태 200)
 *
 *   --- Wave 4 확장 (기본 실행에 포함, --phase3 선택 시 1~10만) ---
 *   11. POST /api/situation/check → 200 + ok===true + latest.{regime, summary_ko, checked_at}
 *       GET /api/situation/hourly → 200 + ok===true (1시간 주기 정세 이력)
 *   12. 매수 보유종목 대응책: POST /api/watchlist {005930, HOLDING, 10 @70000} →
 *       GET /api/holdings/playbooks → playbooks[]에 005930 포함, 각 항목
 *       action/urgency/stop_loss_ref/take_profit_1_ref/action_steps_ko>=1/
 *       invalidation_triggers_ko>=1/read_only_notice_ko 확인 →
 *       DELETE /api/watchlist/:id 로 원상복구
 *   13. GET /api/cells/C03-02/evidence → 200 + ok===true + cell_id==="C03-02" +
 *       evidence[] 스키마 (source_type/items/item_count 필수)
 *   14. GET /api/snapshot 실데이터 유입·품질 계약 → live_items_ingested>=1 또는
 *       quality_summary 존재 + picks[] (<=2, KOSPI 우량주) 각 항목에 quality_score/quality_grade
 *
 *   --- Wave 6C 확장 (기본 실행에 포함, --phase3 선택 시 1~10만) ---
 *   15. JARVIS 전술 브리핑 & 실시간 속보 매수·매도 선별 계약:
 *       GET /api/snapshot → jarvis_briefing.{regime, world_headline_ko,
 *       buy_directive_ko, sell_directive_ko, read_only_notice_ko} 비어 있지 않은 문자열
 *       (Wave 10 '토스 수동 주문' 안내 및 --phase3/레거시 '100% 읽기 전용' 모두 허용),
 *       Array.isArray(breaking_flashes).
 *       GET /api/breaking → HTTP 200, ok===true, 동일 jarvis_briefing·breaking_flashes.
 *       breaking_flashes[] 원소는 BreakingFlashVerdict:
 *       flash_id/title/jarvis_verdict_ko 비어 있지 않은 문자열,
 *       buy_candidates·sell_avoid_candidates 는 FlashStockSelection 배열.
 *       각 후보 원소가 있으면 ticker/name_ko/action/reason_ko.
 *       두 배열이 비어 있으면 통과. 안내는 읽기 전용이며 주문 API를 호출하지 않는다.
 *   16. KRX 실시세/모드 & 스냅샷 w_pin 정합성:
 *       snapshot.market_data_mode ∈ {LIVE_TOSS, PUBLIC_KRX, SHADOW},
 *       cells 100개 전부 유한한 숫자 w_pin.
 *       POST /api/pin {C03-02, 2.0} 후 GET /api/snapshot 재조회 시 C03-02.w_pin===2.0,
 *       이어서 weight 1.0 으로 원복하고 재조회로 확인.
 *
 *   --- Wave 8/10/11/12 확장 (기본 실행에 포함, --phase3 선택 시 1~10만) ---
 *   17. GET /api/snapshot 의 sector_desk: top_sector_id 가 C01..C09,
 *       sectors.length===9, read_only_notice_ko 가 비어 있지 않은 문자열.
 *       GET /api/sector-desk 와 GET /api/sector-desk?sector=C03 은 HTTP 200,
 *       ok===true, sectors.length===9.
 *       ?sector=C03 은 active_sector_id==="C03", active_sector_stocks.length>=1.
 *       GET /api/sector-desk?sector=INVALID 는 HTTP 400, error==="invalid_sector".
 *       active_sector_stocks 와 prime_value_volume_picks (<=2) 중 downside_shield 가
 *       있는 종목은 max_loss_pct 가 (0, 3.0001], risk_reward_ratio>=1.799,
 *       stop < safe_entry < target, highlight_tier 가
 *       PRIME_VALUE_VOLUME|SECTOR_LEADER|WAIT_PULLBACK|MINE_BLOCKED.
 *       lead_picks(존재 시 <=2)·prime_value_volume_picks·active_sector_stocks 는
 *       ETF/KOSDAQ/우선주 0건.
 *   18. Toss 수동 주문 5중 게이트 + 계좌 요약(?refresh=1, keys_configured) & 자격증명 검증. 레거시 step9는 그대로 유지.
 *       GET /api/toss/order-readiness?symbol=005930 → HTTP 200, ok===true,
 *       manual_only===true, enabled 는 boolean, keys_configured 는 boolean,
 *       window_notice_ko 는 사람 확인 문구, market_phase/regular_session_open/manual_hint_ko 포함.
 *       user_confirmed:false → 403 manual_confirmation_required.
 *       confirmed_at_ms 가 120초 과거 → 400 stale_confirmation.
 *       005930 BUY LIMIT 가격 "55813" → 422 tick_misaligned.
 *       3-상태 라이브 준비 검증:
 *         - 키 미설정: 정렬 주문 & buying-power → 503 toss_keys_missing
 *         - 허용 IP 차단: 403 toss_ip_not_allowed (또는 시퀀스 미바인딩 시 503/403)
 *         - enabled===true: 실주문과 buying-power 미전송 safety skip
 *       GET /api/v1/account/summary & ?refresh=1 → HTTP 200, Cache-Control: no-store,
 *       keys_configured 불리언 일관성 & fresh-probe as_of 갱신, positions 배열,
 *       unavailable_reason_code/connection_error_code 점검, ts[cs]k_ 포함 시크릿 0건.
 *       POST /api/v1/toss/credentials: 빈 값 및 account_seq=0/"0"/-1 → 400,
 *       account_seq 생략 dry_run 프로브 → non-400 (connected:false),
 *       Step 18 전후 .env & data/.env 바이트 동일·시크릿 0건.
 *
 * 서버 기동: docs/RUNBOOK_AND_QA.md 참조.
 *
 * Node 22 내장 모듈만 사용 (fetch 내장, WebSocket 은 Node 22 전역).
 */

import fs from "node:fs";
import path from "node:path";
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

/** JSON fetch 래퍼 — 상태/본문/지연시간/Cache-Control 반환 */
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
    return {
      ok: res.ok,
      status: res.status,
      ms,
      json,
      text,
      cacheControl: res.headers.get("cache-control"),
    };
  } catch (err) {
    const ms = Math.round(performance.now() - started);
    return { ok: false, status: 0, ms, json: null, text: "", cacheControl: null, error: err?.message ?? String(err) };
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

const TELEMETRY_WINDOW_IDS = [
  "C01", "C02", "C03", "C04", "C05",
  "C06", "C07", "C08", "C09", "C10",
];
const C01_C09_TELEMETRY_STATUSES = ["verified", "pending", "error"];
const C10_TELEMETRY_STATUSES = ["quote", "error"];

const PURGED_NON_KOSPI_TICKERS = new Set([
  "091160", "471760", "487240", "449450", "466920",
  "305540", "244580", "466940", "069500", "305720",
  "247540", "196170", "035760", "005935",
  "122630", "114800", "252670", "233740",
]);
const NON_BLUE_CHIP_NAME_RE =
  /^(?:KODEX|TIGER|KBSTAR|ARIRANG|ACE|SOL|PLUS|KOSEF|HANARO|TIMEFOLIO)\b|\bETN\b|레버리지|인버스|스팩/i;
const VALID_CELL_ERROR_REASON_CODES = new Set([
  "KEY_MISSING",
  "WAITING_KEY",
  "CIRCUIT_OPEN",
  "FETCH_FAILED",
  "NO_VERIFIED_RECORDS",
  "STALE",
  "SYNTHETIC_ONLY",
  "UNOFFICIAL_ONLY",
  "NO_LIVE_DATA",
  "OFFLINE",
  "TOSS_IP_NOT_ALLOWED",
  "IP_NOT_ALLOWED",
  "AUTH_REQUIRED",
]);
const KNOWN_MARKET_DIRECTIONS = [
  "RISK_ON", "NEUTRAL", "CAUTION", "RISK_OFF",
  "RiskOn", "Neutral", "Caution", "RiskOff",
];
const SECRET_KEYS = [
  "client_secret",
  "access_token",
  "refresh_token",
  "client_id",
  "account_seq",
  "account_no",
  "toss_client_id",
  "toss_client_secret",
  "toss_account_seq",
  "account_number",
];

function inspectBlueChipPick(item, where, problems) {
  if (!item || typeof item !== "object" || Array.isArray(item)) {
    problems.push(`${where} 객체 아님`);
    return;
  }
  const ticker = String(item.ticker ?? item.code ?? item.symbol ?? "").trim();
  if (!ticker) {
    problems.push(`${where} ticker 없음`);
    return;
  }
  if (PURGED_NON_KOSPI_TICKERS.has(ticker)) {
    problems.push(`${where} 금지 티커 ${ticker} (ETF/KOSDAQ/우선주)`);
  }
  if (/^\d{6}$/.test(ticker) && !ticker.endsWith("0")) {
    problems.push(`${where} 우선주/비보통주 의심 티커 ${ticker}`);
  }
  if (typeof item.kind === "string") {
    const kind = item.kind.trim().toUpperCase();
    if (!["EQUITY", "STOCK"].includes(kind)) {
      problems.push(`${where}.kind=${JSON.stringify(item.kind)} (기대 EQUITY/STOCK)`);
    }
  }
  if (typeof item.security_type === "string") {
    const secType = item.security_type.trim().toUpperCase();
    if (!["STOCK", "EQ", "EQUITY"].includes(secType)) {
      problems.push(`${where}.security_type=${JSON.stringify(item.security_type)} (기대 STOCK/EQ)`);
    }
  }
  if (typeof item.market === "string") {
    const market = item.market.trim().toUpperCase();
    if (!["KOSPI", "KRX"].includes(market)) {
      problems.push(`${where}.market=${JSON.stringify(item.market)} (기대 KOSPI/KRX)`);
    }
  }
  if (item.is_etf === true) {
    problems.push(`${where}.is_etf=true`);
  }
  const nameKo = item.name_ko ?? item.name;
  if (typeof nameKo === "string" && NON_BLUE_CHIP_NAME_RE.test(nameKo)) {
    problems.push(`${where} 비우량/ETF/ETN/스팩 종목명=${JSON.stringify(nameKo)}`);
  }
}

const RAW_SECRET_PATTERNS = [
  /(?:TOSS_CLIENT_SECRET|TOSS_CLIENT_ID|TOSS_ACCOUNT_SEQ)\s*=\s*\S+/i,
  /\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/i,
  /\bts[cs]k_[A-Za-z0-9_-]{4,}/i,
  /(?<![0-9A-Za-z-])\d{3,4}-\d{2,4}-\d{4,6}(?![0-9A-Za-z-])/,
];

function assertNoSecrets(obj, text, label, problems, extraLiterals = []) {
  if (obj && typeof obj === "object") {
    const stack = [obj];
    const seen = new Set();
    while (stack.length > 0) {
      const cur = stack.pop();
      if (!cur || typeof cur !== "object" || seen.has(cur)) continue;
      seen.add(cur);
      if (Array.isArray(cur)) {
        for (const el of cur) stack.push(el);
        continue;
      }
      for (const k of SECRET_KEYS) {
        if (Object.prototype.hasOwnProperty.call(cur, k)) {
          problems.push(`${label} 시크릿 키 노출(${k})`);
        }
      }
      for (const v of Object.values(cur)) {
        if (v && typeof v === "object") stack.push(v);
      }
    }
  }
  if (typeof text === "string") {
    for (const pat of RAW_SECRET_PATTERNS) {
      if (pat.test(text)) {
        problems.push(`${label} 원문 시크릿/토큰/계좌번호 패턴 노출`);
        break;
      }
    }
    for (const literal of extraLiterals) {
      if (typeof literal === "string" && literal.length > 0 && text.includes(literal)) {
        problems.push(`${label} 입력 시크릿 리터럴 반사 노출`);
        break;
      }
    }
  }
}

/** Wave 9 창별 텔레메트리(by_window C01..C10) 구조·상태 검증 */
function inspectByWindow(byWindow, label, problems) {
  if (!byWindow || typeof byWindow !== "object" || Array.isArray(byWindow)) {
    problems.push(`${label} 객체 아님`);
    return;
  }
  for (const winId of TELEMETRY_WINDOW_IDS) {
    if (!(winId in byWindow)) {
      problems.push(`${label}.${winId} 없음`);
      continue;
    }
    const entry = byWindow[winId];
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      problems.push(`${label}.${winId} 객체 아님`);
      continue;
    }
    const allowed = winId === "C10" ? C10_TELEMETRY_STATUSES : C01_C09_TELEMETRY_STATUSES;
    if (!allowed.includes(entry.status)) {
      problems.push(`${label}.${winId}.status=${JSON.stringify(entry.status)} (기대 ${allowed.join("/")})`);
    }
  }
}

let lastSnapshotActualErrorCells = null;

/** Wave 10/11 셀 진실 계약 검증 */
function inspectCellsTruth(cells, problems) {
  const cellErrs = [];
  const c01ToC09Errors = [];
  let verifiedCount = 0;
  let errorCount = 0;
  for (const c of cells) {
    const id = c?.cell_id ?? c?.id ?? "?";
    const status = c?.collection_status;
    if (status !== "VERIFIED_LIVE" && status !== "ERROR") {
      cellErrs.push(`${id}.collection_status=${JSON.stringify(status)}`);
      continue;
    }
    if (!Array.isArray(c.verified_sources)) {
      cellErrs.push(`${id}.verified_sources 배열 아님`);
      continue;
    }
    if (status === "ERROR") {
      errorCount += 1;
      if (!String(id).startsWith("C10-")) {
        c01ToC09Errors.push({ cellId: id, reason: c.error_reason_code ?? "?" });
      }
      if (typeof c.error_reason_code !== "string" || !VALID_CELL_ERROR_REASON_CODES.has(c.error_reason_code)) {
        cellErrs.push(`${id}.error_reason_code=${JSON.stringify(c.error_reason_code)}`);
      }
      if (c.verified_sources.length !== 0) {
        cellErrs.push(`${id}.verified_sources=${JSON.stringify(c.verified_sources)} (ERROR 시 [])`);
      }
      if (c.last_verified_at !== null) {
        cellErrs.push(`${id}.last_verified_at=${JSON.stringify(c.last_verified_at)} (ERROR 시 null)`);
      }
    } else {
      verifiedCount += 1;
      if (c.verified_sources.length < 1 || c.verified_sources.includes("c10_shadow_feed")) {
        cellErrs.push(`${id}.verified_sources=${JSON.stringify(c.verified_sources)} (VERIFIED_LIVE 부적합)`);
      }
      if (typeof c.last_verified_at !== "string" || c.last_verified_at.trim().length === 0) {
        cellErrs.push(`${id}.last_verified_at=${JSON.stringify(c.last_verified_at)} (VERIFIED_LIVE 시 문자열 필수)`);
      }
    }
  }
  if (cellErrs.length > 0) {
    const preview = cellErrs.slice(0, 4).join(", ");
    problems.push(`셀 truth 계약 위반 ${cellErrs.length}건 (${preview}${cellErrs.length > 4 ? " …" : ""})`);
  }
  return { verifiedCount, errorCount, c01ToC09Errors };
}

/** Wave 10 global_money_flow 계약 검증 */
function inspectGlobalMoneyFlow(gmf, liveAllError, problems) {
  if (!gmf || typeof gmf !== "object" || Array.isArray(gmf)) {
    problems.push("global_money_flow 객체 없음");
    return null;
  }
  if (typeof gmf.regime_headline !== "string" || gmf.regime_headline.trim().length === 0) {
    problems.push(`global_money_flow.regime_headline=${JSON.stringify(gmf.regime_headline)}`);
  }
  if (typeof gmf.market_direction !== "string" || !KNOWN_MARKET_DIRECTIONS.includes(gmf.market_direction)) {
    problems.push(`global_money_flow.market_direction=${JSON.stringify(gmf.market_direction)}`);
  }
  for (const listName of ["inflow_sectors", "outflow_sectors"]) {
    const arr = gmf[listName];
    if (!Array.isArray(arr)) {
      problems.push(`global_money_flow.${listName} 배열 아님`);
      continue;
    }
    for (const [i, sec] of arr.entries()) {
      if (sec?.lead_picks !== undefined && sec?.lead_picks !== null) {
        if (!Array.isArray(sec.lead_picks)) {
          problems.push(`global_money_flow.${listName}[${i}].lead_picks 배열 아님`);
        } else {
          if (sec.lead_picks.length > 2) {
            problems.push(`global_money_flow.${listName}[${i}].lead_picks.length=${sec.lead_picks.length} (기대 <=2)`);
          }
          for (const [j, pk] of sec.lead_picks.entries()) {
            inspectBlueChipPick(pk, `global_money_flow.${listName}[${i}].lead_picks[${j}]`, problems);
          }
        }
      }
    }
  }
  for (const sigName of ["bull_signals", "bear_signals"]) {
    const arr = gmf[sigName];
    if (!Array.isArray(arr)) {
      problems.push(`global_money_flow.${sigName} 배열 아님`);
      continue;
    }
    for (const [i, sig] of arr.entries()) {
      if (sig?.collection_status !== undefined && sig.collection_status !== "VERIFIED_LIVE") {
        problems.push(`global_money_flow.${sigName}[${i}].collection_status=${JSON.stringify(sig.collection_status)}`);
      }
    }
  }
  if (!Array.isArray(gmf.top_picks)) {
    problems.push("global_money_flow.top_picks 배열 아님");
  } else {
    if (gmf.top_picks.length > 2) {
      problems.push(`global_money_flow.top_picks.length=${gmf.top_picks.length} (기대 <=2)`);
    }
    for (const [i, pk] of gmf.top_picks.entries()) {
      inspectBlueChipPick(pk, `global_money_flow.top_picks[${i}]`, problems);
    }
  }
  const vCnt = gmf.verified_cell_count;
  const eCnt = gmf.error_cell_count;
  if (!Number.isInteger(vCnt) || vCnt < 0 || !Number.isInteger(eCnt) || eCnt < 0) {
    problems.push(`global_money_flow 셀 카운트 비정상 (verified=${JSON.stringify(vCnt)}, error=${JSON.stringify(eCnt)})`);
  } else if (vCnt + eCnt !== 100) {
    problems.push(`global_money_flow 셀 합계 불일치: ${vCnt}+${eCnt}!==100`);
  } else if (eCnt === 100 && (gmf.bull_signals?.length > 0 || gmf.bear_signals?.length > 0)) {
    problems.push(`error_cell_count=100 인데 bull/bear_signals 비어 있지 않음 (${gmf.bull_signals?.length}/${gmf.bear_signals?.length})`);
  }
  if (liveAllError && eCnt !== 100) {
    problems.push(`--live-all-error 모드 기대 error_cell_count=100 (실제 ${JSON.stringify(eCnt)})`);
  }
  return { vCnt, eCnt };
}

const C10_QUOTE_CELL_IDS = ["C10-01", "C10-02", "C10-07", "C10-09"];
const C10_FLOW_CELL_IDS = ["C10-03", "C10-04", "C10-05", "C10-06", "C10-10"];
const C10_FLOW_ACTIONABLE_CODES = new Set([
  "KEY_MISSING",
  "TOSS_IP_NOT_ALLOWED",
  "AUTH_REQUIRED",
  "FETCH_FAILED",
  "STALE",
]);
const GENUINE_DILUTION_RE =
  /유상증자|전환사채|교환사채|신주인수권부사채|\bCB\b|\bBW\b|rights\s+offering|convertible\s+bond|dilution/i;
const GENUINE_AUDIT_BLOCK_RE =
  /관리종목|감사의견|부적정|한계적정|\bblock\b|audit\s+opinion|management\s+designation/i;

/** Wave 12: 검증 사이트 도메인 정확성 검사 (c07_ 임상시험 오분류 & C09-06/07 오탐 차단) */
async function verifyDomainAccuracy(snapshotJson, problems) {
  const cells = Array.isArray(snapshotJson?.cells) ? snapshotJson.cells : [];
  for (const c of cells) {
    const cid = String(c?.cell_id ?? c?.id ?? "");
    if (!cid || cid.startsWith("C07-")) continue;
    const srcs = Array.isArray(c.verified_sources) ? c.verified_sources : [];
    const badSrc = srcs.find((s) => String(s ?? "").startsWith("c07_"));
    if (badSrc) {
      problems.push(`도메인 오염: ${cid}.verified_sources에 ${badSrc} 포함`);
    }
  }

  const flashes = Array.isArray(snapshotJson?.breaking_flashes) ? snapshotJson.breaking_flashes : [];
  for (const [i, flash] of flashes.entries()) {
    if (!flash || typeof flash !== "object") continue;
    const siteId = String(flash.site_id ?? "");
    const title = String(flash.title ?? "");
    const matched = [
      ...(Array.isArray(flash.matched_cells) ? flash.matched_cells : []),
      ...[
        ...(Array.isArray(flash.buy_candidates) ? flash.buy_candidates : []),
        ...(Array.isArray(flash.sell_avoid_candidates) ? flash.sell_avoid_candidates : []),
      ].flatMap((st) => (Array.isArray(st?.matched_cells) ? st.matched_cells : [])),
    ].map((c) => String(c ?? ""));
    if (siteId.startsWith("c07_")) {
      const cross = matched.filter((cid) => cid && !cid.startsWith("C07-"));
      if (cross.length > 0) {
        problems.push(`도메인 오염: breaking_flashes[${i}](${siteId}) 비-C07 셀 매칭 (${cross.slice(0, 3).join(",")})`);
      }
    }
    if (matched.includes("C09-06") && /\b(?:ECB|PCB)\b/i.test(title) && !GENUINE_DILUTION_RE.test(title)) {
      problems.push(`도메인 오매칭: breaking_flashes[${i}] C09-06 ECB/PCB 오탐 (${title.slice(0, 60)})`);
    }
  }

  const picks = Array.isArray(snapshotJson?.picks) ? snapshotJson.picks : [];
  for (const [i, pk] of picks.entries()) {
    if (!pk || typeof pk !== "object") continue;
    const traceCells = Array.isArray(pk.trace_cells) ? pk.trace_cells.map(String) : [];
    if (!traceCells.some((cid) => cid.startsWith("C07-"))) {
      const evItems = Array.isArray(pk.evidence_items) ? pk.evidence_items : [];
      const badEv = evItems.find((ev) => String(ev?.site_id ?? "").startsWith("c07_"));
      if (badEv) {
        problems.push(`도메인 오염: snapshot.picks[${i}].evidence_items에 ${badEv.site_id} 포함`);
      }
    }
  }

  const canaryCells = [
    "C01-01", "C02-04", "C03-02", "C04-03", "C05-04",
    "C06-02", "C08-01", "C09-06", "C09-07", "C10-01",
  ];
  const activeNonC07 = cells
    .filter((c) => {
      const cid = String(c?.cell_id ?? c?.id ?? "");
      return cid && !cid.startsWith("C07-") && (Number(c.independent_sources) > 0 || Number(c.attention_score) > 0);
    })
    .map((c) => String(c.cell_id ?? c.id))
    .slice(0, 12);
  const probeCellIds = [...new Set([...canaryCells, ...activeNonC07])];

  const evResponses = await Promise.all(
    probeCellIds.map(async (cid) => ({ cid, res: await api("GET", `/api/cells/${cid}/evidence`) })),
  );
  for (const { cid, res } of evResponses) {
    if (res.error || res.status !== 200) continue;
    const evList = Array.isArray(res.json?.evidence) ? res.json.evidence : [];
    for (const ev of evList) {
      const siteId = String(ev?.site_id ?? "");
      const title = String(ev?.title ?? "");
      if (!cid.startsWith("C07-") && siteId.startsWith("c07_")) {
        problems.push(`도메인 오염: ${cid} evidence에 ${siteId} 혼입 (${title.slice(0, 50)})`);
        break;
      }
      if (cid === "C09-06" && /\b(?:ECB|PCB)\b/i.test(title) && !GENUINE_DILUTION_RE.test(title)) {
        problems.push(`도메인 오매칭: C09-06 evidence에 ECB/PCB 오탐 (${title.slice(0, 50)})`);
        break;
      }
      if (cid === "C09-07" && /\bblockade\b/i.test(title) && !GENUINE_AUDIT_BLOCK_RE.test(title)) {
        problems.push(`도메인 오매칭: C09-07 evidence에 blockade 오탐 (${title.slice(0, 50)})`);
        break;
      }
    }
  }
}

/** 1. snapshot: 100셀 + 40커넥터 + Wave 9 텔레메트리 + Wave 10/12 셀 진실·C10·도메인 정확성 & global_money_flow */
async function step1_snapshot(phase3Only = false, liveAllError = false) {
  const r = await api("GET", "/api/snapshot");
  if (r.error) return record(1, "GET /api/snapshot", "FAIL", r.ms, `연결 실패: ${r.error} — 서버가 실행 중인지 확인 (RUNBOOK §3)`);
  if (r.status !== 200) return record(1, "GET /api/snapshot", "FAIL", r.ms, `HTTP ${r.status}`);
  const j = r.json ?? {};
  const cells = Array.isArray(j.cells) ? j.cells : [];
  const ids = cells.map((c) => c.cell_id ?? c.id).filter(Boolean);
  const unique = new Set(ids);
  const cs = j.connectors_summary;
  const total = cs?.total;
  const problems = [];
  if (!phase3Only) {
    assertNoSecrets(j, r.text, "snapshot", problems);
  }
  if (j.ok !== true) problems.push(`ok=${JSON.stringify(j.ok)}`);
  if (cells.length !== 100) problems.push(`cells.length=${cells.length} (기대 100)`);
  if (unique.size !== ids.length) problems.push(`중복 cell_id ${ids.length - unique.size}건`);
  if (!cs || typeof cs !== "object" || Array.isArray(cs)) {
    problems.push("connectors_summary 객체 없음");
  } else {
    if (total !== 40) problems.push(`connectors_summary.total=${JSON.stringify(total)} (기대 40)`);
    for (const k of ["ok", "degraded", "waiting_key"]) {
      if (!Number.isInteger(cs[k]) || cs[k] < 0) {
        problems.push(`connectors_summary.${k}=${JSON.stringify(cs[k])} (기대 0 이상 정수)`);
      }
    }
    if (
      Number.isInteger(cs.ok) &&
      Number.isInteger(cs.degraded) &&
      Number.isInteger(cs.waiting_key) &&
      typeof total === "number" &&
      cs.ok + cs.degraded + cs.waiting_key !== total
    ) {
      problems.push(`connectors_summary 합계 불일치: ${cs.ok}+${cs.degraded}+${cs.waiting_key}!==${total}`);
    }
    if (cs.by_window !== undefined && cs.by_window !== null) {
      inspectByWindow(cs.by_window, "connectors_summary.by_window", problems);
    }
  }
  // C01-01..C10-10 전체 커버 확인
  const expected = new Set();
  for (let w = 1; w <= 10; w++) for (let c = 1; c <= 10; c++) expected.add(`C${String(w).padStart(2, "0")}-${String(c).padStart(2, "0")}`);
  const missing = [...expected].filter((id) => !unique.has(id));
  if (missing.length > 0) problems.push(`미커버 ${missing.length}셀 (예: ${missing.slice(0, 3).join(",")})`);

  const hasCellTruth = cells.some((c) => c && typeof c === "object" && "collection_status" in c);
  let truthCounts = null;
  if (!phase3Only || hasCellTruth) {
    truthCounts = inspectCellsTruth(cells, problems);
    lastSnapshotActualErrorCells = truthCounts.errorCount;
  }
  let gmfTag = "";
  let gmfCounts = null;
  if (!phase3Only || j.global_money_flow !== undefined) {
    gmfCounts = inspectGlobalMoneyFlow(j.global_money_flow, liveAllError, problems);
    if (gmfCounts) {
      gmfTag = `, gmf(${j.global_money_flow.market_direction}, V=${gmfCounts.vCnt}/E=${gmfCounts.eCnt})`;
    }
  }

  if (!phase3Only && truthCounts) {
    const actualErrorCellCount = truthCounts.errorCount;
    const summaryCellsErr = cs?.cells_error_count;
    const topCellsErr = j.cells_error_count;
    const hasSummaryCellsErr = summaryCellsErr !== undefined && summaryCellsErr !== null;
    const hasTopCellsErr = topCellsErr !== undefined && topCellsErr !== null;
    if (!hasSummaryCellsErr && !hasTopCellsErr) {
      problems.push("cells_error_count 없음 (connectors_summary.cells_error_count / snapshot.cells_error_count 필수)");
    } else {
      if (hasSummaryCellsErr && (!Number.isInteger(summaryCellsErr) || summaryCellsErr !== actualErrorCellCount)) {
        problems.push(`connectors_summary.cells_error_count=${JSON.stringify(summaryCellsErr)} !== actualErrorCellCount=${actualErrorCellCount}`);
      }
      if (hasTopCellsErr && (!Number.isInteger(topCellsErr) || topCellsErr !== actualErrorCellCount)) {
        problems.push(`snapshot.cells_error_count=${JSON.stringify(topCellsErr)} !== actualErrorCellCount=${actualErrorCellCount}`);
      }
    }
    if (gmfCounts && gmfCounts.eCnt !== actualErrorCellCount) {
      problems.push(`global_money_flow.error_cell_count=${gmfCounts.eCnt} !== actualErrorCellCount=${actualErrorCellCount}`);
    }
    if (liveAllError && actualErrorCellCount !== 100) {
      problems.push(`--live-all-error 모드 기대 actualErrorCellCount=100 (실제 ${actualErrorCellCount})`);
    }
    const isHealthyCollectedDb =
      !liveAllError &&
      Number(j.live_items_ingested) >= 1 &&
      cs?.error_count === 0 &&
      j.dart_fail_closed === false;
    if (isHealthyCollectedDb && truthCounts.c01ToC09Errors.length > 0) {
      const preview = truthCounts.c01ToC09Errors
        .slice(0, 5)
        .map((c) => `${c.cellId}:${c.reason}`)
        .join(",");
      problems.push(`정상 수집 DB에서 C01..C09 오탐 ERROR ${truthCounts.c01ToC09Errors.length}셀 발견 (${preview})`);
    }

    if (!liveAllError && (j.market_data_mode === "PUBLIC_KRX" || j.market_data_mode === "LIVE_TOSS")) {
      const cellById = new Map(cells.map((c) => [c?.cell_id ?? c?.id, c]));
      for (const cid of C10_QUOTE_CELL_IDS) {
        const c = cellById.get(cid);
        if (!c) continue;
        const srcs = Array.isArray(c.verified_sources) ? c.verified_sources : [];
        if (c.collection_status !== "VERIFIED_LIVE" || srcs.length < 1 || srcs.includes("c10_shadow_feed")) {
          problems.push(`${cid} 라이브 시세 전환 실패 (status=${JSON.stringify(c.collection_status)}, sources=${JSON.stringify(srcs)})`);
        }
      }
      for (const cid of C10_FLOW_CELL_IDS) {
        const c = cellById.get(cid);
        if (!c) continue;
        const srcs = Array.isArray(c.verified_sources) ? c.verified_sources : [];
        if (c.collection_status === "VERIFIED_LIVE") {
          if (srcs.length < 1 || srcs.includes("c10_shadow_feed")) {
            problems.push(`${cid} VERIFIED_LIVE 인데 verified_sources=${JSON.stringify(srcs)}`);
          }
        } else {
          const rCode = c.collection_reason_code ?? c.error_reason_code ?? null;
          const rKo = c.collection_reason_ko ?? c.collection_error ?? c.error_reason_ko ?? null;
          if (!C10_FLOW_ACTIONABLE_CODES.has(rCode) || typeof rKo !== "string" || !/[가-힣]/.test(rKo)) {
            problems.push(`${cid} 비정상 수급 오류 사유 (code=${JSON.stringify(rCode)}, ko=${JSON.stringify(rKo)})`);
          }
        }
      }
    }

    await verifyDomainAccuracy(j, problems);
  }

  if (problems.length > 0) record(1, "GET /api/snapshot", "FAIL", r.ms, problems.join(", "));
  else {
    const windowTag = cs?.by_window ? ", by_window C01..C10" : "";
    const cellTag = truthCounts ? `, cells V=${truthCounts.verifiedCount}/E=${truthCounts.errorCount}` : "";
    record(1, "GET /api/snapshot", "PASS", r.ms, `ok=true, 100셀(C01-01..C10-10, 중복 0), connectors ${cs.ok}+${cs.degraded}+${cs.waiting_key}=${total}${windowTag}${cellTag}${gmfTag}`);
  }
}

/** 2. WS cockpit:tick + replay trigger (semiconductor_surge) + Wave 12 DirtyCellDto collection_truth */
async function step2_tick(phase3Only = false) {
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
    if (!phase3Only) {
      const dirtyErrs = [];
      for (const [idx, d] of dirty.entries()) {
        if (!d || typeof d !== "object") {
          dirtyErrs.push(`dirty_cells[${idx}] 객체 아님`);
          continue;
        }
        const cid = d.cell_id ?? "?";
        if (d.collection_status !== "VERIFIED_LIVE" && d.collection_status !== "ERROR") {
          dirtyErrs.push(`${cid}.collection_status=${JSON.stringify(d.collection_status)}`);
          continue;
        }
        const reasonCode = d.collection_reason_code ?? d.error_reason_code ?? null;
        const reasonKo = d.collection_reason_ko ?? d.collection_error ?? d.error_reason_ko ?? null;
        if (d.collection_status === "ERROR") {
          if (typeof reasonCode !== "string" || !VALID_CELL_ERROR_REASON_CODES.has(reasonCode)) {
            dirtyErrs.push(`${cid}.collection_reason_code=${JSON.stringify(reasonCode)}`);
          }
          if (typeof reasonKo !== "string" || reasonKo.trim().length === 0 || !/[가-힣]/.test(reasonKo)) {
            dirtyErrs.push(`${cid}.collection_reason_ko=${JSON.stringify(reasonKo)}`);
          }
          if (!Array.isArray(d.verified_sources) || d.verified_sources.length !== 0) {
            dirtyErrs.push(`${cid}.verified_sources=${JSON.stringify(d.verified_sources)} (ERROR 시 [])`);
          }
        } else {
          if (reasonCode !== null) {
            dirtyErrs.push(`${cid} VERIFIED_LIVE 인데 reasonCode=${JSON.stringify(reasonCode)}`);
          }
          if (!Array.isArray(d.verified_sources) || d.verified_sources.length < 1 || d.verified_sources.includes("c10_shadow_feed")) {
            dirtyErrs.push(`${cid}.verified_sources=${JSON.stringify(d.verified_sources)}`);
          }
          if (typeof d.last_verified_at !== "string" || d.last_verified_at.trim().length === 0) {
            dirtyErrs.push(`${cid}.last_verified_at=${JSON.stringify(d.last_verified_at)}`);
          }
        }
      }
      if (dirtyErrs.length > 0) {
        record(2, "WS /ws + replay trigger", "FAIL", Math.round(performance.now() - started), `DirtyCellDto truth 위반 (${dirtyErrs.slice(0, 4).join(", ")})`);
        return;
      }
    }
    record(2, "WS /ws + replay trigger", "PASS", Math.round(performance.now() - started), `cockpit:tick 수신 (tick_seq=${tick.tick_seq ?? "?"}), dirty_cells=${dirty.length}개 (0<d<100 + collection_truth)`);
  } finally {
    try {
      ws.close();
    } catch {
      /* noop */
    }
  }
}

/** 3. picks: 1~2개 추천 (--live-all-error 시 0~2개) + 필수 필드 + KOSPI 블루칩 전용 */
async function step3_picks(liveAllError = false) {
  const r = await api("GET", "/api/picks");
  if (r.error || r.status !== 200) return record(3, "GET /api/picks", "FAIL", r.ms, `HTTP ${r.status} ${r.error ?? ""}`);
  const j = r.json ?? {};
  const picks = Array.isArray(j.picks) ? j.picks : Array.isArray(j) ? j : [];
  const minPicks = liveAllError ? 0 : 1;
  const maxPicks = 2;
  if (picks.length < minPicks || picks.length > maxPicks) {
    return record(3, "GET /api/picks", "FAIL", r.ms, `추천 ${picks.length}개 (기대 ${minPicks}~${maxPicks}개)`);
  }
  const required = ["trace_cells", "entry_price_guide", "take_profit_guide", "stop_loss_guide", "mine_cells_clear"];
  const problems = [];
  for (const [i, p] of picks.entries()) {
    for (const f of required) {
      if (!(f in p)) problems.push(`picks[${i}].${f} 없음`);
    }
    inspectBlueChipPick(p, `picks[${i}]`, problems);
  }
  if (problems.length > 0) record(3, "GET /api/picks", "FAIL", r.ms, problems.join(", "));
  else record(3, "GET /api/picks", "PASS", r.ms, `${picks.length}개 추천 (상한 <=2, KOSPI 우량주 전용), 필수 필드 5종 모두 존재`);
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

/** 7. health/connectors: 40개 + 필수 필드 + Wave 9 GET /api/health/summary */
async function step7_health(phase3Only = false) {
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

  const hs = await api("GET", "/api/health/summary");
  const isUnmountedPhase3Fallback =
    phase3Only &&
    (hs.status === 404 ||
      (hs.status === 200 && hs.json === null && /<html|<!doctype/i.test(hs.text.slice(0, 1000))));
  const totalMs = r.ms + (hs.ms ?? 0);

  if (isUnmountedPhase3Fallback) {
    if (problems.length > 0) return record(7, "GET /api/health/connectors", "FAIL", totalMs, problems.join(", "));
    return record(7, "GET /api/health/connectors", "PASS", totalMs, "40개 커넥터 필수 필드 충족 (--phase3 summary 미구현 스킵)");
  }

  let summaryDetail = "";
  if (hs.error) {
    problems.push(`GET /api/health/summary 연결 실패: ${hs.error}`);
  } else if (hs.status !== 200) {
    problems.push(`GET /api/health/summary HTTP ${hs.status}`);
  } else if (!hs.json || typeof hs.json !== "object" || Array.isArray(hs.json)) {
    problems.push("GET /api/health/summary JSON 객체 아님");
  } else {
    const raw = hs.json;
    if (typeof raw.ok === "boolean" && raw.ok !== true) {
      problems.push(`health/summary.ok=${JSON.stringify(raw.ok)}`);
    }
    const summaryObj =
      typeof raw.total === "number"
        ? raw
        : raw.summary && typeof raw.summary === "object" && !Array.isArray(raw.summary)
          ? raw.summary
          : raw.connectors_summary && typeof raw.connectors_summary === "object" && !Array.isArray(raw.connectors_summary)
            ? raw.connectors_summary
            : raw;
    if (summaryObj.total !== 40) {
      problems.push(`health/summary.total=${JSON.stringify(summaryObj.total)} (기대 40)`);
    }
    if (!Number.isInteger(summaryObj.error_count) || summaryObj.error_count < 0) {
      problems.push(`health/summary.error_count=${JSON.stringify(summaryObj.error_count)} (기대 >=0 정수)`);
    }
    if (!Number.isInteger(summaryObj.verified_live_ok) || summaryObj.verified_live_ok < 0) {
      problems.push(`health/summary.verified_live_ok=${JSON.stringify(summaryObj.verified_live_ok)} (기대 >=0 정수)`);
    }
    if (
      Number.isInteger(summaryObj.ok) &&
      Number.isInteger(summaryObj.degraded) &&
      Number.isInteger(summaryObj.waiting_key)
    ) {
      if (summaryObj.ok < 0 || summaryObj.degraded < 0 || summaryObj.waiting_key < 0) {
        problems.push(`health/summary 카운터 음수 (${summaryObj.ok}/${summaryObj.degraded}/${summaryObj.waiting_key})`);
      } else if (
        typeof summaryObj.total === "number" &&
        summaryObj.ok + summaryObj.degraded + summaryObj.waiting_key !== summaryObj.total
      ) {
        problems.push(`health/summary 합계 불일치: ${summaryObj.ok}+${summaryObj.degraded}+${summaryObj.waiting_key}!==${summaryObj.total}`);
      }
    }
    inspectByWindow(summaryObj.by_window, "health/summary.by_window", problems);
    if (!phase3Only) {
      const summaryCellsErr = summaryObj.cells_error_count ?? raw.cells_error_count;
      if (!Number.isInteger(summaryCellsErr) || summaryCellsErr < 0 || summaryCellsErr > 100) {
        problems.push(`health/summary.cells_error_count=${JSON.stringify(summaryCellsErr)} (기대 0..100 정수)`);
      } else if (lastSnapshotActualErrorCells !== null && summaryCellsErr !== lastSnapshotActualErrorCells) {
        // 백그라운드 수집 틱이 Step 1과 Step 7 사이에 상태를 갱신했는지 재조회로 확인한다.
        const fresh = await api("GET", "/api/snapshot");
        const fj = fresh.json ?? {};
        const freshCells = Array.isArray(fj.cells) ? fj.cells : [];
        const freshErr = freshCells.filter((c) => c?.collection_status === "ERROR").length;
        const freshSummaryErr = fj.connectors_summary?.cells_error_count ?? fj.cells_error_count;
        const freshGmfErr = fj.global_money_flow?.error_cell_count;
        if (fresh.error || fresh.status !== 200 || summaryCellsErr !== freshErr || (freshSummaryErr !== undefined && freshSummaryErr !== freshErr) || (freshGmfErr !== undefined && freshGmfErr !== freshErr)) {
          problems.push(`health/summary.cells_error_count=${summaryCellsErr} !== snapshot ERROR 셀(${freshErr})`);
        }
      }
    }
    const cellsErrTag = Number.isInteger(summaryObj.cells_error_count ?? raw.cells_error_count)
      ? `, cells_error_count=${summaryObj.cells_error_count ?? raw.cells_error_count}`
      : "";
    summaryDetail = `, summary(total=${summaryObj.total}, verified_live_ok=${summaryObj.verified_live_ok}, error_count=${summaryObj.error_count}${cellsErrTag}, by_window C01..C10)`;
  }

  if (problems.length > 0) record(7, "GET /api/health/connectors", "FAIL", totalMs, problems.join(", "));
  else record(7, "GET /api/health/connectors", "PASS", totalMs, `40개 커넥터 필수 필드 충족${summaryDetail}`);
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

// ---------------------------------------------------------------- Wave 4 확장 (단계 11~14)

/** 11. 정세(situation) 체크 + 시간별 이력 */
async function step11_situation() {
  const check = await api("POST", "/api/situation/check", {});
  if (check.error) return record(11, "situation check + hourly", "FAIL", check.ms, `연결 실패: ${check.error}`);
  if (check.status === 404) return record(11, "situation check + hourly", "FAIL", check.ms, "POST /api/situation/check 404 — 서버가 Wave 4 상황판 엔드포인트 미구현");
  if (check.status !== 200) return record(11, "situation check + hourly", "FAIL", check.ms, `HTTP ${check.status}`);
  const cj = check.json ?? {};
  if (cj.ok !== true) return record(11, "situation check + hourly", "FAIL", check.ms, `ok=${JSON.stringify(cj.ok)} (기대 true)`);
  const latest = cj.latest ?? cj.situation ?? null;
  if (!latest || typeof latest !== "object") {
    return record(11, "situation check + hourly", "FAIL", check.ms, "latest 객체 없음 (기대 latest.{regime, summary_ko, checked_at})");
  }
  const problems = [];
  if (typeof latest.regime !== "string" || latest.regime.length === 0) problems.push(`latest.regime=${JSON.stringify(latest.regime)}`);
  if (typeof latest.summary_ko !== "string" || latest.summary_ko.length === 0) problems.push(`latest.summary_ko=${JSON.stringify(latest.summary_ko)}`);
  if (typeof latest.checked_at !== "string" || latest.checked_at.length === 0) problems.push(`latest.checked_at=${JSON.stringify(latest.checked_at)}`);
  // 백엔드 직렬화(SCREAMING_SNAKE_CASE)와 UI 계약(PascalCase 표기)을 모두 수용한다.
  const knownRegimes = [
    "RISK_ON", "NEUTRAL", "CAUTION", "RISK_OFF",
    "RiskOn", "Neutral", "Caution", "RiskOff",
  ];
  if (typeof latest.regime === "string" && !knownRegimes.includes(latest.regime)) {
    problems.push(`latest.regime=${latest.regime} (기대 ${knownRegimes.join("/")})`);
  }
  const hourly = await api("GET", "/api/situation/hourly");
  if (hourly.error || hourly.status === 404) {
    problems.push(`GET /api/situation/hourly ${hourly.status === 404 ? "404" : `실패: ${hourly.error ?? hourly.status}`}`);
  } else if (hourly.status !== 200 || hourly.json?.ok !== true) {
    problems.push(`hourly: HTTP ${hourly.status}, ok=${JSON.stringify(hourly.json?.ok)}`);
  }
  if (problems.length > 0) return record(11, "situation check + hourly", "FAIL", check.ms + hourly.ms, problems.join(", "));
  record(
    11,
    "situation check + hourly",
    "PASS",
    check.ms + hourly.ms,
    `regime=${latest.regime}, summary_ko ${latest.summary_ko.length}자, checked_at=${latest.checked_at}${hourly.json ? ", hourly OK" : ""}`
  );
}

/** 12. 매수 보유종목 대응책(playbook) — 임시 HOLDING 등록 → 조회 → 삭제 원상복구 */
async function step12_playbooks() {
  const add = await api("POST", "/api/watchlist", { ticker: "005930", kind: "HOLDING", quantity: 10, avg_price: 70000 });
  if (add.error || add.status >= 400) {
    return record(12, "GET /api/holdings/playbooks", "FAIL", add.ms, `임시 HOLDING 등록 실패: HTTP ${add.status} ${add.error ?? ""}`);
  }
  const added = add.json ?? {};
  const id = added.id ?? added.holding?.id;

  // 원상복구는 finally에서 반드시 실행 (검증 결과와 무관하게 임시 HOLDING을 치운다)
  let cleaned = false;
  try {
    const r = await api("GET", "/api/holdings/playbooks");
    if (r.error) {
      return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, `연결 실패: ${r.error}`);
    }
    if (r.status === 404) {
      return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, "404 — 서버가 Wave 4 대응책 엔드포인트 미구현");
    }
    if (r.status !== 200) {
      return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, `HTTP ${r.status}`);
    }
    const j = r.json ?? {};
    const playbooks = Array.isArray(j.playbooks) ? j.playbooks : null;
    if (!playbooks) return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, "playbooks 배열 없음");
    const mine = playbooks.filter((p) => String(p.ticker ?? p.code ?? "") === "005930");
    if (mine.length === 0) {
      return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, `playbooks ${playbooks.length}건 중 005930 없음`);
    }
    const required = ["action", "urgency", "stop_loss_ref", "take_profit_1_ref"];
    const koMin = [["action_steps_ko", 1], ["invalidation_triggers_ko", 1]];
    const problems = [];
    for (const [i, p] of mine.entries()) {
      for (const f of required) {
        if (!(f in p) || p[f] === null || p[f] === undefined || p[f] === "") problems.push(`playbooks[${i}].${f} 없음`);
      }
      for (const [f, min] of koMin) {
        const arr = Array.isArray(p[f]) ? p[f] : null;
        if (!arr || arr.length < min) problems.push(`playbooks[${i}].${f} ${arr ? arr.length : "없음"}건 (기대 >=${min})`);
      }
      if (typeof p.read_only_notice_ko !== "string" || p.read_only_notice_ko.length === 0) {
        problems.push(`playbooks[${i}].read_only_notice_ko 없음`);
      }
    }
    if (problems.length > 0) return record(12, "GET /api/holdings/playbooks", "FAIL", r.ms, problems.join(", "));
    record(
      12,
      "GET /api/holdings/playbooks",
      "PASS",
      r.ms,
      `005930 대응책 ${mine.length}건: action=${mine[0].action}, urgency=${mine[0].urgency}, 손절/익절 참조·행동절차·무효트리거·읽기전용 안내 모두 충족`
    );
  } finally {
    // 원상복구: 임시 HOLDING 삭제 (등록 id → 실패 시 조회로 찾음)
    let delId = id;
    if (delId == null) {
      const list = await api("GET", "/api/watchlist");
      const holdings = Array.isArray(list.json?.holdings) ? list.json.holdings : [];
      delId = holdings.find((h) => (h.ticker ?? h.code) === "005930" && (h.kind ?? "") === "HOLDING")?.id ?? null;
    }
    if (delId != null) {
      const del = await api("DELETE", `/api/watchlist/${delId}`);
      cleaned = !del.error && del.status < 400;
    }
    if (!cleaned) {
      console.log("  ⚠ [12] 임시 HOLDING(005930) 삭제 실패 — 테스트 데이터 잔여. 수동 DELETE /api/watchlist/:id 필요");
    }
  }
}

/** 13. 셀 근거(evidence) API — C03-02 */
async function step13_cellEvidence() {
  const r = await api("GET", "/api/cells/C03-02/evidence");
  if (r.error) return record(13, "GET /api/cells/C03-02/evidence", "FAIL", r.ms, `연결 실패: ${r.error}`);
  if (r.status === 404) return record(13, "GET /api/cells/C03-02/evidence", "FAIL", r.ms, "404 — 서버가 Wave 4 셀 근거 엔드포인트 미구현");
  if (r.status !== 200) return record(13, "GET /api/cells/C03-02/evidence", "FAIL", r.ms, `HTTP ${r.status}`);
  const j = r.json ?? {};
  const problems = [];
  if (j.ok !== true) problems.push(`ok=${JSON.stringify(j.ok)}`);
  if (j.cell_id !== "C03-02") problems.push(`cell_id=${JSON.stringify(j.cell_id)} (기대 "C03-02")`);
  const evidence = Array.isArray(j.evidence) ? j.evidence : null;
  if (!evidence) {
    problems.push("evidence 배열 없음");
  } else {
    // 스키마: cockpit_engine::situation::EvidenceHeadline 계약 필드.
    const required = ["site_id", "title", "url", "route_tier", "quality_score", "polarity"];
    for (const [i, ev] of evidence.entries()) {
      for (const f of required) {
        if (!(f in ev)) {
          problems.push(`evidence[${i}].${f} 없음`);
          if (problems.length >= 4) break;
        }
      }
      if (String(ev?.site_id ?? "").startsWith("c07_")) {
        problems.push(`C03-02 evidence[${i}] 도메인 오염 (${ev.site_id})`);
      }
      if (problems.length >= 4) break;
    }
  }
  if (problems.length > 0) return record(13, "GET /api/cells/C03-02/evidence", "FAIL", r.ms, problems.join(", "));
  record(13, "GET /api/cells/C03-02/evidence", "PASS", r.ms, `ok=true, cell_id=C03-02, evidence ${evidence.length}건 스키마 충족`);
}

/** 14. 실데이터 유입·품질 계약 (snapshot 확장 필드) */
async function step14_qualityContract(liveAllError = false) {
  const r = await api("GET", "/api/snapshot");
  if (r.error || r.status !== 200) return record(14, "GET /api/snapshot (품질 계약)", "FAIL", r.ms, `HTTP ${r.status} ${r.error ?? ""}`);
  const j = r.json ?? {};
  const problems = [];
  const liveItems = Number(j.live_items_ingested);
  const hasQualitySummary = j.quality_summary !== undefined && j.quality_summary !== null;
  if (!(liveItems >= 1) && !hasQualitySummary) {
    problems.push(`live_items_ingested=${JSON.stringify(j.live_items_ingested)}, quality_summary=${j.quality_summary === undefined ? "없음" : typeof j.quality_summary} — 둘 중 하나는 필요`);
  }
  const picks = Array.isArray(j.picks) ? j.picks : [];
  if (picks.length > 2) {
    problems.push(`snapshot.picks.length=${picks.length} (기대 <=2)`);
  }
  if (picks.length === 0 && !liveAllError) {
    problems.push("picks[] 비어 있음 (품질 필드 검증 불가)");
  } else {
    for (const [i, p] of picks.entries()) {
      if (!("quality_score" in p)) problems.push(`picks[${i}].quality_score 없음`);
      if (!("quality_grade" in p)) problems.push(`picks[${i}].quality_grade 없음`);
      inspectBlueChipPick(p, `snapshot.picks[${i}]`, problems);
      if (problems.length >= 6) break;
    }
  }
  if (problems.length > 0) return record(14, "GET /api/snapshot (품질 계약)", "FAIL", r.ms, problems.join(", "));
  const gradeSummary = hasQualitySummary
    ? `quality_summary=${typeof j.quality_summary === "object" ? "객체" : String(j.quality_summary)}`
    : `live_items_ingested=${liveItems}`;
  record(14, "GET /api/snapshot (품질 계약)", "PASS", r.ms, `${gradeSummary}, picks ${picks.length}건 모두 quality_score/quality_grade 보유`);
}

// ---------------------------------------------------------------- Wave 6C 확장 (단계 15~16)

const JARVIS_FIELDS = [
  "regime",
  "world_headline_ko",
  "buy_directive_ko",
  "sell_directive_ko",
  "read_only_notice_ko",
];
const BRIEFING_NOTICE_KEYWORDS = [
  "토스 수동 주문",
  "직접 확인",
  "수동",
  "100% 읽기 전용",
  "읽기 전용",
];
const FLASH_CANDIDATE_FIELDS = ["ticker", "name_ko", "action", "reason_ko"];
const MARKET_DATA_MODES = ["LIVE_TOSS", "PUBLIC_KRX", "SHADOW"];

function requireNonEmptyString(value, label, problems) {
  if (typeof value !== "string" || value.trim().length === 0) {
    problems.push(`${label}=${JSON.stringify(value)}`);
  }
}

/** jarvis_briefing 객체 5필드. Wave 10 수동주문/레거시 100% 읽기 전용 안내문을 모두 수용한다. */
function inspectJarvisBriefing(briefing, label, problems) {
  if (!briefing || typeof briefing !== "object" || Array.isArray(briefing)) {
    problems.push(`${label} 객체 없음`);
    return;
  }
  for (const field of JARVIS_FIELDS) {
    requireNonEmptyString(briefing[field], `${label}.${field}`, problems);
  }
  if (
    typeof briefing.read_only_notice_ko === "string" &&
    briefing.read_only_notice_ko.trim().length > 0 &&
    !BRIEFING_NOTICE_KEYWORDS.some((kw) => briefing.read_only_notice_ko.includes(kw))
  ) {
    problems.push(`${label}.read_only_notice_ko=${JSON.stringify(briefing.read_only_notice_ko)} (기대 '토스 수동 주문' 또는 '읽기 전용' 안내)`);
  }
}

/** FlashStockSelection: 원소가 있으면 ticker/name_ko/action/reason_ko. 빈 배열은 통과. */
function inspectFlashCandidates(candidates, label, problems) {
  if (!Array.isArray(candidates)) {
    problems.push(`${label} 가 배열이 아님 (${candidates === undefined ? "없음" : typeof candidates})`);
    return;
  }
  for (const [i, candidate] of candidates.entries()) {
    if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) {
      problems.push(`${label}[${i}] 객체 아님`);
      continue;
    }
    for (const field of FLASH_CANDIDATE_FIELDS) {
      requireNonEmptyString(candidate[field], `${label}[${i}].${field}`, problems);
    }
    if (problems.length >= 8) break;
  }
}

/**
 * breaking_flashes[] 원소는 BreakingFlashVerdict 다.
 * flash_id/title/jarvis_verdict_ko 와 buy_candidates·sell_avoid_candidates 배열을 본다.
 * 두 선별 배열이 비어 있으면 통과하고, 원소가 있으면 FlashStockSelection 4필드를 요구한다.
 */
function inspectBreakingFlashes(flashes, label, problems) {
  if (!Array.isArray(flashes)) {
    problems.push(`${label} 가 배열이 아님 (${flashes === undefined ? "없음" : typeof flashes})`);
    return;
  }
  for (const [i, item] of flashes.entries()) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      problems.push(`${label}[${i}] 객체 아님`);
      continue;
    }
    const itemLabel = `${label}[${i}]`;
    requireNonEmptyString(item.flash_id, `${itemLabel}.flash_id`, problems);
    requireNonEmptyString(item.title, `${itemLabel}.title`, problems);
    requireNonEmptyString(item.jarvis_verdict_ko, `${itemLabel}.jarvis_verdict_ko`, problems);
    inspectFlashCandidates(item.buy_candidates, `${itemLabel}.buy_candidates`, problems);
    inspectFlashCandidates(item.sell_avoid_candidates, `${itemLabel}.sell_avoid_candidates`, problems);
    if (problems.length >= 8) break;
  }
}

/** 15. JARVIS 전술 브리핑 + 속보 매수·매도 선별 계약 (읽기 전용) */
async function step15_jarvisBreaking() {
  const name = "JARVIS 브리핑 & 속보 선별";
  const snap = await api("GET", "/api/snapshot");
  if (snap.error) return record(15, name, "FAIL", snap.ms, `snapshot 연결 실패: ${snap.error}`);
  if (snap.status !== 200) return record(15, name, "FAIL", snap.ms, `snapshot HTTP ${snap.status}`);
  const problems = [];
  const snapshot = snap.json ?? {};
  inspectJarvisBriefing(snapshot.jarvis_briefing, "snapshot.jarvis_briefing", problems);
  inspectBreakingFlashes(snapshot.breaking_flashes, "snapshot.breaking_flashes", problems);
  const snapFlashes = Array.isArray(snapshot.breaking_flashes) ? snapshot.breaking_flashes.length : null;

  const breaking = await api("GET", "/api/breaking");
  let breakFlashes = null;
  if (breaking.error) {
    problems.push(`GET /api/breaking 연결 실패: ${breaking.error}`);
  } else if (breaking.status === 404) {
    problems.push("GET /api/breaking 404 — JARVIS 속보 엔드포인트 미구현");
  } else if (breaking.status !== 200) {
    problems.push(`GET /api/breaking HTTP ${breaking.status}`);
  } else {
    const body = breaking.json ?? {};
    if (body.ok !== true) problems.push(`breaking.ok=${JSON.stringify(body.ok)} (기대 true)`);
    inspectJarvisBriefing(body.jarvis_briefing, "breaking.jarvis_briefing", problems);
    inspectBreakingFlashes(body.breaking_flashes, "breaking.breaking_flashes", problems);
    if (Array.isArray(body.breaking_flashes)) breakFlashes = body.breaking_flashes.length;
  }

  const ms = snap.ms + (breaking.ms ?? 0);
  if (problems.length > 0) return record(15, name, "FAIL", ms, problems.join(", "));
  const regime = snapshot.jarvis_briefing?.regime;
  record(
    15,
    name,
    "PASS",
    ms,
    `regime=${regime}, snapshot 속보 ${snapFlashes}건, /api/breaking 속보 ${breakFlashes}건, 후보 4필드·읽기전용 안내 충족`
  );
}

/** 16. 시세 모드 + 100셀 w_pin + C03-02 핀이 스냅샷에 남고 1.0 으로 원복 */
async function step16_marketModeAndPin() {
  const name = "KRX 모드 & w_pin 정합성";
  const started = performance.now();
  const problems = [];
  const first = await api("GET", "/api/snapshot");
  if (first.error || first.status !== 200) {
    return record(16, name, "FAIL", first.ms, `snapshot HTTP ${first.status} ${first.error ?? ""}`);
  }
  const snapshot = first.json ?? {};
  const mode = snapshot.market_data_mode;
  if (!MARKET_DATA_MODES.includes(mode)) {
    problems.push(`market_data_mode=${JSON.stringify(mode)} (기대 ${MARKET_DATA_MODES.join("/")})`);
  }
  const cells = Array.isArray(snapshot.cells) ? snapshot.cells : [];
  if (cells.length !== 100) problems.push(`cells.length=${cells.length} (기대 100)`);
  const badPins = [];
  for (const cell of cells) {
    const weight = cell?.w_pin;
    if (typeof weight !== "number" || !Number.isFinite(weight)) {
      if (badPins.length < 3) badPins.push(`${cell?.cell_id ?? cell?.id ?? "?"}=${JSON.stringify(weight)}`);
      else if (badPins.length === 3) badPins.push("…");
    }
  }
  if (badPins.length > 0) {
    const finiteCount = cells.filter((cell) => typeof cell?.w_pin === "number" && Number.isFinite(cell.w_pin)).length;
    problems.push(`유한한 숫자 w_pin ${finiteCount}/${cells.length} (예: ${badPins.filter((item) => item !== "…").join(", ")}${badPins.includes("…") ? " …" : ""})`);
  }

  const pin = await api("POST", "/api/pin", { cell_id: "C03-02", weight: 2.0 });
  const pinned = !pin.error && pin.status === 200 && pin.json?.ok === true && Number(pin.json?.w_pin) === 2.0;
  if (!pinned) {
    problems.push(`POST /api/pin 2.0 실패: HTTP ${pin.status} ${pin.error ?? ""} ok=${JSON.stringify(pin.json?.ok)} w_pin=${JSON.stringify(pin.json?.w_pin)}`);
  } else {
    const again = await api("GET", "/api/snapshot");
    if (again.error || again.status !== 200) {
      problems.push(`핀 후 재조회 실패: HTTP ${again.status} ${again.error ?? ""}`);
    } else {
      const againCells = Array.isArray(again.json?.cells) ? again.json.cells : [];
      const cell = againCells.find((item) => (item.cell_id ?? item.id) === "C03-02");
      if (!cell) problems.push("재조회 cells 에 C03-02 없음");
      else if (Number(cell.w_pin) !== 2.0) problems.push(`재조회 C03-02.w_pin=${JSON.stringify(cell.w_pin)} (기대 2.0)`);
    }
  }

  if (pinned) {
    const restore = await api("POST", "/api/pin", { cell_id: "C03-02", weight: 1.0 });
    const restored = !restore.error && restore.status === 200 && restore.json?.ok === true && Number(restore.json?.w_pin) === 1.0;
    if (!restored) {
      problems.push(`w_pin 1.0 원복 실패: HTTP ${restore.status} ${restore.error ?? ""} w_pin=${JSON.stringify(restore.json?.w_pin)}`);
    } else {
      const back = await api("GET", "/api/snapshot");
      if (back.error || back.status !== 200) {
        problems.push(`원복 후 재조회 실패: HTTP ${back.status} ${back.error ?? ""}`);
      } else {
        const backCells = Array.isArray(back.json?.cells) ? back.json.cells : [];
        const cell = backCells.find((item) => (item.cell_id ?? item.id) === "C03-02");
        if (!cell || Number(cell.w_pin) !== 1.0) {
          problems.push(`원복 후 C03-02.w_pin=${JSON.stringify(cell?.w_pin)} (기대 1.0)`);
        }
      }
    }
  }

  const ms = Math.round(performance.now() - started);
  if (problems.length > 0) return record(16, name, "FAIL", ms, problems.join(", "));
  record(16, name, "PASS", ms, `market_data_mode=${mode}, 100셀 w_pin 유한, C03-02 pin 2.0 스냅샷 보존 후 1.0 원복`);
}

// ---------------------------------------------------------------- Wave 8 확장 (단계 17~18)

const SECTOR_IDS = new Set(["C01", "C02", "C03", "C04", "C05", "C06", "C07", "C08", "C09"]);
const SHIELD_TIERS = ["PRIME_VALUE_VOLUME", "SECTOR_LEADER", "WAIT_PULLBACK", "MINE_BLOCKED"];
const WINDOW_NOTICE_KO = "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.";

function inspectLeadPicksCap(leadPicks, where, problems) {
  if (leadPicks === undefined || leadPicks === null) return;
  if (!Array.isArray(leadPicks)) {
    problems.push(`${where} 배열 아님`);
    return;
  }
  if (leadPicks.length > 2) {
    problems.push(`${where}.length=${leadPicks.length} (기대 <=2)`);
  }
  for (const [i, pick] of leadPicks.entries()) {
    inspectBlueChipPick(pick, `${where}[${i}]`, problems);
    if (problems.length >= 12) break;
  }
}

function inspectSectorDeskShape(desk, label, problems) {
  if (!desk || typeof desk !== "object" || Array.isArray(desk)) {
    problems.push(`${label} 객체 없음`);
    return;
  }
  if (!SECTOR_IDS.has(desk.top_sector_id)) {
    problems.push(`${label}.top_sector_id=${JSON.stringify(desk.top_sector_id)} (기대 C01..C09)`);
  }
  const sectors = Array.isArray(desk.sectors) ? desk.sectors : null;
  if (!sectors || sectors.length !== 9) {
    problems.push(`${label}.sectors.length=${sectors ? sectors.length : "없음"} (기대 9)`);
  } else {
    for (const [i, sec] of sectors.entries()) {
      inspectLeadPicksCap(sec?.lead_picks, `${label}.sectors[${i}].lead_picks`, problems);
    }
  }
  if (typeof desk.read_only_notice_ko !== "string" || desk.read_only_notice_ko.trim().length === 0) {
    problems.push(`${label}.read_only_notice_ko 없음`);
  }
  if (desk.prime_value_volume_picks !== undefined && desk.prime_value_volume_picks !== null) {
    inspectLeadPicksCap(desk.prime_value_volume_picks, `${label}.prime_value_volume_picks`, problems);
  }
  inspectLeadPicksCap(desk.lead_picks, `${label}.lead_picks`, problems);
}

/** downside_shield 가 있는 종목만 손실 상한·손익비·가격 순서·하이라이트를 본다. */
function inspectDownsideShields(stocks, label, problems) {
  if (!Array.isArray(stocks)) {
    problems.push(`${label} 가 배열이 아님`);
    return;
  }
  for (const [i, stock] of stocks.entries()) {
    if (!stock || typeof stock !== "object" || stock.downside_shield == null) continue;
    const shield = stock.downside_shield;
    const where = `${label}[${i}]`;
    if (typeof shield !== "object" || Array.isArray(shield)) {
      problems.push(`${where}.downside_shield 객체 아님`);
      continue;
    }
    const maxLoss = Number(shield.max_loss_pct);
    if (!(maxLoss > 0 && maxLoss <= 3.0001)) {
      problems.push(`${where}.max_loss_pct=${JSON.stringify(shield.max_loss_pct)}`);
    }
    const reward = Number(shield.risk_reward_ratio);
    if (!(reward >= 1.799)) {
      problems.push(`${where}.risk_reward_ratio=${JSON.stringify(shield.risk_reward_ratio)}`);
    }
    const stop = Number(shield.stop_loss_price_krw);
    const entry = Number(shield.safe_entry_price_krw);
    const target = Number(shield.target_price_krw);
    if (!(stop < entry && entry < target)) {
      problems.push(`${where} stop=${stop} entry=${entry} target=${target}`);
    }
    if (!SHIELD_TIERS.includes(stock.highlight_tier)) {
      problems.push(`${where}.highlight_tier=${JSON.stringify(stock.highlight_tier)}`);
    }
    if (problems.length >= 12) break;
  }
}

function inspectSectorDeskStocks(desk, label, problems) {
  inspectDownsideShields(desk?.active_sector_stocks, `${label}.active_sector_stocks`, problems);
  inspectDownsideShields(desk?.prime_value_volume_picks, `${label}.prime_value_volume_picks`, problems);
  if (!Array.isArray(desk?.prime_value_volume_picks)) {
    problems.push(`${label}.prime_value_volume_picks 배열 아님`);
  } else {
    inspectLeadPicksCap(desk.prime_value_volume_picks, `${label}.prime_value_volume_picks`, problems);
  }
  if (Array.isArray(desk?.active_sector_stocks)) {
    for (const [i, stock] of desk.active_sector_stocks.entries()) {
      inspectBlueChipPick(stock, `${label}.active_sector_stocks[${i}]`, problems);
      if (problems.length >= 12) break;
    }
  }
  inspectLeadPicksCap(desk?.lead_picks, `${label}.lead_picks`, problems);
}

/** 17. snapshot.sector_desk + /api/sector-desk + C03 전환 + INVALID 거부 + 블루칩 <=2 캡 */
async function step17_promisingSectorDesk() {
  const name = "섹터 데스크 & 하방 실드";
  const started = performance.now();
  const problems = [];

  const snap = await api("GET", "/api/snapshot");
  if (snap.error || snap.status !== 200) {
    problems.push(`snapshot HTTP ${snap.status} ${snap.error ?? ""}`);
  } else {
    inspectSectorDeskShape(snap.json?.sector_desk, "snapshot.sector_desk", problems);
  }

  const desk = await api("GET", "/api/sector-desk");
  if (desk.error) {
    problems.push(`GET /api/sector-desk 연결 실패: ${desk.error}`);
  } else if (desk.status !== 200) {
    problems.push(`GET /api/sector-desk HTTP ${desk.status}`);
  } else {
    const body = desk.json ?? {};
    if (body.ok !== true) problems.push(`sector-desk.ok=${JSON.stringify(body.ok)}`);
    inspectSectorDeskShape(body, "sector-desk", problems);
    inspectSectorDeskStocks(body, "sector-desk", problems);
  }

  const c03 = await api("GET", "/api/sector-desk?sector=C03");
  if (c03.error) {
    problems.push(`sector=C03 연결 실패: ${c03.error}`);
  } else if (c03.status !== 200) {
    problems.push(`sector=C03 HTTP ${c03.status}`);
  } else {
    const body = c03.json ?? {};
    if (body.ok !== true) problems.push(`C03.ok=${JSON.stringify(body.ok)}`);
    inspectSectorDeskShape(body, "C03", problems);
    if (body.active_sector_id !== "C03") {
      problems.push(`C03.active_sector_id=${JSON.stringify(body.active_sector_id)} (기대 "C03")`);
    }
    const stocks = Array.isArray(body.active_sector_stocks) ? body.active_sector_stocks : null;
    if (!stocks || stocks.length < 1) {
      problems.push(`C03.active_sector_stocks.length=${stocks ? stocks.length : "없음"} (기대 >=1)`);
    }
    inspectSectorDeskStocks(body, "C03", problems);
  }

  const invalid = await api("GET", "/api/sector-desk?sector=INVALID");
  if (invalid.error) {
    problems.push(`sector=INVALID 연결 실패: ${invalid.error}`);
  } else if (invalid.status !== 400 || invalid.json?.error !== "invalid_sector") {
    problems.push(`sector=INVALID HTTP ${invalid.status}, error=${JSON.stringify(invalid.json?.error)} (기대 400 invalid_sector)`);
  }

  const ms = Math.round(performance.now() - started);
  if (problems.length > 0) return record(17, name, "FAIL", ms, problems.join(", "));
  const top = snap.json?.sector_desk?.top_sector_id;
  const activeCount = Array.isArray(c03.json?.active_sector_stocks) ? c03.json.active_sector_stocks.length : 0;
  const primeCount = Array.isArray(desk.json?.prime_value_volume_picks) ? desk.json.prime_value_volume_picks.length : 0;
  record(17, name, "PASS", ms, `top_sector_id=${top}, sectors 9, prime=${primeCount}<=2, C03 종목 ${activeCount}개(KOSPI 전용), INVALID 400, 하방 실드 상한 충족`);
}

let manualOrderSeq = 0;

/** 사람 확인 수동 주문 본문. 호출마다 client_order_id 가 달라진다. */
function manualOrderPayload(overrides = {}) {
  manualOrderSeq += 1;
  const payload = {
    symbol: "005930",
    side: "BUY",
    order_type: "LIMIT",
    quantity: "1",
    price: "55800",
    user_confirmed: true,
    confirmed_at_ms: Date.now(),
    client_order_id: `e2e18${manualOrderSeq}${Date.now().toString(36)}`.slice(0, 36),
    downside_acknowledged: true,
    session_acknowledged: true,
  };
  return { ...payload, ...overrides };
}

function expectGate(response, status, error, label, problems) {
  if (response.error) {
    problems.push(`${label} 연결 실패: ${response.error}`);
    return;
  }
  if (response.status !== status || response.json?.error !== error) {
    problems.push(`${label} HTTP ${response.status}, error=${JSON.stringify(response.json?.error)} (기대 ${status} ${error})`);
  }
}

function snapshotEnvFiles() {
  return [".env", path.join("data", ".env")].map((rel) => {
    const abs = path.resolve(process.cwd(), rel);
    if (!fs.existsSync(abs)) return { rel, exists: false, buf: null };
    return { rel, exists: true, buf: fs.readFileSync(abs) };
  });
}

function inspectAccountSummaryShape(acct, res, enabled, label, problems) {
  if (res.error || res.status !== 200) {
    problems.push(`${label} HTTP ${res.status} ${res.error ?? ""}`);
    return { reason: null, connected: null, valid: false };
  }
  if (!String(res.cacheControl ?? "").toLowerCase().includes("no-store")) {
    problems.push(`${label} Cache-Control=${JSON.stringify(res.cacheControl)} (기대 no-store)`);
  }
  if (!acct || typeof acct !== "object" || Array.isArray(acct)) {
    problems.push(`${label} JSON 객체 아님`);
    return { reason: null, connected: null, valid: false };
  }
  const reason = acct.unavailable_reason_code ?? acct.connection_error_code ?? acct.error_code ?? null;
  if (!Array.isArray(acct.positions)) {
    problems.push(`${label}.positions 배열 아님`);
  }
  let connected = null;
  if (typeof acct.connected !== "boolean") {
    problems.push(`${label}.connected=${JSON.stringify(acct.connected)} (기대 boolean)`);
  } else {
    connected = acct.connected;
    if (enabled === false && acct.connected !== false) {
      problems.push(`${label}.connected=${JSON.stringify(acct.connected)} (enabled=false 시 false 기대)`);
    }
    if (acct.connected === false && (typeof acct.error_message !== "string" || acct.error_message.trim().length === 0)) {
      problems.push(`${label}.error_message=${JSON.stringify(acct.error_message)}`);
    }
    if (acct.connected === true && acct.account_masked !== null && acct.account_masked !== undefined) {
      if (typeof acct.account_masked !== "string" || /\d{5,}/.test(acct.account_masked)) {
        problems.push(`${label}.account_masked=${JSON.stringify(acct.account_masked)} (마스킹 규칙 위반)`);
      }
    }
  }
  if (typeof acct.keys_configured !== "boolean") {
    problems.push(`${label}.keys_configured=${JSON.stringify(acct.keys_configured)} (기대 boolean)`);
  }
  if (reason !== null && (typeof reason !== "string" || reason.trim().length === 0)) {
    problems.push(`${label} reason code=${JSON.stringify(reason)}`);
  }
  assertNoSecrets(acct, res.text, label, problems);
  return { reason, connected, valid: true };
}

/**
 * 18. 수동 주문 게이트 + Wave 10/11/12 계좌 요약(keys_configured & ?refresh=1) · 자동 탐색 · IP 허용 & .env 보존 검증.
 * 정렬된 유효 주문과 buying-power 조회는 enabled===false 일 때만 보낸다.
 * enabled===true 이면 실계좌로 나가지 않게 그 두 요청을 건너뛴다.
 */
async function step18_manualOrderGates() {
  const name = "Toss 수동주문 5중 게이트 & 계좌";
  const started = performance.now();
  const problems = [];
  const envBefore = snapshotEnvFiles();

  const ready = await api("GET", "/api/toss/order-readiness?symbol=005930");
  if (ready.error || ready.status !== 200) {
    return record(18, name, "FAIL", ready.ms, `order-readiness HTTP ${ready.status} ${ready.error ?? ""} — 실주문 미전송`);
  }
  const readiness = ready.json ?? {};
  assertNoSecrets(readiness, ready.text, "order-readiness", problems);
  if (readiness.ok !== true) problems.push(`ok=${JSON.stringify(readiness.ok)}`);
  if (readiness.manual_only !== true) problems.push(`manual_only=${JSON.stringify(readiness.manual_only)}`);
  const enabledKnown = typeof readiness.enabled === "boolean";
  if (!enabledKnown) problems.push(`enabled=${JSON.stringify(readiness.enabled)} (기대 boolean)`);
  if (typeof readiness.keys_configured !== "boolean") {
    problems.push(`order-readiness.keys_configured=${JSON.stringify(readiness.keys_configured)} (기대 boolean)`);
  }
  if (readiness.window_notice_ko !== WINDOW_NOTICE_KO) {
    problems.push(`window_notice_ko=${JSON.stringify(readiness.window_notice_ko)}`);
  }
  if (typeof readiness.market_phase !== "string" || readiness.market_phase.trim().length === 0) {
    problems.push(`market_phase=${JSON.stringify(readiness.market_phase)}`);
  }
  if (typeof readiness.regular_session_open !== "boolean") {
    problems.push(`regular_session_open=${JSON.stringify(readiness.regular_session_open)} (기대 boolean)`);
  }
  if (typeof readiness.manual_hint_ko !== "string") {
    problems.push(`manual_hint_ko=${JSON.stringify(readiness.manual_hint_ko)} (기대 string)`);
  } else if (readiness.regular_session_open === false && readiness.manual_hint_ko.trim().length === 0) {
    problems.push("regular_session_open=false 인데 manual_hint_ko 비어 있음");
  }
  const enabled = enabledKnown ? readiness.enabled : null;

  const unconfirmed = await api("POST", "/api/toss/manual-orders", manualOrderPayload({ user_confirmed: false }));
  expectGate(unconfirmed, 403, "manual_confirmation_required", "미확인", problems);
  assertNoSecrets(unconfirmed.json, unconfirmed.text, "manual-orders(미확인)", problems);

  const stale = await api("POST", "/api/toss/manual-orders", manualOrderPayload({ confirmed_at_ms: Date.now() - 120_000 }));
  expectGate(stale, 400, "stale_confirmation", "만료확인", problems);
  assertNoSecrets(stale.json, stale.text, "manual-orders(만료)", problems);

  const misaligned = await api("POST", "/api/toss/manual-orders", manualOrderPayload({
    price: "55813",
    user_confirmed: true,
    confirmed_at_ms: Date.now(),
  }));
  expectGate(misaligned, 422, "tick_misaligned", "호가이탈", problems);
  assertNoSecrets(misaligned.json, misaligned.text, "manual-orders(호가)", problems);

  const acctRes = await api("GET", "/api/v1/account/summary");
  await new Promise((r) => setTimeout(r, 35));
  const acctRefreshRes = await api("GET", "/api/v1/account/summary?refresh=1");

  const acctInfo = inspectAccountSummaryShape(acctRes.json, acctRes, enabled, "account/summary", problems);
  const acctRefreshInfo = inspectAccountSummaryShape(
    acctRefreshRes.json,
    acctRefreshRes,
    enabled,
    "account/summary?refresh=1",
    problems,
  );
  const acctReason = acctRefreshInfo.valid ? acctRefreshInfo.reason : acctInfo.reason;
  const acctConnected = acctRefreshInfo.valid ? acctRefreshInfo.connected : acctInfo.connected;

  if (
    typeof readiness.keys_configured === "boolean" &&
    typeof acctRes.json?.keys_configured === "boolean" &&
    typeof acctRefreshRes.json?.keys_configured === "boolean"
  ) {
    if (
      readiness.keys_configured !== acctRes.json.keys_configured ||
      acctRes.json.keys_configured !== acctRefreshRes.json.keys_configured
    ) {
      problems.push(
        `keys_configured 불일치 (readiness=${readiness.keys_configured}, summary=${acctRes.json.keys_configured}, refresh=${acctRefreshRes.json.keys_configured})`,
      );
    }
    const t1 = Date.parse(String(acctRes.json?.as_of ?? ""));
    const t2 = Date.parse(String(acctRefreshRes.json?.as_of ?? ""));
    if (!Number.isFinite(t1) || !Number.isFinite(t2)) {
      problems.push(`account/summary as_of 파싱 실패 (${JSON.stringify(acctRes.json?.as_of)} -> ${JSON.stringify(acctRefreshRes.json?.as_of)})`);
    } else if (readiness.keys_configured === true) {
      if (t2 <= t1) {
        problems.push(`?refresh=1 캐시 우회 미동작 (t1=${acctRes.json.as_of}, t2=${acctRefreshRes.json.as_of})`);
      }
      if (readiness.has_trading_scope !== true) {
        problems.push(`keys_configured=true 인데 has_trading_scope=${JSON.stringify(readiness.has_trading_scope)}`);
      }
      if (readiness.error_code === "toss_keys_missing" || acctReason === "toss_keys_missing") {
        problems.push(`keys_configured=true 인데 toss_keys_missing 반환`);
      }
    } else {
      if (readiness.enabled !== false) {
        problems.push(`keys_configured=false 인데 readiness.enabled=${JSON.stringify(readiness.enabled)}`);
      }
      if (acctRefreshRes.json.connected !== false) {
        problems.push(`keys_configured=false 인데 refresh connected=${JSON.stringify(acctRefreshRes.json.connected)}`);
      }
      if (t2 < t1) {
        problems.push(`?refresh=1 as_of 역전 (t1=${acctRes.json.as_of}, t2=${acctRefreshRes.json.as_of})`);
      }
    }
  }

  const readyReason = String(
    readiness.unavailable_reason_code ??
      readiness.connection_error_code ??
      readiness.error_code ??
      readiness.reason ??
      "",
  );
  let tail = "";
  if (enabled === true) {
    tail = "enabled=true safety skip";
  } else if (enabled === false) {
    const aligned = await api("POST", "/api/toss/manual-orders", manualOrderPayload({
      price: "55800",
      quantity: "1",
      downside_acknowledged: true,
      user_confirmed: true,
      confirmed_at_ms: Date.now(),
    }));
    const power = await api("GET", "/api/toss/buying-power");
    assertNoSecrets(aligned.json, aligned.text, "manual-orders(정렬)", problems);
    assertNoSecrets(power.json, power.text, "buying-power", problems);

    if (readyReason === "toss_ip_not_allowed" || readyReason.includes("toss_ip_not_allowed")) {
      expectGate(aligned, 403, "toss_ip_not_allowed", "IP차단정렬주문", problems);
      expectGate(power, 403, "toss_ip_not_allowed", "IP차단buying-power", problems);
      if (acctConnected !== false || (acctReason !== "toss_ip_not_allowed" && acctRefreshRes.json?.error !== "toss_ip_not_allowed")) {
        problems.push(`IP 차단 시 account/summary 상태 불일치 (connected=${acctConnected}, reason=${JSON.stringify(acctReason)})`);
      }
      tail = "enabled=false(toss_ip_not_allowed), 정렬주문 403, buying-power 403";
    } else if (acctReason === "toss_ip_not_allowed" && readiness.has_trading_scope === true) {
      const okAligned = (aligned.status === 403 && aligned.json?.error === "toss_ip_not_allowed") ||
        (aligned.status === 503 && aligned.json?.error === "toss_keys_missing");
      const okPower = (power.status === 403 && power.json?.error === "toss_ip_not_allowed") ||
        (power.status === 503 && power.json?.error === "toss_keys_missing");
      if (!okAligned) problems.push(`정렬주문 HTTP ${aligned.status}, error=${JSON.stringify(aligned.json?.error)} (기대 403 toss_ip_not_allowed 또는 503 toss_keys_missing)`);
      if (!okPower) problems.push(`buying-power HTTP ${power.status}, error=${JSON.stringify(power.json?.error)} (기대 403 toss_ip_not_allowed 또는 503 toss_keys_missing)`);
      tail = `enabled=false(acct=${acctReason}), 정렬주문 ${aligned.status}, buying-power ${power.status}`;
    } else {
      expectGate(aligned, 503, "toss_keys_missing", "키없음", problems);
      expectGate(power, 503, "toss_keys_missing", "buying-power", problems);
      tail = "enabled=false, 정렬주문 503, buying-power 503";
    }
  } else {
    problems.push("enabled 불명 — 정렬 주문과 buying-power 미전송");
    tail = "enabled 불명 safety skip";
  }

  // POST /api/v1/toss/credentials: 빈 값 + account_seq=0/"0"/-1 은 400, account_seq 생략 dry_run 은 non-400
  const invalidCases = [
    { label: "빈값", body: { client_id: "", client_secret: "", account_seq: "" }, literals: [] },
    { label: "account_seq=0", body: { client_id: "probe-cid-not-saved", client_secret: "probe-sec-not-saved", account_seq: 0 }, literals: ["probe-sec-not-saved"] },
    { label: 'account_seq="0"', body: { client_id: "probe-cid-not-saved", client_secret: "probe-sec-not-saved", account_seq: "0" }, literals: ["probe-sec-not-saved"] },
    { label: "account_seq=-1", body: { client_id: "probe-cid-not-saved", client_secret: "probe-sec-not-saved", account_seq: -1 }, literals: ["probe-sec-not-saved"] },
  ];
  for (const tc of invalidCases) {
    const credRes = await api("POST", "/api/v1/toss/credentials", tc.body);
    if (credRes.error) {
      problems.push(`toss/credentials(${tc.label}) 연결 실패: ${credRes.error}`);
    } else if (credRes.status !== 400) {
      problems.push(`toss/credentials(${tc.label}) HTTP ${credRes.status} (기대 400)`);
    } else if (!credRes.json || typeof credRes.json !== "object" || Array.isArray(credRes.json)) {
      problems.push(`toss/credentials(${tc.label}) JSON 객체 아님`);
    } else {
      assertNoSecrets(credRes.json, credRes.text, `toss/credentials(${tc.label})`, problems, tc.literals);
    }
  }

  const dryRes = await api("POST", "/api/v1/toss/credentials", {
    client_id: "probe-cid-dry",
    client_secret: "probe-sec-dry",
    dry_run: true,
  });
  if (dryRes.error) {
    problems.push(`toss/credentials(dry_run) 연결 실패: ${dryRes.error}`);
  } else {
    const dryJson = dryRes.json;
    const dryErr = dryJson?.error;
    if (dryRes.status === 400 && (dryErr === "invalid_credentials" || dryErr === "invalid_account_seq")) {
      problems.push(`toss/credentials(dry_run) omitted account_seq 가 400 ${dryErr} 로 거부됨`);
    } else if (![200, 401, 403, 502, 503, 504].includes(dryRes.status)) {
      problems.push(`toss/credentials(dry_run) 예상 외 HTTP ${dryRes.status}`);
    }
    if (!dryJson || typeof dryJson !== "object" || Array.isArray(dryJson)) {
      problems.push("toss/credentials(dry_run) JSON 객체 아님");
    } else {
      if (dryJson.connected === true) {
        problems.push("toss/credentials(dry_run) 가짜 키로 connected=true 반환");
      }
      if ((dryErr === "toss_auth_failed" || dryErr === "toss_ip_not_allowed") && dryJson.ok !== false) {
        problems.push(`toss/credentials(dry_run) ${dryErr} 인데 ok=${JSON.stringify(dryJson.ok)} (기대 false)`);
      }
      if (typeof dryJson.keys_configured !== "boolean") {
        problems.push(`toss/credentials(dry_run).keys_configured=${JSON.stringify(dryJson.keys_configured)} (기대 boolean)`);
      }
      if (dryJson.summary && typeof dryJson.summary === "object" && !Array.isArray(dryJson.summary)) {
        if (typeof dryJson.summary.keys_configured !== "boolean") {
          problems.push(`toss/credentials(dry_run).summary.keys_configured=${JSON.stringify(dryJson.summary.keys_configured)} (기대 boolean)`);
        }
      }
      assertNoSecrets(dryJson, dryRes.text, "toss/credentials(dry_run)", problems, ["probe-sec-dry"]);
    }
  }

  const envAfter = snapshotEnvFiles();
  for (let i = 0; i < envBefore.length; i += 1) {
    const b = envBefore[i];
    const a = envAfter[i];
    if (b.exists !== a.exists || (b.exists && Buffer.compare(b.buf, a.buf) !== 0)) {
      problems.push(`Step 18 수행 중 ${b.rel} 파일이 변조됨`);
    }
  }

  const ms = Math.round(performance.now() - started);
  if (problems.length > 0) return record(18, name, "FAIL", ms, `${problems.join(", ")}; ${tail}`);
  record(18, name, "PASS", ms, `manual_only, keys_configured=${readiness.keys_configured}, ?refresh=1, 세션(${readiness.market_phase}), 미확인 403, 만료 400, 호가 422, ${tail}, 계좌요약 200, 자격증명 0/-1/생략 dry_run(.env 미변조)`);
}

// ---------------------------------------------------------------- 메인

async function main() {
  // --phase3: 기존 Phase 3 (1~10단계)만 실행. 기본은 18단계 전부.
  // --live-all-error: 무키+빈 raw_items 라이브 부트 검증 시 0~2 추천 및 100 ERROR 셀 허용.
  const PHASE3_ONLY = process.argv.includes("--phase3");
  const LIVE_ALL_ERROR = process.argv.includes("--live-all-error");
  const line = "─".repeat(88);
  console.log(line);
  console.log(`  코크핏 라이브 서버 E2E 검증 — ${PHASE3_ONLY ? "10단계 (--phase3)" : "18단계 (Wave 8·9·10·11·12 확장)"}`);
  console.log(line);
  console.log(`  대상 REST : ${BASE_URL}`);
  console.log(`  대상 WS   : ${WS_URL}`);
  console.log(line);

  const started = performance.now();
  await step1_snapshot(PHASE3_ONLY, LIVE_ALL_ERROR);
  await step2_tick(PHASE3_ONLY);
  await step3_picks(LIVE_ALL_ERROR);
  await step4_trace();
  await step5_pin();
  await step6_watchlist();
  await step7_health(PHASE3_ONLY);
  await step8_scorecard();
  await step9_ordersForbidden();
  await step10_index();
  if (!PHASE3_ONLY) {
    await step11_situation();
    await step12_playbooks();
    await step13_cellEvidence();
    await step14_qualityContract(LIVE_ALL_ERROR);
    await step15_jarvisBreaking();
    await step16_marketModeAndPin();
    await step17_promisingSectorDesk();
    await step18_manualOrderGates();
  }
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
  console.log(`  합계: PASS ${pass} / FAIL ${fail} / SKIP ${skip} — 총 ${totalMs}ms${PHASE3_ONLY ? " (--phase3: 1~10단계만)" : " — 18단계 (Wave 8·9·10·11·12 확장)"}`);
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
