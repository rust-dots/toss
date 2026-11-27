# Radial Intelligence Trading Cockpit — Phase 0 REA 최단 루트 및 가능/불가능 종합 보고서

> **기준일**: 2026-11-27 KST  
> **프로젝트 루트**: `C:\Users\권을\Documents\toss`  
> **단일 진실 공급원(SSoT)**: `connectors/registry.json` · `config/cell_catalog.json` · `config/ticker_cell_map.json` · `config/sqlite_schema.sql` · `config/toss_rate_limits.json`  
> **마스터 설계 기준**: `docs/radial_intelligence_trading_design.md` (v2.0)  
> **최종 검증 일시**: 2026-11-27 (Node `verify_routes.mjs --strict-100cells` exit 0 · `audit_rea_evidence.mjs` exit 0 · `cargo test --workspace` 61/61 passed · `cargo clippy` exit 0)

---

## 1. 최상위 아키텍처 원칙 — 100% 읽기 전용 추천 조종석 (Zero Order Surface)

소유자 확정 지침(2026-11-27):

> **"자동매매는 하지 않는다. 실제 주문은 사용자가 직접 수행하며, 앱이 하는 것은 추천 종목 제시까지만이다."**

이에 따라 Phase 0에서 확정·검증한 모든 커넥터, 데이터베이스 스키마, IPC 계약, Rust 코어는 **100% 읽기 전용 추천 조종석(Zero Order Surface)** 으로 통일되었다.

- **앱의 책임 범위**: 10×10 방사형 히트맵 실시간 수렴 분석 → 오늘의 추천 후보 #1~#3(`recommended_picks`, 근거 셀 `trace_cells` · 참고 진입가/목표가/손절가 `*_guide` 포함) 제시 → 사용자 수동 등록 보유/관심 종목(`user_watchlist_holdings`) 위험 셀 경보(`NONE → WATCH → WARN → ALERT`) → 15:10 추천 잠금 / 15:20 당일 완결 / 15:35 전진 채점.
- **영구 제외 범위**: 앱 내 주문 생성·정정·취소 API(`POST /api/v1/orders`, `/modify`, `/cancel`, `POST/DELETE /api/v1/conditional-orders`), 주문/자산 조회 경로(`/orders*`, `/conditional-orders*`, `/transactions`, `/buying-power`, `/sellable-quantity`, `/commissions`), WebSocket 주문 이벤트 채널(`realtime-order`, `realtime-conditional-order`), 로컬 가주문 테이블(`shadow_orders`) 및 `1-CLICK ROTATE` 자동 실행 상태 머신.
- **자동 회귀 차단**: `scripts/verify_routes.mjs`의 `checkZeroOrderSurface()`와 `crates/cockpit-collector/tests/load_real_specs.rs`가 주문성 URL·메서드·WS 채널 혼입 시 즉시 실패(exit 1)하도록 강제한다.

---

## 2. 정량 검증 요약 (실측 근거)

| 검증 항목 | 도구/명령 | 실측 결과 |
|---|---|---|
| 커넥터 레지스트리 | `connectors/registry.json` (`scripts/generate_registry.mjs`) | **40개 커넥터** (`C01`~`C10` 전 창 배선) |
| 100셀 커버리지 | `node scripts/verify_routes.mjs --strict-100cells` | **100 / 100 (100%)** (`uncovered_cells: []`) |
| 스키마 계약 검증 | `connectors/route_schema.json` 대조 (Node + Rust) | **40 / 40 OK** (`schema_violations: 0`) |
| Toss OpenAPI 1:1 대조 | `specs/tossinvest/openapi.json` v1.2.31 (40 paths / 43 ops) | **20 / 20 읽기 경로 일치**, 주문 쓰기 **0건** |
| Toss AsyncAPI 1:1 대조 | `specs/tossinvest/asyncapi.json` v1.2.3 (5 channels) | **2 / 2 시세·호가 채널만 구독** (`realtime-trade`, `realtime-orderbook`) |
| Zero Order Surface | `checkZeroOrderSurface()` + Rust `load_real_specs` | **위반 0건** |
| 무키/조건부 라이브 프로브 | `verify_routes.mjs` (타임아웃 10초, 실제 네트워크 GET/POST) | 대상 26건 중 **HTTP 200 OK 24건**, `LOCAL_ONLY` 1건(`c10_shadow_feed`), `ERROR` 1건(`c08_kr_policy_press` `fsc.go.kr` 10,003ms 타임아웃) · 키 필수 `UNPROBED` 14건 |
| REA 브라우저 증거 감사 | `node scripts/audit_rea_evidence.mjs` | exit 0, `rea-evidence/REA_AUDIT_REPORT.json` 10건 감사 완료 |
| Rust 코어 & 수집기 | `cargo test --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` | **61 / 61 통과** (`cockpit-collector` 23 + `load_real_specs` 1 + `cockpit-core` 37), **경고 0건(exit 0)** |
| 종목·ETF 역매핑 | `config/ticker_cell_map.json` | 국내 대표주 **31종목** + 거래세 0% 섹터 ETF **10종** (총 41) |
| SQLite WAL 스키마 | `config/sqlite_schema.sql` (v1.1) | **8테이블 · 18인덱스 · 2트리거** (WAL, `busy_timeout=5000`) |

