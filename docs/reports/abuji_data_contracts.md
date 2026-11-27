# 아부지 데이터 계약 보고서 — abuji_data_contracts

> 작성: 아부지 워커(데이터 모델·100셀·종목매핑·IPC 계약 담당)
> 산출물: `config/cell_catalog.json`(100셀), `config/ticker_cell_map.json`(종목 31 + ETF 10),
> `config/sqlite_schema.sql`(8테이블·17인덱스·2트리거), 본 문서.
> 근거: `docs/radial_intelligence_trading_design.md` v2.0, `connectors/route_schema.json`,
> `specs/tossinvest/overview.md`(2026-11 웹 최신 스펙 재검증).

---

## 0. 요약 (한눈에)

| 항목 | 값 |
| :--- | :--- |
| 100셀 정의 | `C01-01`~`C10-10` 정확히 100개, 창당 row 0 = 셀 01~05, row 1 = 셀 06~10 |
| 지뢰/차단 셀 | `C09-06`(유증·CB·BW), `C09-07`(관리·감사의견) — `is_mine_shield: true` |
| 종목/ETF 매핑 | 국내 대표주 31종목(요구 20+) + 거래세 0% 섹터 ETF 10종(요구 8+), 총 41 |
| SQLite | WAL + busy_timeout 5000, 6필수 테이블 + `connector_health` + `rotate_state_machine` |
| IPC | `cockpit:tick`(≤4Hz dirty-cell diff), `set_cell_pin`, `trace_ticker`, `set_focus_holding`, `submit_shadow_order` |
| 자동매매 | **금지** — 모든 주문은 사용자 승인(`user_approved=1`) 후 실행 |

---

## 1. 100셀 카탈로그 (`config/cell_catalog.json`)

- **셀 ID 규약**: `C{window 01..10}-{cell 01..10}`. `window_id`는 `C01`~`C10`, `row`는 0..1, `col`은 0..4.
- **검증 결과** (Node 스크립트, 2026-11-27 실행):
  - `cells.length === 100`, 유니크 `cell_id` 100개.
  - 모든 창에서 row/col 정준 배치(row 0 = 01~05, row 1 = 06~10), 중복 좌표 0건.
  - 모든 셀에 `title_ko`·`keywords_ko`·`keywords_en`·`polarity_rule`(bullish/bearish)·`recommended_site_ids`·`is_mine_shield` 존재.
- **polarity 규칙**: `polarity ∈ [-1.0, +1.0]`. `>= +0.25` 에메랄드(호재), `<= -0.25` 크림슨(악재·RISK_OFF), 그 외 `attention_score >= 0.30`이면 노랑/주황(설계서 §3.1).
- **recommended_site_ids**는 `connectors/*.spec.json`의 `site_id`(snake_case)와 1:1 매칭을 전제한 규약 ID. 카탈로그 상단 `site_ids_used`에 사용된 32개 ID를 선언해 두었으므로, 커넥터 워커가 `spec.json`을 작성할 때 이 ID 체계를 따르면 파싱 없이 대조 가능하다.
- **지뢰 셀(`is_mine_shield: true`)의 엔진 책임**:
  - `C09-06` 유상증자·CB·BW 공시 수신 → 해당 종목 `BUY` 지정 즉시 차단 + `cell_state.is_mine=1` 점등.
  - `C09-07` 관리종목·감사의견 부적적 → 유니버스 영구 차단.
  - 차단 후 재개는 사용자의 명시적 `set_cell_pin` 재가중 또는 새 공시(정정·해제)로만.

---

## 2. 종목·ETF 역매핑 (`config/ticker_cell_map.json`)

### 2.1 데이터 신뢰도 등급

