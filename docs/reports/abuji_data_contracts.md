# 아부지 데이터 계약 보고서 — abuji_data_contracts (v1.1 · 100% 읽기 전용 추천 조종석)

> 작성: 아부지 워커(데이터 모델·100셀·종목매핑·IPC 계약 담당)
> **소유자 확정 (2026-11-27): 자동매매 및 앱 내 주문 실행은 일체 하지 않는다. 실제 주문은 사용자가 직접 수행하며,
> 앱이 하는 것은 추천 종목 제시(근거·참고 가격대·보유/관심 종목 리스크 감시)까지만이다.**
> 산출물: `config/cell_catalog.json`(100셀), `config/ticker_cell_map.json`(종목 31 + ETF 10),
> `config/sqlite_schema.sql`(8테이블·18인덱스·2트리거), 본 문서.
> 근거: `docs/radial_intelligence_trading_design.md` v2.0, `connectors/route_schema.json`,
> `specs/tossinvest/overview.md`(2026-11 웹 최신 스펙 재검증).
> **v1.0 → v1.1 변경**: 주문 실행 계약 전량 제거(구 v1.0 주문 시뮬레이션 테이블, 주문 제출 커맨드,
> OCO/ROTATE 주문 실행·상태 머신) → 읽기 전용 추천 스키마(`recommended_picks`,
> `user_watchlist_holdings`)와 읽기/추천/감시 전용 IPC로 대체.

---

## 0. 요약 (한눈에)

| 항목 | 값 |
| :--- | :--- |
| 앱 스코프 | **100% 읽기 전용 추천 조종석** — 주문 생성·전송·실행 기능 일체 없음 (소유자 결정) |
| 100셀 정의 | `C01-01`~`C10-10` 정확히 100개, 창당 row 0 = 셀 01~05, row 1 = 셀 06~10 |
| 지뢰/차단 셀 | `C09-06`(유증·CB·BW), `C09-07`(관리·감사의견) — `is_mine_shield: true` |
| 종목/ETF 매핑 | 국내 대표주 31종목(요구 20+) + 거래세 0% 섹터 ETF 10종(요구 8+), 총 41 |
| SQLite | WAL + busy_timeout 5000, 6필수 테이블 + `connector_health` + 추천/감시 2테이블 |
| IPC | `cockpit:tick`(≤4Hz dirty-cell diff), `get_recommended_picks`, `trace_ticker`, `set_cell_pin`, `set_focus_holding`, `upsert_watchlist_holding` — **주문 제출 커맨드 없음** |
| 실제 주문 | 사용자가 토스증권 앱 등에서 직접 수행. 앱은 참고 진입가/목표가/손절가 가이드만 표출 |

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
  - `C09-06` 유상증자·CB·BW 공시 수신 → 해당 종목 추천 생성 즉시 차단 + `cell_state.is_mine=1` 점등.
  - `C09-07` 관리종목·감사의견 부적적 → 유니버스 영구 차단.
  - 차단 후 재개는 사용자의 명시적 `set_cell_pin` 재가중 또는 새 공시(정정·해제)로만.

---

## 2. 종목·ETF 역매핑 (`config/ticker_cell_map.json`)

### 2.1 데이터 신뢰도 등급

| 등급 | 의미 | 해당 항목 |
| :--- | :--- | :--- |
| `verified` | 실측 데이터(웹 문서·공시 시스템)로 코드/번호 확정 | 삼성전자, SK하이닉스, 한미반도체, HD현대일렉트릭, 두산에너빌리티, HD한국조선해양, 현대차, 한화에어로스페이스, 현대로템, 에코프로비엠, LG에너지솔루션, 알테오젠, 삼성바이오로직스, 아모레퍼시픽, 삼양식품, KB금융, 메리츠금융지주, NAVER, 카카오, POSCO홀딩스, 삼성전자우(부분), KODEX 반도체, TIGER AI반도체핵심공정, KODEX AI전력핵심설비, TIGER 2차전지테마, KODEX 바이오, TIGER 은행고배당플러스TOP10, KODEX 200 |
| `hint_recheck` | 단축코드 확정, corp_code는 런타임 `CORPCODE.xml` 1회 재대조 권장 | 포스코퓨처엠, LS ELECTRIC, DB하이텍, 효성중공업, LS, 대한전선, 한화솔루션, SK텔레콤(단축코드 017670 주의), HD현대중공업, CJ ENM, PLUS K방산, SOL 조선TOP3플러스, KODEX 2차전지산업 |