> **참고**: `rea-evidence/ROUTE_HEALTH_REPORT.json`의 `summary.probes_failed: 2`에는 네트워크 타임아웃 1건(`c08_kr_policy_press`)과 함께 `LOCAL_ONLY` 상태인 `c10_shadow_feed` 1건이 합산되어 있으며(`probes_local: 1`), 실제 HTTP 프로브 오류는 `c08_kr_policy_press` 1건이다.

---

## 3. 8-에이전트 역할 통합 현황

| 에이전트 | 담당 영역 | 주요 산출물 |
|---|---|---|
| **가을이 (Coordinator)** | 총괄, REA 기본 캡처(5종), `main` 병합, 100셀 보완, SSoT/보고서 통합, QA 마무리 | `connectors/registry.json`, `docs/FEASIBILITY_AND_SHORTEST_ROUTE.md`, `load_real_specs.rs` |
| **수민** | C01(매크로·금리·환율) · C02(지정학·국방·통상) | `c01_*.spec.json`(8), `c02_*.spec.json`(8), `docs/reports/sumin_c01_c02_feasibility.md` |
| **성영** | C03(AI·반도체) · C04(에너지) · C05(조선·해운·자동차·로봇) · C06(2차전지·화학) | `c03~c06_*.spec.json`(9), `docs/reports/seongyeong_c03_c06_feasibility.md` |
| **종환** | C07(바이오·소비) · C08(금융·밸류업·정책) · C09(공시·속보) | `c07~c09_*.spec.json`(12), `docs/reports/jonghwan_c07_c09_feasibility.md` |
| **엄마** | C10(토스증권 Open API READ-ONLY 계약 · TPS · 한계 N1~N17) | `c10_*.spec.json`(3), `config/toss_rate_limits.json`, `docs/reports/eomma_c10_toss_feasibility.md` |
| **아부지** | 100셀 카탈로그 · 41종목/ETF 역매핑 · SQLite WAL v1.1 · IPC 계약 | `config/cell_catalog.json`, `config/ticker_cell_map.json`, `config/sqlite_schema.sql`, `docs/reports/abuji_data_contracts.md` |
| **영인** | Rust 코어(히트맵/중복제거/60초 게이트/WAL DB) + 수집기(로더/토큰버킷/Fetcher) | `Cargo.toml`, `crates/cockpit-core/`, `crates/cockpit-collector/`, `docs/reports/yeongin_core_scaffold.md` |
| **영아** | REA 증거 감사기 + `verify_routes.mjs` (Zero Order Surface / 100셀 / 프로브) | `scripts/audit_rea_evidence.mjs`, `scripts/verify_routes.mjs`, `docs/reports/yeonga_qa_matrix.md` |

---

## 4. Tier 0~3 최단 루트 아키텍처 & REA 실증 핵심 발견

```
[T0_OFFICIAL_REST / WS (18개)]  ── 공식 REST/WS API (키 불필요 6개 + 무료 키 9개 + 토스 키 2개 + SEC UA 1개)
        │
[T1_OFFICIAL_FEED (11개)]       ── 공식 무료 RSS · CSV · GDELT 15분 벌크 (전부 무키 200 OK)
        │
[T2_REA_PUBLIC_XHR (8개)]       ── REA 브라우저 캡처로 복원한 공개 XHR·POST·SSR HTML (SCFI JSON, KRX KIND POST, TrendForce 등)
        │
[T3_FALLBACK (3개)]             ── Google News RSS / 관세청 HS+뉴스 결합 / 로컬 Shadow 시세 피드
```