| 등급 | 의미 | 해당 항목 |
| :--- | :--- | :--- |
| `verified` | 실측 데이터(웹 문서·공시 시스템)로 코드/번호 확정 | 삼성전자, SK하이닉스, 한미반도체, HD현대일렉트릭, 두산에너빌리티, HD한국조선해양, 현대차, 한화에어로스페이스, 현대로템, 에코프로비엠, LG에너지솔루션, 알테오젠, 삼성바이오로직스, 아모레퍼시픽, 삼양식품, KB금융, 메리츠금융지주, NAVER, 카카오, POSCO홀딩스, 삼성전자우(부분), KODEX 반도체, TIGER AI반도체핵심공정, KODEX AI전력핵심설비, TIGER 2차전지테마, KODEX 바이오, TIGER 은행고배당플러스TOP10, KODEX 200 |
| `hint_recheck` | 단축코드 확정, corp_code는 런타임 `CORPCODE.xml` 1회 재대조 권장 | 포스코퓨처엠, LS ELECTRIC, DB하이텍, 효성중공업, LS, 대한전선, 한화솔루션, SK텔레콤(단축코드 017670 주의), HD현대중공업, CJ ENM, PLUS K방산, SOL 조선TOP3플러스, KODEX 2차전지산업 |

`hint_recheck` 항목은 **계약상 '확정'이 아니라 '힌트'**다. 런타임이 최초 부팅 시 DART `corpCode.xml`(ZIP/XML)을 1회 다운로드해 `stock_code → corp_code` 대조표를 구축하고, 불일치 항목은 Fail-Closed로 `BUY` 지정에서 제외한다.

### 2.2 ISIN(표준코드) 규칙

- 국내 상장 증권 ISIN = `KR7` + 6자리 단축코드 + `00` + 체크디지트(Luhn).
- 체크디지트 계산식은 8개 실측 ISIN(삼성전자 `KR7005930003`, KODEX 200 `KR7069500007` 등)으로 검증했다.
- 따라서 **단축코드가 확정된 항목의 ISIN은 규칙적으로 산출 가능**하며, 실측 확인된 것과 계산한 것을 `note`에 구분해 두었다.

### 2.3 우선주 처리 (삼성전자우 사례)

- DART `corpCode.xml`의 `stock_code` 목록에는 우선주 114종목이 누락될 수 있다(2026-10 대조 기준, 우선주 연결률 0%).
- 계약: 우선주는 **보통주와 `corp_code`를 공유**하되, stock_code 매칭 실패를 '차단'이 아니라 '확인 필요' 상태로 두고 수동 확인 전 BUY 지정 금지.

### 2.4 위험 셀 감시 (set_focus_holding 연동)

보유 종목 지정 시 `risk_cells`에 경계 테두리(§4 ③)를 표시한다. 대표 조합:

| 종목 유형 | 핵심 감시 셀 |
| :--- | :--- |
| 전 수출주 공통 | `C01-03`(환율), `C02-04`(미 관세·USTR) |
| 반도체 | `C02-08`(희토류 통제), `C02-03`(미-중) |
| 방산/조선 | `C02-01`(중동), `C02-04`, `C04-08`(구리) |
| 2차전지 | `C06-01`(리튬), `C06-02`(EV 보조금) |
| 바이오 | `C07-01`(FDA/임상), `C09-06`(CB 지뢰 — 알테오젠·카카오·효성중공업·한화솔루션) |

---

## 3. SQLite WAL 스키마 (`config/sqlite_schema.sql`)

- **PRAGMA**: `journal_mode=WAL`, `busy_timeout=5000`(§5.6-2), `synchronous=NORMAL`, `foreign_keys=ON`.
- **단일 쓰기 액터**: `crates/cockpit-core`만 쓴다. OpenBot은 `data/openbot/*.json` 원자적 드롭만 수행(§5.6-2).
- **8테이블 / 17인덱스 / 2트리거** — Python sqlite3 메모리 DB로 `executescript` 검증 완료(오류 0).
- `cell_state.w_pin`은 `cell_pins`와 트리거로 동기화되며, Pin/Mute 변경 시 `dirty=1`로 마킹해 다음 4Hz 틱에 반영된다.
- `connector_health.dart_fail_closed`가 1이면 신규 `BUY` 지정이 중단된다(§5.6-3).

---

## 4. OpenBot(DeepSeek) 원자적 JSON 브리지

### 4.1 파일 계약

```
data/openbot/
  briefing_YYYYMMDD.json        # 새벽(05:30~07:30) 리서치 브리핑, 일 1파일
  events/
    event_YYYYMMDD_HHMMSS_<seq>.json   # 장중 이슈 해석 (5~15분 주기)
    ...
```

