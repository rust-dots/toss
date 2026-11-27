#!/usr/bin/env node
/**
 * openbot_runner.mjs — OpenBot(DeepSeek) 원자적 JSON 브리지 (abuji_data_contracts.md §4.2–4.3)
 *
 * 계약 요약:
 *   - OpenBot은 SQLite 를 직접 건드리지 않고 data/openbot/*.json 원자적 드롭으로만 행동한다 (§5.6-2).
 *   - 원자적 쓰기 프로토콜 (§4.2):
 *       1) 같은 디렉터리에 임시 파일 생성:  briefing_YYYYMMDD.json.tmp.<pid>
 *       2) fsync 로 파일 시스템에 반영
 *       3) 같은 볼륨 rename:  .tmp.<pid>  ->  briefing_YYYYMMDD.json  (atomic)
 *   - briefing JSON 스키마 (§4.3): schema_version 1.1.0, candidates(5종) 에
 *     entry_price_guide / take_profit_guide / stop_loss_guide 포함, rejected 에
 *     지뢰(C09-06 실적증자·CB·BW) 예시 포함, payload_sha256 은 canonical JSON 의 SHA-256.
 *   - 가격 가이드는 "사용자가 직접 주문할 때 참고하는 가이드"이지 주문 파라미터가 아니다.
 *     이 도구는 어떤 주문 객체도 만들거나 보내지 않는다 (Zero Order Surface).
 *
 * 사용법:
 *   node scripts/openbot_runner.mjs                     # 오늘(KST) 브리핑 생성
 *   node scripts/openbot_runner.mjs --date 20261127     # 날짜 지정
 *   node scripts/openbot_runner.mjs --output-dir data/openbot
 *   node scripts/openbot_runner.mjs --dry-run           # 실제 파일 미기록, 임시 디렉터리에서 검증
 *
 * 환경변수:
 *   DEEPSEEK_API_KEY 가 설정되어 있으면 https://api.deepseek.com/chat/completions 에
 *   읽기 전용 브리핑 요약을 요청한다 (실패 시 안전 폴백 = 결정적 카탈로그 기반 생성).
 *   미설정 시 카탈로그/종목맵 기반 결정적 후보 5종 브리핑을 생성한다.
 *
 * Node 22 내장 모듈만 사용 (0-의존성).
 */

import fs from "fs";
import path from "path";
import crypto from "crypto";
import process from "process";
import { fileURLToPath } from "url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");

// ---------------------------------------------------------------- 인자 파싱

function parseArgs(argv) {
  const args = { date: null, outputDir: path.join(ROOT, "data", "openbot"), dryRun: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--date") args.date = argv[++i] ?? null;
    else if (a === "--output-dir") args.outputDir = path.resolve(argv[++i] ?? args.outputDir);
    else if (a === "--dry-run") args.dryRun = true;
  }
  return args;
}

/** 오늘 KST 날짜를 YYYYMMDD 로 */
function todayKst() {
  const now = new Date(Date.now() + 9 * 3600 * 1000);
  return now.toISOString().slice(0, 10).replaceAll("-", "");
}

/** YYYYMMDD 형식 검증 */
function isValidDate(s) {
  return /^\d{8}$/.test(s ?? "");
}

function kstTimestamp(dateCompact) {
  // briefing_date(YYYYMMDD) 의 생성 시각을 KST ISO8601 로
  const iso = `${dateCompact.slice(0, 4)}-${dateCompact.slice(4, 6)}-${dateCompact.slice(6, 8)}`;
  const now = new Date(Date.now() + 9 * 3600 * 1000);
  return `${iso}T${now.toISOString().slice(11, 19)}+09:00`;
}

// ---------------------------------------------------------------- 데이터 로드

function loadJson(relPath) {
  const abs = path.join(ROOT, relPath);
  return JSON.parse(fs.readFileSync(abs, "utf8"));
}

// ---------------------------------------------------------------- 브리핑 생성