### REA 브라우저 캡처로 해결·확인한 핵심 난제 (`rea-evidence/`)
1. **KRX KIND 당일 공시 (`krx_kind.evidence.json` + `c09_krx_kind_today`)**:
   - 브라우저 XHR `request-91/92`의 base64 POST 본문(246 bytes, `method=searchTodayDisclosureSub&todayFlag=Y&selDate=...`)을 복원했다.
   - 페이지 내 Akamai BMP 텔레메트리(`/g929pR4Se0fGNAy3MA/...`)가 존재하나, 캡처된 본문 그대로 직접 `POST` 시 쿠키/센서 없이 **200 OK(149~154ms, 공시 15행 HTML, EUC-KR/CP949)** 로 동작함을 실증했다. 고빈도 호출 차단을 피하기 위해 `token_bucket_per_min: 3` + `poll_sec: 20`으로 제한한다.
2. **상하이 컨테이너 운임지수 SCFI (`sse_scfi.evidence.json` + `c05_sse_scfi`)**:
   - 페이지 내부에서 `/islogin` 및 인증 폼 신호가 관측되었으나, REA가 포착한 공개 JSON 엔드포인트 `GET https://en.sse.net.cn/currentIndex?indexName=scfi`가 비로그인 상태에서 **200 OK (391ms, 6.6KB JSON, `lineDataList[21]`)** 로 응답함을 재확인했다(`ccfi`/`cbfi`도 200 OK; `bdi`/`qbpi`는 서버 `500`).
3. **대한민국 정책브리핑·금융위·기재부 (`korea_gov_press.evidence.json`, `jonghwan_kr_finance_press.evidence.json`)**:
   - `korea.kr/rss/rssIndex.do`는 HTTP 200을 반환하지만 DOM `<title>`이 `정책브리핑 - Error`인 소프트 에러로 판명되어 폐기하고, 실 HTML 목록(`korea.kr/briefing/pressReleaseList.do`, **200 OK / 181ms**)과 네이버 뉴스 API 폴백으로 전환했다.
   - 금융위 구 RSS(`/rss/press`) 역시 soft-404로 확인되어 실제 SSR 목록 `fsc.go.kr/no010101`로 교체했으나, 국내 공공기관 망 지연 시 10초 타임아웃(`10003ms`)이 발생할 수 있어 `CONDITIONAL` + 네이버 뉴스 API 이중화를 유지한다.
4. **TrendForce 반도체 가격 뉴스 (`trendforce.evidence.json` + `c03_trendforce`)**:
   - `/presscenter/news`에 invisible reCAPTCHA가 탑재되어 있고 `/rss`는 404, Substack은 빈 피드임을 확인했다. reCAPTCHA 영역(구독 폼 등)에는 일절 접근하지 않고, 서버 렌더링 HTML 기사 목록 5건 직접 GET 파싱(**200 OK / 280ms**) + Google News RSS 폴백을 병행한다.
5. **토스증권 개발자 포털 (`toss_dev_portal.evidence.json` + `specs/tossinvest/*`)**:
   - 포털이 `https://openapi.tossinvest.com/openapi-docs/latest/{openapi,asyncapi}.json`을 직접 fetch함을 확인하여 `openapi.json` v1.2.31(40경로/43op)과 `asyncapi.json` v1.2.3(5채널)을 1:1 계약 원본으로 고정했다.

---

## 5. 가능 / 조건부 / 불가능 (Possible / Conditional / Impossible) 완전 매트릭스

### 5.1 즉시 가능 (`READY_NO_KEY`, 20개 — API 키 없이 현재 가동 가능)