`hint_recheck` 항목은 **계약상 '확정'이 아니라 '힌트'**다. 런타임이 최초 부팅 시 DART `corpCode.xml`(ZIP/XML)을 1회 다운로드해 `stock_code → corp_code` 대조표를 구축하고, 불일치 항목은 Fail-Closed로 추천 생성에서 제외한다.

### 2.2 ISIN(표준코드) 규칙

- 국내 상장 증권 ISIN = `KR7` + 6자리 단축코드 + `00` + 체크디지트(Luhn).
- 체크디지트 계산식은 8개 실측 ISIN(삼성전자 `KR7005930003`, KODEX 200 `KR7069500007` 등)으로 검증했다.
- 따라서 **단축코드가 확정된 항목의 ISIN은 규칙적으로 산출 가능**하며, 실측 확인된 것과 계산한 것을 `note`에 구분해 두었다.

### 2.3 우선주 처리 (삼성전자우 사례)

- DART `corpCode.xml`의 `stock_code` 목록에는 우선주 114종목이 누락될 수 있다(2026-10 대조 기준, 우선주 연결률 0%).
- 계약: 우선주는 **보통주와 `corp_code`를 공유**하되, stock_code 매칭 실패를 '차단'이 아니라 '확인 필요' 상태로 두고 수동 확인 전 추천 생성 금지.

### 2.4 위험 셀 감시 (set_focus_holding / watchlist 연동)

보유·관심 종목 등록 시 `risk_cells`에 경계 테두리(§4 ③)를 표시한다. 대표 조합:

| 종목 유형 | 핵심 감시 셀 |
| :--- | :--- |
| 전 수출주 공통 | `C01-03`(환율), `C02-04`(미 관세·USTR) |
| 반도체 | `C02-08`(희토류 통제), `C02-03`(미-중) |
| 방산/조선 | `C02-01`(중동), `C02-04`, `C04-08`(구리) |
| 2차전지 | `C06-01`(리튬), `C06-02`(EV 보조금) |
| 바이오 | `C07-01`(FDA/임상), `C09-06`(CB 지뢰 — 알테오젠·카카오·효성중공업·한화솔루션) |

---

## 3. SQLite WAL 스키마 (`config/sqlite_schema.sql`, v1.1)

- **PRAGMA**: `journal_mode=WAL`, `busy_timeout=5000`(§5.6-2), `synchronous=NORMAL`, `foreign_keys=ON`.
- **단일 쓰기 액터**: `crates/cockpit-core`만 쓴다. OpenBot은 `data/openbot/*.json` 원자적 드롭만 수행(§5.6-2).
- **8테이블 / 18인덱스 / 2트리거** — Python sqlite3 메모리 DB로 `executescript` 검증 완료(오류 0).
- **v1.0에서 제거된 테이블**: `shadow_orders`(주문 시뮬레이션), `rotate_state_machine`(주문 실행 상태 머신) — 앱 내 주문 실행 스코프 제외에 따라 삭제.
- **v1.1에서 추가된 읽기 전용 테이블**:
  - `recommended_picks`: 오늘의 추천 종목 #1~#3. 근거 셀(`trace_cells`), 참고 진입가/목표가/손절가 가이드, Jev 판정 참조, 당일 전진 채점(`forward_score`, `scored_result`) 보관. `pick_date + rank_no` 유니크, `status`는 `PROPOSED → ACTIVE → LOCKED → EXPIRED → SCORED` 흐름(15:10 잠금 = LOCKED, 15:20 당일 완결 = EXPIRED, 15:35 채점 = SCORED).
  - `user_watchlist_holdings`: 사용자가 직접 수동 등록한 보유(`HOLDING`)/관심(`WATCH`) 종목. 취약 위험 셀 감시(`risk_cells`, `alert_level NONE→WATCH→WARN→ALERT`)와 교체 추천 경보(`replace_hint_jev_id`)용. **앱이 종목을 임의 등록하지 않는다.**