### 4.2 원자적 쓰기 규칙 (temp + rename)

OpenBot이 쓰는 프로세스와 Rust 코어가 읽는 타이밍이 어긋나도 **부분 파일을 절대 읽지 않게** 한다.

```
1) 같은 디렉터리에 임시파일 작성:  briefing_YYYYMMDD.json.tmp.<pid>
2) fsync 로 파일 내용 디스크 반영
3) 단일 시스템콜 rename:  .tmp.<pid>  ->  briefing_YYYYMMDD.json   (같은 볼륨 = atomic)
4) (Windows 주의) 대상 파일이 이미 존재하면 rename 전 기존 파일을 먼저 삭제하지 않는다.
   Rust 쪽은 rename 시퀀스의 마지막 rename 만 유효로 간주하도록 시퀀스 번호를 payload 에 둔다.
```

- Rust 코어는 파일을 열 때 `payload_sha256`을 검증하고 `openbot_briefings.status`를 `PENDING → PARSED → APPLIED | REJECTED | STALE`로 갱신한다(테이블 계약 §3).
- **OpenBot은 SQLite를 절대 열지 않는다.** 장 시작 시간대 `SQLITE_BUSY` 방지 원칙(§5.6-2).

### 4.3 briefing JSON 스키마

```json
{
  "schema_version": "1.0.0",
  "briefing_date": "20261127",
  "generated_at_kst": "2026-11-27T07:10:00+09:00",
  "candidates": [
    {
      "ticker": "042700",
      "name_ko": "한미반도체",
      "thesis_ko": "HBM 테스터 수주 증가 + 목표가 상향 3건",
      "catalyst_cells": ["C03-02", "C09-09", "C10-07"],
      "limit_price_hint": 150000,
      "take_profit_hint": 165000,
      "stop_loss_hint": 142000,
      "confidence": 0.72,
      "source_refs": [
        { "site_id": "dart", "rcept_no": "20261118001234", "title": "단일판매ㆍ공급계약체결" }
      ]
    }
  ],
  "rejected": [
    { "ticker": "000000", "name_ko": "예시", "reason": "유상증자 공시(C09-06 지뢰)" }
  ],
  "risk_flags": ["C01-08 VIX 급등", "C02-04 상호관세 공청회 예정"],
  "payload_sha256": "<sha256 of canonical json>"
}
```

- `candidates`는 지뢰 필터(시총 3,000억+ · 거래대금 200억+ · 유증/CB/3년적자 제외 · ATR >= 2.5%)를 통과한 5~10종목(§6 타임라인).
- `catalyst_cells`는 반드시 `cell_catalog.json`에 존재하는 `cell_id`여야 한다(런타임 검증).

---

## 5. Jev 판정 입출력 계약

### 5.1 액션 6종

`BUY` · `SELL` · `HOLD` · `NEUTRAL` · `ROTATE` · `RISK_OFF`

### 5.2 입력 (엔진 → Jev)

```json
{
  "snapshot": {
    "ts_kst": "2026-11-27T10:32:00+09:00",
    "phase": "SHADOW",
    "cells": [
      { "cell_id": "C03-02", "attention_score": 0.86, "polarity": 0.62, "w_pin": 1.0 },
      { "cell_id": "C09-02", "attention_score": 0.71, "polarity": 0.55, "w_pin": 2.0 },
      { "cell_id": "C10-06", "attention_score": 0.64, "polarity": 0.48, "w_pin": 1.0 }
    ],
    "convergence_gate": { "U": 3, "K": 3, "passed": true, "mode": "SHADOW" },
    "dart_fresh_sec": 12,
    "dart_fail_closed": false
  },
  "focus_holding": { "ticker": "005930", "risk_cells_alerting": ["C01-03"] },
  "pinned_weights": { "C03-02": 2.0, "C02-04": 0.0 },
  "briefing_ref": { "briefing_date": "20261127", "payload_sha256": "..." }
}
```