| 창 | `site_id` | 프로토콜 / Tier | 검증 수치 (`ROUTE_HEALTH_REPORT.json`) | 커버 셀 예시 및 역할 |
|---|---|---|---|---|
| C01 | `c01_fred_csv` | CSV / T1 | **200 OK · 132ms** (`DGS10`) | C01-01/02/04/08 (단일~2계열 분리 요청 필수) |
| C01 | `c01_investing_kr_rss` | RSS / T1 | **200 OK · 110ms** | C01-01/03 매크로·환율 속보 |
| C01 | `c01_upbit_ws` | WS + REST / T0 | **200 OK · 48ms** (`KRW-BTC`) | C01-09 국내 크립토 리스크 심리 |
| C01 | `c01_binance_ws` | WS + REST / T0 | **200 OK · 120ms** (`BTCUSDT`) | C01-09 글로벌 크립토 리스크 심리 |
| C02 | `c02_gdelt_v2_bulk` | CSV.zip / T1 | **200 OK · 319ms** (`lastupdate.txt`) | C02-01/02/03/05/09 (15분 벌크 ZIP 체인) |
| C02 | `c02_bbc_world_rss` | RSS / T1 | **200 OK · 180ms** | C02-01/02/07/09 글로벌 지정학 |
| C02 | `c02_aljazeera_rss` | RSS / T1 | **200 OK · 145ms** | C02-01/09 중동·호르무즈·홍해 |
| C02 | `c02_whitehouse_rss` | RSS / T1 | **200 OK · 178ms** | C02-03/04/10 백악관·행정명령 |
| C02 | `c02_ustr_rss` | RSS / T1 | **200 OK · 1700ms** (RSS XML 145ms) | C02-03/04 USTR 관세·무역 |
| C02 | `c02_korea_gov_press` | HTML / T2 | **200 OK · 181ms** | C02-05/06 정책브리핑 HTML 목록 |
| C03 | `c03_sec_edgar` | REST JSON / T0 | **200 OK · 60ms** (`NVDA CIK`) | C03-01/03/04/09/10 (`User-Agent` 연락처 포함) |
| C05 | `c05_sse_scfi` | JSON XHR / T2 | **200 OK · 391ms** | C05-04 SCFI/CCFI/CBFI 운임 지수 |
| C07 | `c07_openfda` | REST JSON / T0 | **200 OK · 645ms** | C07-01/05/06 FDA 신약·510(k) 승인 |
| C07 | `c07_clinicaltrials_v2` | REST JSON / T0 | **200 OK · 242ms** | C07-01/02/03/04/05 글로벌 임상 3상 |
| C09 | `c09_krx_kind_today` | HTML POST / T2 | **200 OK · 134ms** (직접 POST 149ms) | C09-01/03/04/05/06/07/08 KIND 공시 |
| C09 | `c09_einfomax_rss` | RSS / T1 | **200 OK · 61ms** | C09-09 연합인포맥스 속보 |
| C09 | `c09_hankyung_rss` | RSS / T1 | **200 OK · 49ms** | C05-10/C07-09/10/C08-06/C09-09 한경 RSS |
| C09 | `c09_mk_rss` | RSS / T1 | **200 OK · 52ms** | C09-09 매경 증권 RSS |
| C09 | `c09_edaily_rss` | RSS / T1 | **200 OK · 19ms** | C09-09 이데일리 RSS (`http://` 전용) |
| C10 | `c10_shadow_feed` | Local / T3 | **LOCAL_ONLY · 0ms** | C10-01~C10-10 오프라인 시세 리플레이·UI 검증용 |

### 5.2 조건부 가능 (`READY_WITH_FREE_KEY` 12 + `READY_WITH_TOSS_KEY` 2 + `CONDITIONAL` 6 = 20개)

| 구분 | `site_id` (티어) | 조건 / 실측 상태 |
|---|---|---|
| **무료 키 (12)** | `c01_fred_api`, `c01_bok_ecos`, `c01_koreaexim_fx` (T0) | 무료 API 키 발급 시 즉시 활성(엔드포인트 생존 400/200 키에러 응답 확인) |
| **무료 키 (12)** | `c02_naver_news_gov`, `c09_naver_news_api` (T0) | `NAVER_CLIENT_ID` / `SECRET` (일 25,000회). 미접근 부처·특정 테마 15셀 커버 |
| **무료 키 (12)** | `c04_eia_api` (T0) | `EIA_API_KEY` (403 `API_KEY_MISSING` JSON으로 엔드포인트 생존 확인) |
| **무료 키 (12)** | `c05_customs_10d`, `c05_customs_hs_monthly` (T0) | `DATA_GO_KR_API_KEY` + data.go.kr 활용신청(자동승인). 10일 잠정치는 10대 품목만 제공 |
| **무료 키 (12)** | `c06_battery_materials` (T3) | `DATA_GO_KR_API_KEY` 기반 관세청 HS 수출(282200/750210/850760) + 뉴스 결합 |
| **무료 키 (12)** | `c08_fsc_stock_price`, `c08_opendart_financials`, `c09_opendart_list` (T0) | `DATA_GO_KR_API_KEY` + `OPENDART_API_KEY`(일 1만건, **60초 Fail-Closed** + PER/PBR 자체 산출) |
| **토스 키 (2)** | `c10_toss_openapi_rest`, `c10_toss_openapi_ws` (T0) | `TOSS_CLIENT_ID`/`SECRET` + **허용 IP 등록** + 단일 토큰 락. 읽기 전용 20경로 + 시세·호가 2채널. C10-01(NXT 분리 불가→통합 거래대금), C10-03~05(일별 REST 폴링·저녁 확정), C10-06(체결강도→호가잔량 근사) 조건부 |
| **기술적 조건부 (6)** | `c01_yahoo_macro`, `c03_yahoo_semi`, `c04_yahoo_commodities` (T2) | **200 OK** (331ms/174ms/438ms), 단 비공식 XHR로 Chrome UA 필요·차단 시 공식 키 소스로 폴백 |
| **기술적 조건부 (6)** | `c02_google_news_geo_rss` (T3) | **200 OK** (568ms), 집계 링크·쿼리 의존으로 `trust_weight: 0.5` |
| **기술적 조건부 (6)** | `c03_trendforce` (T2) | **200 OK** (280ms), 목록 5건 SSR 파싱(reCAPTCHA 미접촉, 마크업 변경 시 Google News RSS 폴백) |
| **기술적 조건부 (6)** | `c08_kr_policy_press` (T2) | 금융위 `/no010101`·기재부 `nesdta.do` SSR 목록 확인(종환 실증 490~620ms), 이번 일괄 프로브에서는 **10초 타임아웃(`10003ms`)** — 네이버 뉴스 API 폴백 병행 |