/** 결정적 후보 5종 선택: 카탈로그/종목맵 기반 (지뢰 세터 제외, 섹터 분산) */
function pickDeterministicCandidates(tickerMap, cellCatalog) {
  const mineCells = new Set(cellCatalog.cells.filter((c) => c.is_mine_shield).map((c) => c.cell_id));
  const pool = [...tickerMap.equities, ...(tickerMap.etfs_zero_commission_seed ?? [])];

  // 지뢰 셀(C09-06/C09-07)이 bullish_cells/risk_cells 에 있는 종목은 후보에서도 제외
  // (rejected 섹션의 지뢰 예시와 후보가 겹치지 않아야 한다)
  const safe = pool.filter(
    (e) =>
      !(e.bullish_cells ?? []).some((c) => mineCells.has(c)) &&
      !(e.risk_cells ?? []).some((c) => mineCells.has(c))
  );
  // 섹터 창 분산: sector_window 별 1종씩 우선, 부족하면 나머지에서 채움
  const byWindow = new Map();
  for (const e of safe) {
    const w = e.sector_window ?? "C00";
    if (!byWindow.has(w)) byWindow.set(w, e);
  }
  const picked = [...byWindow.values()];
  for (const e of safe) {
    if (picked.length >= 5) break;
    if (!picked.includes(e)) picked.push(e);
  }
  return picked.slice(0, 5);
}

/** 참고 가격 가이드: 종목코드 해시 기반 결정적 밴드 (실데이터 연결 전 플레이스홀더) */
function priceGuides(ticker, dateCompact) {
  const h = crypto.createHash("sha256").update(`${ticker}:${dateCompact}`).digest();
  const base = 20_000 + (h.readUInt32BE(0) % 180_000); // 2만~20만원 밴드
  const swing = Math.max(1, h[4] % 7); // 스윙 폭 결정적 변화
  return {
    entry_price_guide: base,
    take_profit_guide: Math.round(base * (1 + 0.06 + swing * 0.01)),
    stop_loss_guide: Math.round(base * (1 - 0.04 - swing * 0.005)),
  };
}

/** rejected: 지뢰 예시 (C09-06 실적증자·CB·BW / C09-07 관리종목) */
function buildRejected(tickerMap, cellCatalog) {
  const mineCells = cellCatalog.cells.filter((c) => c.is_mine_shield);
  const mineCellIds = new Set(mineCells.map((c) => c.cell_id));
  const rejected = [];
  // ticker_map 에서 지뢰 셀을 risk_cells 로 두는 종목을 지뢰 예시로 채택
  for (const e of tickerMap.equities) {
    if (rejected.length >= 2) break;
    const hit = (e.risk_cells ?? []).find((c) => c === "C09-06" || c === "C09-07");
    if (hit) {
      const cell = mineCells.find((c) => c.cell_id === hit);
      rejected.push({
        ticker: e.ticker,
        name_ko: e.name_ko,
        reason: `${hit} ${cell?.title_ko ?? "지뢰"} 감시 트리거 — 추천 생성 차단`,
      });
    }
  }
  if (rejected.length === 0) {
    rejected.push({
      ticker: "000000",
      name_ko: "예시",
      reason: "C09-06 실적증자·CB·BW 공시 지뢰 — 추천 생성 차단 (예시)",
    });
  }
  return rejected;
}

/** risk_flags: 카탈로그 리스크 셀 기반 결정적 플래그 */
function buildRiskFlags(cellCatalog) {
  const flags = [];
  const titles = new Map(cellCatalog.cells.map((c) => [c.cell_id, c.title_ko]));
  for (const id of ["C01-08", "C02-04", "C09-06"]) {
    const t = titles.get(id);
    if (t) flags.push(`${id} ${t} 주의`);
  }
  return flags;
}