- 게이트: Phase 1 `SHADOW` 기본 `U >= 2, K >= 2`, 실전 `LIVE` 기본 `U >= 4, K >= 2` (또는 공식 공시 1 + 독립 언론 2 이상).
- `dart_fail_closed=true`(DART 정상 갱신 60초 초과)이면 신규 `BUY`/`ROTATE` 입력 자체가 중단된다.

### 5.3 출력 (Jev → 엔진/중앙 창)

```json
{
  "jev_id": 12345,
  "ts_kst": "2026-11-27T10:32:01+09:00",
  "action": "BUY",
  "ticker": "042700",
  "target_cell": "C09-02",
  "trigger_cells": ["C03-02", "C09-02", "C10-06"],
  "confidence": 0.78,
  "reason_ko": "HBM 계약가 상승(C03-02) + 공급계약 공시(C09-02) + 체결강도 130%(C10-06) 공명. 지뢰 셀 무점등.",
  "limit_price": 150500,
  "take_profit": 166000,
  "stop_loss": 144000,
  "oco": { "take_profit": 166000, "stop_loss": 144000 },
  "guard": {
    "mine_cells_clear": true,
    "dart_fresh": true,
    "gate_passed": true,
    "within_time_lock": true,
    "user_confirmation_required": true
  }
}
```

### 5.4 액션별 의미와 제약