### 5.3 불가능 · 영구 제외 (실증 기반 한계 명세)

| 분야 | 대상 | 실측 근거 / 사유 | 채택된 합법적 우회·대체 |
|---|---|---|---|
| **국내 부처/언론** | `korea.kr` RSS (`/rss/rssIndex.do`), 금융위 `/rss/press` | 200이지만 Error / soft-404 페이지 | `korea.kr/briefing/pressReleaseList.do` HTML, `fsc.go.kr/no010101` + 네이버 뉴스 API |
| **국내 부처** | 외교부(`mofa`), 기재부 구 경로(`mofe`), 국방부(`mnd`), 방사청(`dapa`), 산업부(`motie`) RSS | 무한 리다이렉트 / soft-Error / 404 | 네이버 뉴스 검색 API(`c02_naver_news_gov`) + Google News RSS |
| **해외 뉴스/지정학** | Reuters RSS (`401`), AP RSS / `commerce.gov` (`403` Cloudflare), GDELT Doc API (`429` 12.2초) | 봇 차단 · 인증 · 엄격 레이트리밋 | BBC/Al Jazeera/WhiteHouse/USTR RSS + **GDELT 15분 벌크 ZIP** + Google News RSS |
| **해운/반도체** | SSE `BDI`·`QBPI` (`500`), TrendForce `/rss` (`404`) · Substack(빈 피드 0건) | 서버 500 · 피드 미존재 | `SCFI`/`CCFI`/`CBFI` JSON + TrendForce SSR 5건 HTML + Google News RSS |
| **원자재/배터리** | 유료 LME(비회원 불가), Yahoo 리튬·코발트·니켈 선물 (`404 delisted`) | 무료 공개 현물/선물 루트 부재 | 구리/WTI/NG/금/은/곡물 Yahoo 선물 + 관세청 HS 월간 수출 + 뉴스 결합(`T3_FALLBACK`) |
| **KRX/재무** | KRX Open API 실시간 시세·PER/PBR·외국인/기관 순매수, `data.krx.co.kr` 무계정 접근 | 미제공 / 로그인 월(우회 금지) | `fnlttSinglAcntAll` + 발행주식수 자체 EPS/PER/PBR + 일별 수급은 C10 REST |
| **토스 API N1~N16** | 모의투자 계좌, KRX/NXT 분리 조회, 시간외종가 조회, 자체 속보/커뮤니티/재무 API, 실시간 수급 WS, 체결 매수/매도 구분(`aggressor`), 제3자 재배포 | 공식 스펙·FAQ 원문 미제공/금지 | Phase 1은 `c10_shadow_feed`로 대체; 뉴스·재무는 C08/C09 결합; 체결강도는 호가 잔량비 근사 |
| **주문 실행 N17** | 앱 내 자동매매, 주문/정정/취소 API, 조건주문 자동 등록, `shadow_orders` | **소유자 확정 영구 스코프 제외** | 추천 #1~#3 + 참고 가격 가이드까지만 제공하고 실제 주문은 사용자가 직접 수행 |

---

## 6. `.env` API 키 발급 체크리스트 (P0 / P1 / P2)