/** DeepSeek 읽기 전용 브리핑 요약 요청 (실패 시 null — 안전 폴백) */
async function fetchDeepseekSummary(briefing) {
  const apiKey = process.env.DEEPSEEK_API_KEY;
  if (!apiKey) return null;
  const payload = {
    model: "deepseek-chat",
    messages: [
      {
        role: "system",
        content:
          "너는 읽기 전용 투자 브리핑 요약기다. 주문 실행·API 호출 금지. 후보 종목 요약을 3문장 이내 한국어로만 답한다.",
      },
      {
        role: "user",
        content: JSON.stringify({
          briefing_date: briefing.briefing_date,
          candidates: briefing.candidates.map((c) => ({
            ticker: c.ticker,
            name_ko: c.name_ko,
            thesis_ko: c.thesis_ko,
          })),
        }),
      },
    ],
    max_tokens: 200,
    temperature: 0.3,
  };
  try {
    const res = await fetch("https://api.deepseek.com/chat/completions", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${apiKey}`,
      },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(20_000),
    });
    if (!res.ok) return null;
    const data = await res.json();
    const text = data?.choices?.[0]?.message?.content;
    return typeof text === "string" && text.trim() ? text.trim() : null;
  } catch {
    return null; // 안전 폴백
  }
}

/** payload_sha256: canonical JSON (키 정렬, 공백 없음) 기준 SHA-256 */
function canonicalSha256(obj) {
  const canonical = JSON.stringify(canonicalize(obj));
  return crypto.createHash("sha256").update(canonical, "utf8").digest("hex");
}

function canonicalize(value) {
  if (Array.isArray(value)) return value.map(canonicalize);
  if (value && typeof value === "object") {
    const out = {};
    for (const k of Object.keys(value).sort()) out[k] = canonicalize(value[k]);
    return out;
  }
  return value;
}

// ---------------------------------------------------------------- 원자적 쓰기 (§4.2)

/** temp + fsync + rename 원자적 쓰기 */
function atomicWriteJson(finalPath, obj) {
  const dir = path.dirname(finalPath);
  fs.mkdirSync(dir, { recursive: true });
  const tmpPath = `${finalPath}.tmp.${process.pid}`;

  const fd = fs.openSync(tmpPath, "w");
  try {
    const body = Buffer.from(JSON.stringify(obj, null, 2) + "\n", "utf8");
    fs.writeSync(fd, body);
    fs.fsyncSync(fd);
  } finally {
    fs.closeSync(fd);
  }
  // 같은 볼륨 rename = atomic (Windows 주의: 기존 파일 존재 시 rename 이 실패할 수 있어
  // 계약 §4.2 주석에 따라 시퀀스 번호를 payload 에 넣어 재명명을 무효/유효 판정 —
  // 이 도구는 하루 1회 덮어쓰기이므로 rename 전 기존 파일을 제거하지 않고 그대로 시도한다)
  try {
    fs.renameSync(tmpPath, finalPath);
  } catch (err) {
    // Windows EPERM/ENOENT 폴백: 기존 파일 제거 후 재시도 1회
    try {
      if (fs.existsSync(finalPath)) fs.rmSync(finalPath, { force: true });
      fs.renameSync(tmpPath, finalPath);
    } catch {
      try {
        fs.rmSync(tmpPath, { force: true });
      } catch {
        /* noop */
      }
      throw err;
    }
  }
  return tmpPath;
}

// ---------------------------------------------------------------- 메인

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const dateCompact = isValidDate(args.date) ? args.date : todayKst();
  const cellCatalog = loadJson("config/cell_catalog.json");
  const tickerMap = loadJson("config/ticker_cell_map.json");
  const validCellIds = new Set(cellCatalog.cells.map((c) => c.cell_id));

  // 후보 5종 생성 (카탈로그/종목맵 기반 결정적)
  const picked = pickDeterministicCandidates(tickerMap, cellCatalog);
  const theses = [
    "섹터 대표 종목 — 카탈로그 권장 출처 기반 결정적 후보",
    "창 공명 우세 종목 — attention_score 상위 가정",
    "거래회전율 0% ETF — ROTATE 참고 후보",
    "공시 근거 우위 종목 — DART 연동 시 보강",
    "리스크 분산 후보 — 창 분산 배치",
  ];

  const candidates = picked.map((e, i) => {
    const catalyst = (e.bullish_cells ?? []).filter((c) => validCellIds.has(c));
    return {
      ticker: e.ticker,
      name_ko: e.name_ko,
      thesis_ko: theses[i % theses.length],
      catalyst_cells: catalyst.slice(0, 5),
      ...priceGuides(e.ticker, dateCompact),
      confidence: Math.round((0.55 + ((i * 7) % 20) / 100) * 100) / 100, // 0.55~0.74 결정적
      source_refs: [
        {
          site_id: "c10_shadow_feed",
          note: "Phase 1 ShadowFeed 합성 이벤트 (READ-ONLY)",
        },
      ],
    };
  });

  const briefing = {
    schema_version: "1.1.0",
    briefing_date: dateCompact,
    generated_at_kst: kstTimestamp(dateCompact),
    generator: "scripts/openbot_runner.mjs",
    generator_mode: args.dryRun ? "DRY_RUN" : "ATOMIC_WRITE",
    deepseek_used: false, // 실제 요청 성공 시 true 로 갱신
    summary_ko: null, // DeepSeek 요약 성공 시 채움
    candidates,
    rejected: buildRejected(tickerMap, cellCatalog),
    risk_flags: buildRiskFlags(cellCatalog),
    recommendation_only: true, // 주문 아님 — 참고 가이드만 (Zero Order Surface)
    payload_sha256: null, // 마지막에 계산해 채움
  };

  // DeepSeek 읽기 전용 브리핑 요약 (설정되어 있으면 요청, 실패 시 안전 폴백)
  const summary = await fetchDeepseekSummary(briefing);
  if (summary) {
    briefing.deepseek_used = true;
    briefing.summary_ko = summary;
  }

  // payload_sha256: payload 필드를 제외한 나머지 전체에 대한 canonical SHA-256
  const { payload_sha256: _omit, ...payloadBody } = briefing;
  briefing.payload_sha256 = canonicalSha256(payloadBody);

  // ---- 출력 결정
  const outDir = args.dryRun ? fs.mkdtempSync(path.join(process.env.TEMP ?? "/tmp", "openbot-dryrun-")) : args.outputDir;
  const finalPath = path.join(outDir, `briefing_${dateCompact}.json`);

  // ---- 원자적 쓰기 (§4.2): temp → fsync → close → rename
  atomicWriteJson(finalPath, briefing);

  // ---- 검증: 재판정 후 해시 대조
  const readBack = JSON.parse(fs.readFileSync(finalPath, "utf8"));
  const { payload_sha256: storedHash, ...verifyBody } = readBack;
  const recomputed = canonicalSha256(verifyBody);
  const hashOk = recomputed === storedHash;
  const tmpLeft = fs
    .readdirSync(path.dirname(finalPath))
    .filter((f) => f.includes(".tmp."));

  // ---- 콘솔 요약
  const line = "─".repeat(78);
  console.log(line);
  console.log("  OpenBot 브리핑 JSON 브리지 — 원자적 쓰기 프로토콜 (§4.2–4.3)");
  console.log(line);
  console.log(`  모드          : ${args.dryRun ? "DRY-RUN (임시 디렉터리, 실제 기록 없음)" : "원자적 기록"}`);
  console.log(`  브리핑 날짜   : ${dateCompact}`);
  console.log(`  출력 경로     : ${finalPath}${args.dryRun ? "  (dry-run 임시)" : ""}`);
  console.log(`  DeepSeek 요약 : ${briefing.deepseek_used ? "사용됨" : "미설정/실패 — 결정적 폴백 사용"}`);
  console.log(`  후보          : ${candidates.length}종`);
  console.log(line);
  console.log("  [후보 종목]");
  for (const c of candidates) {
    console.log(
      `    ${c.ticker} ${c.name_ko} — 진입가 참고 ${c.entry_price_guide.toLocaleString()} / 목표가 참고 ${c.take_profit_guide.toLocaleString()} / 손절가 참고 ${c.stop_loss_guide.toLocaleString()} (confidence ${c.confidence})`
    );
  }
  console.log("  [rejected (지뢰 예시)]");
  for (const r of briefing.rejected) {
    console.log(`    ${r.ticker} ${r.name_ko} — ${r.reason}`);
  }
  console.log(line);
  console.log("  [원자적 쓰기 검증]");
  console.log(`    payload_sha256 : ${storedHash.slice(0, 16)}... (canonical JSON 기준)`);
  console.log(`    해시 재검증    : ${hashOk ? "OK — 재계산값 일치" : "FAIL — 불일치!"}`);
  console.log(`    .tmp 잔여 파일 : ${tmpLeft.length}개 ${tmpLeft.length === 0 ? "(깨끗함)" : tmpLeft.join(", ")}`);
  console.log(`    스키마         : schema_version ${readBack.schema_version}, candidates ${readBack.candidates.length}, rejected ${readBack.rejected.length}`);
  console.log(line);

  if (args.dryRun) {
    // dry-run 산출물 정리 — git untracked 잔여 방지
    fs.rmSync(path.dirname(finalPath), { recursive: true, force: true });
    console.log("  dry-run 임시 디렉터리 정리 완료 (산출물 미보존)");
  }
  console.log(line);

  if (!hashOk) {
    console.error("  치명적: payload_sha256 불일치 — 브리핑 폐기 필요");
    process.exit(1);
  }
  process.exit(0);
}

main().catch((err) => {
  console.error("openbot_runner 실패:", err?.message ?? err);
  console.error(err?.stack ?? "(stack 없음)");
  process.exit(1);
});