- `jev_decisions`의 가격 필드는 `entry_price_guide`/`take_profit_guide`/`stop_loss_guide`로 이름을 바꿔 **주문 파라미터가 아닌 참고 가이드**임을 명시했다.
- `cell_state.w_pin`은 `cell_pins`와 트리거로 동기화되며, Pin/Mute 변경 시 `dirty=1`로 마킹해 다음 4Hz 틱에 반영된다.
- `connector_health.dart_fail_closed`가 1이면 신규 `BUY` 추천 생성이 중단된다(§5.6-3).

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
  "schema_version": "1.1.0",
  "briefing_date": "20261127",
  "generated_at_kst": "2026-11-27T07:10:00+09:00",
  "candidates": [
    {
      "ticker": "042700",
      "name_ko": "한미반도체",
      "thesis_ko": "HBM 테스터 수주 증가 + 목표가 상향 3건",
      "catalyst_cells": ["C03-02", "C09-09", "C10-07"],
      "entry_price_guide": 150000,
      "take_profit_guide": 165000,
      "stop_loss_guide": 142000,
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
- `entry_price_guide` 등 가격 필드는 **사용자가 직접 주문할 때 참고하는 가이드**이며, 앱이 주문을 만들거나 보내는 데 쓰이지 않는다.
- `catalyst_cells`는 반드시 `cell_catalog.json`에 존재하는 `cell_id`여야 한다(런타임 검증).

---

## 5. Jev 판정 입출력 계약 (추천 전용)

### 5.1 액션 6종

`BUY` · `SELL` · `HOLD` · `NEUTRAL` · `ROTATE` · `RISK_OFF`

**모든 액션은 '추천/판정'이며 주문을 생성하지 않는다.** `BUY`는 "오늘 매수 고려 추천", `SELL`은 "청산 검토 경보", `ROTATE`는 "갈아타기 고려 추천(거래세 0% 섹터 ETF 또는 시총 1조+ 대장주 대상)", `RISK_OFF`는 "전면 현금화 검토 경보"로 사용자에게 표출한다.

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
  "watchlist": [
    { "ticker": "005930", "kind": "HOLDING", "risk_cells_alerting": ["C01-03"] }
  ],
  "pinned_weights": { "C03-02": 2.0, "C02-04": 0.0 },
  "briefing_ref": { "briefing_date": "20261127", "payload_sha256": "..." }
}
```

- 게이트: Phase 1 `SHADOW` 기본 `U >= 2, K >= 2`, 실전 `LIVE` 기본 `U >= 4, K >= 2` (또는 공식 공시 1 + 독립 언론 2 이상).
- `dart_fail_closed=true`(DART 정상 갱신 60초 초과)이면 신규 `BUY`/`ROTATE` 추천 생성이 중단된다.

### 5.3 출력 (Jev → 엔진/중앙 창 = recommended_picks 기록)

```json
{
  "jev_id": 12345,
  "ts_kst": "2026-11-27T10:32:01+09:00",
  "action": "BUY",
  "ticker": "042700",
  "rank_no": 1,
  "target_cell": "C09-02",
  "trace_cells": ["C03-02", "C09-02", "C10-06"],
  "confidence": 0.78,
  "reason_ko": "HBM 계약가 상승(C03-02) + 공급계약 공시(C09-02) + 체결강도 130%(C10-06) 공명. 지뢰 셀 무점등.",
  "entry_price_guide": 150500,
  "take_profit_guide": 166000,
  "stop_loss_guide": 144000,
  "guard": {
    "mine_cells_clear": true,
    "dart_fresh": true,
    "gate_passed": true,
    "within_time_lock": true,
    "recommendation_only": true
  }
}
```

- 출력은 `recommended_picks`에 기록되어 중앙 창에 표출된다. **어떤 액션도 주문 객체를 만들지 않고, 어떤 경로로도 증권사 API에 전송되지 않는다.**

### 5.4 액션별 의미와 제약 (전부 표출 전용)

| 액션 | 사용자에게 보이는 의미 | 필수 가드 |
| :--- | :--- | :--- |
| `BUY` | 오늘 매수 고려 추천(#1~#3) | 지뢰 셀 무점등 + DART 신선 + 게이트 통과 + 15:10 전 |
| `SELL` | 보유 종목 청산 검토 경보 | 15:20 전, watchlist에 등록된 보유 종목만 |
| `HOLD` | 신호 유지, 신규 진입 재고 | — |
| `NEUTRAL` | 근거 부족, 중앙 창 무표출 | — |
| `ROTATE` | 갈아타기 고려 추천 (거래세 0% 섹터 ETF 또는 시총 1조+ 대장주) | 교체 대상 후보 2종(보유→후보) 표출 |
| `RISK_OFF` | 전면 현금화 검토 경보 | `C01-08`/`C02-01`/`C04-04` 등 시스템 위험 셀 점등, 15:20 전 정리 안내 |

---

## 6. Tauri v2 IPC 계약 (읽기/추천/감시 전용)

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
  "watchlist_alert": { "ticker": "005930", "risk_cell": "C01-03", "level": "WARN" },
  "picks_ref": { "pick_date": "20261127", "top_rank": 1, "jev_action": "BUY" }
}
```

### 6.2 커맨드 (UI → 코어) — 주문 제출 커맨드는 존재하지 않는다

| 커맨드 | 인자 | 반환 | 계약 |
| :--- | :--- | :--- | :--- |
| `get_recommended_picks` | `pick_date: string(YYYYMMDD)` | `{ok, picks: [{rank_no, ticker, name_ko, jev_action, trace_cells, catalyst_summary_ko, entry_price_guide, take_profit_guide, stop_loss_guide, confidence, status, forward_score}]}` | 오늘의 추천 종목 #1~#3 + 근거 셀 + 참고 가격대 가이드 + 전진 채점 결과 조회(읽기 전용) |
| `trace_ticker` | `code: string(6자리)` | `{ok, ticker, cause_cells: ["C03-01","C09-02","C10-06"], flows: [{from_cell, weight, speed_ms}]}` | 해당 종목을 밀어 올린 원인 셀 역추적(§4 ②). 배경 디밍 + Bezier 흐름선 데이터 반환 |
| `set_cell_pin` | `cell_id: string`, `weight: 0.0\|1.0\|2.0` | `{ok, cell_id, w_pin}` | `cell_pins` upsert → 트리거가 `cell_state` 가중치·dirty 동기화 → 중앙 추천 즉시 재계산(§4 ④) |
| `set_focus_holding` | `code: string(6자리) \| null` | `{ok, ticker, risk_cells: ["C01-03","C02-04","C09-08"]}` | `ticker_cell_map.json`의 `risk_cells` 반환 + `cell_state.focus_tickers` 갱신(§4 ③) |
| `upsert_watchlist_holding` | `{ticker, name_ko, kind: "HOLDING"\|"WATCH", quantity?, avg_price?, notes?}` | `{ok, id, risk_cells, alert_level}` | 사용자 수동 등록/수정. `user_watchlist_holdings`에 기록되고 위험 셀 감시 대상이 된다. 삭제는 `active=0` 처리 |
| `remove_watchlist_holding` | `id: number` | `{ok, id, active: 0}` | 사용자 수동 삭제(소프트 삭제) |
| `get_watchlist` | 없음 | `{ok, holdings: [{id, ticker, name_ko, kind, quantity, avg_price, risk_cells, alert_level, last_alert_cell, replace_hint}]}` | 보유/관심 종목 + 현재 경보 수준 조회 |

### 6.3 오류 코드

| 코드 | 의미 |
| :--- | :--- |
| `cell_not_found` | `cell_id`가 카탈로그에 없음 |
| `invalid_weight` | weight가 {0.0, 1.0, 2.0} 이외 |
| `ticker_not_mapped` | 단축코드가 `ticker_cell_map.json`에 없음 |
| `time_lock_violation` | 15:10 신규 추천 잠금 / 15:20 당일 완결 위반 |
| `dart_fail_closed` | DART 60초 게이트 미통과 |
| `mine_cell_triggered` | C09-06/C09-07 지뢰 점등 중 |
| `watchlist_duplicate` | 동일 ticker+kind 등록 중복 |
| `order_submission_disabled` | 주문 제출 시도 — **이 앱에는 주문 커맨드가 존재하지 않음(정적 차단)** |

---

## 7. 앱 기능 가능/조건부/불가 정리 (v1.1)

### 7.0 스코프 선언 (소유자 결정)

> **자동매매·앱 내 주문 실행: 소유자 결정으로 스코프 제외 — 100% 읽기 전용 추천 조종석.**
> 앱은 추천 종목 제시(근거·참고 가격대·보유/관심 종목 리스크 감시)까지만 하며, 주문 생성·정정·취소·전송 기능을 UI·IPC·DB 어느 계층에도 두지 않는다. 실제 주문은 사용자가 토스증권 앱 등 외부에서 직접 수행한다.

### 7.1 되는 것 (가능)

| 기능 | 근거 |
| :--- | :--- |
| **추천 종목 제시** — 오늘의 추천 #1~#3 + 근거 셀 + 참고 진입가/목표가/손절가 가이드 | `recommended_picks` 테이블 + `get_recommended_picks`, 설계서 §6 타임라인 |
| **역추적(TRACE FLOW)** — 종목 클릭 → 원인 셀 점등 | `trace_ticker` (§4 ②) |
| **100셀 실시간 히트맵** | `cockpit:tick` ≤4Hz dirty diff + `cell_state` |
| **보유/관심 종목 리스크 감시** — 취약 위험 셀 경계 테두리 + 경보 | `user_watchlist_holdings` + `set_focus_holding`/`upsert_watchlist_holding`(§4 ③) |
| **교체 추천 경보** — 위험 셀 점등 중인 보유 종목에 갈아타기 고려 후보 표출 | `alert_level` + `replace_hint_jev_id` |
| **Pin/Mute 즉시 재계산** | `set_cell_pin` + 트리거 동기화(§4 ④) |
| **Jev 당일 전진 채점(Forward Scoring)** | `recommended_picks.forward_score`/`scored_result`, 15:35 기록(§6) |
| **DART 60초 Fail-Closed** — DART 정상 갱신 60초 초과 시 신규 BUY 추천 중단 | `connector_health.dart_fail_closed`(§5.6-3), 일 10,000건 한도 보호 |
| **KST 15:20 EOD Flat 타임락** | 15:10 신규 추천 잠금(`LOCKED`), 15:18 정리 안내, 15:20 당일 완결(`EXPIRED`), 15:35 채점(`SCORED`)(§6) |
| **시세 참고 정보** — 공식 API 시세·수급 데이터를 읽어 표출(조건 충족 시) | 토스 Open API OAuth 토큰 필요(§7.2) |

### 7.2 조건부 (조건 충족 시에만)

| 기능 | 조건 |
| :--- | :--- |
| 토스 공식 시세·수급 데이터 표출 | 토스 WTS에서 `client_id`·`client_secret` 발급 + **허용 IP 등록**(미등록 시 403). 시세·종목 정보 카테고리는 OAuth 토큰만으로 호출 가능 |
| 토스 WS 실시간 시세 | `wss://openapi-ws.tossinvest.com/ws/v1` + Bearer 토큰. **계정당 동시 연결 2개 한도**, **180초 무수신 시 연결 종료** → 60초 간격 PING 필수 |
| DART 공시 표출 | Open DART API 키(무료), 60초 Fail-Closed 게이트 준수 |
| NXT 장전 데이터 참고 | NXT 대안거래 세션별 시간 확인 — `GET /api/v1/market-calendar/KR`로 세션 시간을 런타임에 읽어 사용 |

### 7.3 안 되는 것 (불가 / 금지)

| 항목 | 이유 |
| :--- | :--- |
| **자동매매·앱 내 주문 실행** | **소유자 결정으로 스코프 제외.** 주문 생성·정정·취소·전송 계약·커맨드·테이블이 존재하지 않음(구조적 차단). 100% 읽기 전용 추천 조종석 |
| **1클릭 주문(사용자 승인 포함)** | 구 v1.0의 주문 제출·실행 계약 전량 제거. 주문은 사용자가 외부(토스증권 앱 등)에서 직접 수행 |
| **OCO·조건주문 등록/실행** | 앱 스코프 제외. 참고 목표가/손절가 가이드 표출만 제공 |
| **ROTATE 자동 실행·상태 머신** | v1.0의 `rotate_state_machine` 제거. ROTATE는 "갈아타기 고려 추천" 표출 전용 |
| **토스 공식 모의투자** | 토스 OpenAPI에 모의투자 환경 제공 없음 → 당일 전진 채점(Forward Scoring)으로 성과 검증(§5, §6) |
| **토스 비공개 웹 스크래핑** | 금지(합법적 공식 API·공개 RSS·공식 WS만 사용) |
| **로그인·유료 페이월·봇차단 우회** | 금지. 커넥터는 `feasibility: READY_*` 사이트만 사용 |
| **오버나잇 보유 권유** | 당일 완결 원칙(15:20 이전 정리 안내, 오버나잇 0%) |
| **지뢰 종목 추천** | 유증/CB/BW 공시(C09-06), 관리·감사의견(C09-07) 점등 중 추천 생성 차단 |
| **OpenBot의 SQLite 직접 쓰기** | SQLITE_BUSY 방지 — JSON 브리지 원자적 드롭만 허용(§5.6-2) |
| **100셀 전체 매 틱 전송** | GPU/IPC 부하 — dirty-cell diff만(§5.6-5) |
| **100셀 개별 blur()** | 블러는 창 프레임 10 + 중앙 허브 = 11개에만 적용(§5.6-5) |

---

## 8. 부록 A — 코드 검증 근거 로그 (2026-11-27)

### A.1 ISIN 체크디지트 알고리즘 검증

Luhn(모듈러스 10) 계산을 실측 ISIN 8종으로 검증 — 전부 일치:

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

### A.4 SQLite DDL 검증 (v1.1)

```
python(3.13) sqlite3 :memory: executescript  →  성공 (오류 0)
tables: cell_pins, cell_state, connector_health, jev_decisions,
        openbot_briefings, raw_items, recommended_picks, user_watchlist_holdings
indexes: 18 / triggers: trg_cell_pins_sync, trg_cell_pins_insert_sync
(제거 확인: shadow_orders, rotate_state_machine — 주문 실행 스코프 제외)
```

### A.5 100셀 카탈로그 검증

```
count=100, unique=100, 창별 10개, row/col 정준 배치(중복 좌표 0),
필수 필드(title/keywords_ko/keywords_en/polarity_rule/recommended_site_ids) 결측 0,
지뢰 셀: C09-06, C09-07
```

---

## 9. 부록 B — 후속 워커를 위한 인터페이스 노트 (v1.1)

- **커넥터 워커**: `cell_catalog.json`의 `site_ids_used`(32개 규약 ID)를 `connectors/<site_id>.spec.json`의 `site_id`로 채택하라. `default_cells`는 카탈로그의 셀과 정확히 일치해야 한다.
- **코어 워커**: `sqlite_schema.sql` v1.1의 `recommended_picks`·`user_watchlist_holdings`와 `cell_state.dirty` 플래그·`cell_pins` 트리거를 그대로 사용하라. **주문 관련 테이블/로직을 추가하지 않는다.**
- **OpenBot 워커**: §4.3 브리핑 스키마의 `catalyst_cells`는 카탈로그 셀 ID만 참조 가능하다. 가격 필드는 `_guide` 접미 규약을 유지한다.
- **Tauri/UI 워커**: §6.1 `dirty_cells` 페이로드와 §6.2 커맨드 서명은 그대로 구현 계약으로 삼아도 된다. **주문 버튼·주문 모달·주문 뮤테이션 커맨드를 UI에 만들지 않는다** — 추천 카드의 "토스에서 직접 주문하기" 외부 딥링크 안내(선택)까지만 허용된다.
- **검증 게이트**: 어떤 종목이든 `recommended_picks`에 기록되기 전에 ①지뢰 셀 무점등 ②`dart_fail_closed=false` ③게이트(U,K) 통과 ④시간락 내 — 4가지를 모두 통과해야 한다(주문 승인 항목은 스코프 제외로 삭제).