> 키가 `.env`에 없어도 **즉시 가능 20종**과 `c10_shadow_feed`로 Phase 1 수집·히트맵 코어·오프라인 테스트 개발은 막히지 않으며, 아래 키가 채워지는 순서대로 공식 T0 파이프라인이 순차 개방된다. (`.env`는 `.gitignore`로 커밋 차단, 템플릿은 `.env.example` 참조)

- **P0 — 실시간 국내 시세·수급 조종석 개방**
  - `TOSS_CLIENT_ID`, `TOSS_CLIENT_SECRET`: 토스증권 WTS/개발자 센터 발급 + **허용 고정 공인 IP 등록 필수**
- **P1 — 국내 공시(60초 Fail-Closed)·재무·관세·매크로 공식 T0 개방**
  - `OPENDART_API_KEY` (금융감독원 Open DART, 일 10,000건 — **신규 BUY 게이트 필수 키**)
  - `DATA_GO_KR_API_KEY` (공공데이터포털 — 금융위 주식시세 `odcloud` + 관세청 10일/월간 수출)
  - `NAVER_CLIENT_ID`, `NAVER_CLIENT_SECRET` (네이버 개발자센터 — 일 25,000회 뉴스 검색)
  - `FRED_API_KEY`, `BOK_ECOS_API_KEY`, `KEXIM_API_KEY`, `EIA_API_KEY` (각 기관 무료 발급)
  - `SEC_USER_AGENT` (`"AppName contact@domain.com"` 형식), `DEEPSEEK_API_KEY` (선택 — OpenBot 요약기 연동 시)
- **P2 — 키 불필요 (`READY_NO_KEY`, 20개)**
  - `c01_fred_csv`, `c01_investing_kr_rss`, `c01_upbit_ws`, `c01_binance_ws`, `c02_gdelt_v2_bulk`, `c02_bbc_world_rss`, `c02_aljazeera_rss`, `c02_whitehouse_rss`, `c02_ustr_rss`, `c02_korea_gov_press`, `c03_sec_edgar`, `c05_sse_scfi`, `c07_openfda`, `c07_clinicaltrials_v2`, `c09_krx_kind_today`, `c09_einfomax_rss`, `c09_hankyung_rss`, `c09_mk_rss`, `c09_edaily_rss`, `c10_shadow_feed`

---

## 7. 산출물 목록 및 Phase 1 착수 제안

### Phase 0 확정 산출물
- `connectors/*.spec.json` (40개) + `connectors/route_schema.json` + **`connectors/registry.json` (SSoT)**
- `config/{cell_catalog.json, ticker_cell_map.json, sqlite_schema.sql, toss_rate_limits.json}`
- `specs/tossinvest/{openapi.json, asyncapi.json, overview.md, faq.md, llms.txt}`
- `crates/cockpit-core/` (5모듈, 37테스트) + `crates/cockpit-collector/` (3모듈, 23유닛 + 1실스펙 통합테스트)
- `scripts/{audit_rea_evidence.mjs, verify_routes.mjs, summarize_rea_evidence.mjs, generate_registry.mjs}`
- `docs/reports/{sumin_c01_c02_feasibility,seongyeong_c03_c06_feasibility,jonghwan_c07_c09_feasibility,eomma_c10_toss_feasibility,abuji_data_contracts,yeongin_core_scaffold,yeonga_qa_matrix}.md`

### Phase 1 실행 제안 (다음 마일스톤)
1. **라이브 수집 워커 & 다중 프로토콜 파서 완성**: KRX KIND `CP949` HTML 테이블 파서, GDELT 15분 ZIP 스트리밍 파서, FRED `1~2계열` 자동 분할기, 토스 `TokenManager`(단일 토큰 뮤텍스 + WS 60초 PING/재선언) 구현.
2. **추천 파이프라인 + Shadow 리플레이**: `c10_shadow_feed`와 무키 19종 라이브 피드만으로 10×10 히트맵 + `recommended_picks`(#1~#3 + `trace_cells` + 참고 가격 가이드) + `user_watchlist_holdings` 위험 셀 감시를 로컬 End-to-End 가동.
3. **Tauri v2 다크 글라스 조종석 UI**: `cockpit:tick`(4Hz 이하 dirty-cell diff), `get_recommended_picks`, `trace_ticker`, `set_cell_pin`, `set_focus_holding`, `upsert_watchlist_holding` IPC 구현 (주문 버튼 0개 유지).