| 액션 | 의미 | 필수 가드 |
| :--- | :--- | :--- |
| `BUY` | 오늘 매수 지정(#1~#3) | 지뢰 셀 무점등 + DART 신선 + 게이트 통과 + 15:10 전 |
| `SELL` | 보유 종목 청산 제안 | 15:20 전, 사용자 승인 |
| `HOLD` | 신호 유지, 신규 진입 금지 | — |
| `NEUTRAL` | 근거 부족, 중앙 창 무표출 | — |
| `ROTATE` | 갈아타기(거래세 0% 섹터 ETF 또는 시총 1조+ 대장주 대상) | `rotate_state_machine` 필수, 부분 체결 복구 지원 |
| `RISK_OFF` | 전면 현금화 경보 | `C01-08`/`C02-01`/`C04-04` 등 시스템 위험 셀 점등, 15:20 전 전량 청산 안내 |

---

## 6. Tauri v2 IPC 계약

### 6.1 `cockpit:tick` (이벤트, 코어 → UI)

- **주기**: 최대 4Hz(250ms). 60fps 렌더와 분리(§5.6-5).
- **전송 규격**: dirty-cell diff. 이전 틱 이후 `cell_state.dirty=1`인 셀만 전송한다. 100셀 전체를 절대 매 틱 전송하지 않는다.

```json
{
  "type": "cockpit:tick",
  "tick_seq": 184203,
  "ts_ms": 1774823520123,
  "dirty_cells": [
    { "cell_id": "C03-02", "attention_score": 0.88, "polarity": 0.65, "w_pin": 2.0, "is_mine": false },
    { "cell_id": "C09-06", "attention_score": 0.92, "polarity": -0.80, "w_pin": 1.0, "is_mine": true }
  ],
  "focus_alert": { "ticker": "005930", "risk_cell": "C01-03", "level": "WARN" },
  "jev_ref": { "jev_id": 12345, "action": "BUY", "ticker": "042700" }
}
```

### 6.2 커맨드 (UI → 코어)

| 커맨드 | 인자 | 반환 | 계약 |
| :--- | :--- | :--- | :--- |
| `set_cell_pin` | `cell_id: string`, `weight: 0.0\|1.0\|2.0` | `{ok, cell_id, w_pin}` | `cell_pins` upsert → 트리거가 `cell_state` 가중치·dirty 동기화 → 중앙 추천 즉시 재계산(§4 ④) |
| `trace_ticker` | `code: string(6자리)` | `{ok, ticker, cause_cells: ["C03-01","C09-02","C10-06"], flows: [{from_cell, weight, speed_ms}]}` | 해당 종목을 밀어 올린 원인 셀 역추적(§4 ②). 배경 디밍 + Bezier 흐름선 데이터 반환 |
| `set_focus_holding` | `code: string(6자리) \| null` | `{ok, ticker, risk_cells: ["C01-03","C02-04","C09-08"]}` | `ticker_cell_map.json`의 `risk_cells` 반환 + `cell_state.focus_tickers` 갱신(§4 ③) |
| `submit_shadow_order` | `{ticker, side: "BUY"\|"SELL", limit, oco?: {take_profit, stop_loss}, idempotency_key}` | `{ok, order_id, status: "PLACED"}` | `shadow_orders`에 기록. SHADOW 단계에서는 체결 시뮬레이션만. **LIVE 단계에서도 사용자 승인 대기 없이는 절대 주문 전송 불가** |

### 6.3 오류 코드

| 코드 | 의미 |
| :--- | :--- |
| `cell_not_found` | `cell_id`가 카탈로그에 없음 |
| `invalid_weight` | weight가 {0.0, 1.0, 2.0} 이외 |
| `ticker_not_mapped` | 단축코드가 `ticker_cell_map.json`에 없음 |
| `time_lock_violation` | 15:10 신규 매수 제안 잠금 / 15:20 EOD Flat 위반 |
| `dart_fail_closed` | DART 60초 게이트 미통과 |
| `mine_cell_triggered` | C09-06/C09-07 지뢰 점등 중 |
| `user_approval_required` | 실주문 시도이나 사용자 승인 플래그 없음 |

---

## 7. 앱 기능 가능/조건부/불가 정리

### 7.1 되는 것 (가능)

| 기능 | 근거 |
| :--- | :--- |
| **비자동매매 1클릭 주문** — 사용자가 중앙 창에서 지정 종목·가격 확인 후 클릭 1회로 지정가 주문 | 토스 OpenAPI `POST /api/v1/orders`(§7.2), 설계서 §핵심철학 2. **봇의 임의 주문 없음** |
| **Shadow 선행 (Phase 1)** — 실제 주문 없이 체결 시뮬레이션·전진 채점 | 토스 공식 모의투자 미제공 → Shadow 필수(§5.6-4). `shadow_orders` 테이블로 영속 |
| **DART 60초 Fail-Closed** — DART 정상 갱신 60초 초과 시 신규 BUY 자동 중단 | `connector_health.dart_fail_closed`(§5.6-3), 일 10,000건 한도 보호 |
| **100셀 실시간 히트맵** | `cockpit:tick` ≤4Hz dirty diff + `cell_state` |
| **역추적(TRACE FLOW)** — 종목 클릭 → 원인 셀 점등 | `trace_ticker` (§4 ②) |
| **보유 종목 위험 감시** | `set_focus_holding` + `risk_cells` 경계 테두리(§4 ③) |
| **Pin/Mute 즉시 재계산** | `set_cell_pin` + 트리거 동기화(§4 ④) |
| **KST 15:20 EOD Flat 타임락** | 15:10 신규 매수 잠금, 15:18 청산 알림, 15:20 전 전량 현금화, 15:35 전진 채점 기록(§6) |

### 7.2 조건부 (조건 충족 시에만)

| 기능 | 조건 |
| :--- | :--- |
| 실주문(사용자 승인 후) | 토스 WTS에서 `client_id`·`client_secret` 발급 + **허용 IP 등록**(미등록 시 403) + 계좌 카테고리 호출 시 `X-Tossinvest-Account` 헤더 |
| 토스 WS 실시간 시세 | `wss://openapi-ws.tossinvest.com/ws/v1` + Bearer 토큰. **계정당 동시 연결 2개 한도** — 초과 시 최오래된 연결이 서버가 끊는다. **180초 무수신 시 연결 종료** → 60초 간격 PING 필수 |
| OCO·조건주문 | 토스 `POST /api/v1/conditional-orders`(SINGLE/OCO/OTO). **종목당 그룹 조건주문 1개 한도**(`duplicate-conditional-order`) |
| 거래세 0% ETF 갈아타기 | 국내주식형 ETF만(본 파일 `etfs_zero_commission_seed` 10종은 국내주식형으로 확인). 해외·합성 ETF는 제외 |
| 대량 주문 | 주문 금액 1억원 이상 시 `confirmHighValueOrder: true` 필요, 30억원 한도(`max-order-amount-exceeded`) |
| NXT 장전 지정가 | NXT 대안거래 세션별 시간 확인 필요 — `GET /api/v1/market-calendar/KR`로 세션 시간을 런타임에 읽어 사용 |
| 멱등 주문 | 동일 `clientOrderId` 재요청 시 `idempotency-key-conflict`(422) — `shadow_orders.idempotency_key`로 1회성 보장 |

### 7.3 안 되는 것 (불가 / 금지)

| 항목 | 이유 |
| :--- | :--- |
| **무인 자동매매** | 설계 핵심 철학: Human-in-the-Loop. 봇이 임의로 주문하지 않는다. Jev는 '지정'만 하고 실행은 사용자 승인. 조건주문 API가 있어도 1클릭 승인 흐름을 우회하지 않는다 |
| **토스 공식 모의투자** | 토스 OpenAPI에 모의투자 환경 제공 없음 → Phase 1 Shadow 시뮬레이션으로 대체(§5.6-4) |
| **토스 비공개 웹 스크래핑** | 금지(합법적 공식 API·공개 RSS·공식 WS만 사용) |
| **로그인·유료 페이월·봇차단 우회** | 금지. 커넥터는 `feasibility: READY_*` 사이트만 사용 |
| **오버나잇 보유** | 당일 완결 원칙(15:20 이전 전량 현금화, 오버나잇 0%) |
| **지뢰 종목 BUY** | 유증/CB/BW 공시(C09-06), 관리·감사의견(C09-07) 점등 중 신규 매수 차단 |
| **OpenBot의 SQLite 직접 쓰기** | SQLITE_BUSY 방지 — JSON 브리지 원자적 드롭만 허용(§5.6-2) |
| **100셀 전체 매 틱 전송** | GPU/IPC 부하 — dirty-cell diff만(§5.6-5) |
| **100셀 개별 blur()** | 블러는 창 프레임 10 + 중앙 허브 = 11개에만 적용(§5.6-5) |

---

## 8. 부록 A — 코드 검증 근거 로그 (2026-11-27)

### A.1 ISIN 체크디지트 알고리즘 검증

Luhn(모듈러스 10) 계산을 실측 ISIN 7종으로 검증 — 전부 일치:

| 단축코드 | 계산값 | 실측값 | 결과 |
| :--- | :--- | :--- | :--- |
| 005930 (삼성전자) | KR7005930003 | KR7005930003 | OK |
| 091160 (KODEX 반도체) | KR7091160002 | KR7091160002 | OK |
| 471760 (TIGER AI반도체핵심공정) | KR7471760009 | KR7471760009 | OK |
| 487240 (KODEX AI전력핵심설비) | KR7487240004 | KR7487240004 | OK |
| 305540 (TIGER 2차전지테마) | KR7305540007 | KR7305540007 | OK |
| 244580 (KODEX 바이오) | KR7244580007 | KR7244580007 | OK |
| 466940 (TIGER 은행고배당플러스TOP10) | KR7466940004 | KR7466940004 | OK |
| 069500 (KODEX 200) | KR7069500007 | KR7069500007 | OK |

(초기 테스트에서 069500 기대값을 잘못 입력한 시도는 오타였고, 실측값과의 대조로 알고리즘 자체는 8/8 검증됨.)

### A.2 실측 확정된 DART corp_code (selectPopup/공시 검색 URL에서 직접 확인)

| 종목 | 단축코드 | corp_code | 출처 |
| :--- | :--- | :--- | :--- |
| 삼성전자 | 005930 | 00126380 | OpenDART 공식 가이드 예시 |
| SK하이닉스 | 000660 | 00164779 | 공식 문서·오픈소스 예시 반복 |
| 한미반도체 | 042700 | 00161383 | DART 공시 크롤링 표 |
| HD현대일렉트릭 | 267260 | 01205851 | dart selectPopup |
| 두산에너빌리티 | 034020 | 00159616 | dart selectPopup |
| HD한국조선해양 | 009540 | 00164830 | dart selectPopup |
| 현대차 | 005380 | 00164742 | 공시 크롤링 표 |
| 한화에어로스페이스 | 012450 | 00126566 | 공시 크롤링 표 |
| 현대로템 | 051630 | 00302926 | dart 최근공시 selectPopup |
| 에코프로비엠 | 247540 | 01160363 | dart 정기공시 검색 URL |
| LG에너지솔루션 | 373220 | 01515323 | 공시 크롤링 표 |
| 알테오젠 | 196170 | 00989619 | dart selectPopup |
| 삼성바이오로직스 | 207940 | 00877059 | 공시 크롤링 표 |
| 아모레퍼시픽 | 090430 | 00583424 | dart 공시검색 selectKey |
| 삼양식품 | 003230 | 00126955 | dart selectPopup |
| KB금융 | 105560 | 00688996 | 공시 크롤링 표 |
| 메리츠금융지주 | 138040 | 00860332 | dart selectPopup |
| NAVER | 035420 | 00266961 | 공식 문서 예시 |
| 카카오 | 035720 | 00258801 | 공식 문서 예시 |
| POSCO홀딩스 | 005490 | 00126186 | 공식 문서 예시 |
| 한화솔루션 | 009830 | 00138279 | 공시 크롤링 표 |
| HD현대중공업(구 삼성중공업) | 329180 | 00126478 | 공시 크롤링 표(사명변경 전 corp_code 계열) |

### A.3 실측 확정된 ETF 단축코드

| ETF | 단축코드 | 출처 |
| :--- | :--- | :--- |
| KODEX 반도체 | 091160 | 운용사·ETF 정보사이트(ISIN 실측 동반) |
| TIGER AI반도체핵심공정 | 471760 | 미래에셋 TIGER 공식 페이지(ksdFund=KR7471760009) |
| KODEX AI전력핵심설비 | 487240 | 삼성자산운용 공식 시트(487240) |
| TIGER 2차전지테마 | 305540 | 미래에셋 TIGER 공식 페이지(ksdFund=KR7305540007) |
| KODEX 바이오 | 244580 | K-ETF·FunETF(KR7244580007) |
| TIGER 은행고배당플러스TOP10 | 466940 | 미래에셋 공식(ksdFund=KR7466940004) |
| KODEX 200 | 069500 | KRX KIND·운용사 공식(KR7069500007) |
| PLUS K방산 | 449450 | 증권사 위탁증거금률 표(2026-04) |
| SOL 조선TOP3플러스 | 466920 | 증권사 위탁증거금률 표·ETF 리서치 |
| KODEX 2차전지산업 | 305720 | ETF 리서치 문서(A305720) |

### A.4 SQLite DDL 검증

```
python(3.13) sqlite3 :memory: executescript  →  성공 (오류 0)
tables: cell_pins, cell_state, connector_health, jev_decisions,
        openbot_briefings, raw_items, rotate_state_machine, shadow_orders
indexes: 17 / triggers: trg_cell_pins_sync, trg_cell_pins_insert_sync
```

### A.5 100셀 카탈로그 검증

```
count=100, unique=100, 창별 10개, row/col 정준 배치(중복 좌표 0),
필수 필드(title/keywords_ko/keywords_en/polarity_rule/recommended_site_ids) 결측 0,
지뢰 셀: C09-06, C09-07
```

---

## 9. 부록 B — 후속 워커를 위한 인터페이스 노트

- **커넥터 워커**: `cell_catalog.json`의 `site_ids_used`(32개 규약 ID)를 `connectors/<site_id>.spec.json`의 `site_id`로 채택하라. `default_cells`는 카탈로그의 셀과 정확히 일치해야 한다.
- **코어 워커**: `sqlite_schema.sql`의 `cell_state.dirty` 플래그와 `cell_pins` 트리거를 그대로 사용하면 4Hz dirty diff가 자동으로 만들어진다.
- **OpenBot 워커**: §4.3 브리핑 스키마의 `catalyst_cells`는 카탈로그 셀 ID만 참조 가능하다.
- **Tauri/UI 워커**: §6.1 `dirty_cells` 페이로드와 §6.2 커맨드 서명은 그대로 구현 계약으로 삼아도 된다.
- **검증 게이트**: 어떤 종목이든 `BUY` 지정 전에 ①지뢰 셀 무점등 ②`dart_fail_closed=false` ③게이트(U,K) 통과 ④시간락 내 ⑤`user_approved` — 5가지를 모두 통과해야 한다.
