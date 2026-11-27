# 영아 QA 매트릭스 — REA 감사 · API 키 발급 · 전체 QA 기준

> 작성: 영아 워커(8-에이전트 군단 QA·REA 감사·검증 하네스 담당) / 2026-11-27
> 대상 브랜치: `kwonyoungin11/yeonga-route-qa` (Phase 0 정보원·스키마 선행 단계)
> 도구: `node scripts/audit_rea_evidence.mjs`, `node scripts/verify_routes.mjs [--skip-live|--strict-100cells]` (Node 22, 0-의존성)

---

## 0. 최상위 원칙: 자동매매·앱 내 주문 일체 제외 — 추천 종목 제시까지만 (100% 읽기 전용)

> **소유자 확정 원칙(2026-11-27)**: 자동매매 및 앱 내 주문 실행은 일체 하지 않는다.
> 실제 주문은 사용자가 직접 수행하며, **앱이 하는 것은 추천 종목 제시까지만이다.**

이 원칙은 `verify_routes.mjs`의 **Zero Order Surface 검사**로 하네스 레벨에서 강제된다:

| 검사 대상 | 금지 | 판정 |
| :--- | :--- | :--- |
| `c10_toss_openapi_rest.spec.json` | `spec_paths`/`url`에 `/orders`, `/conditional-orders`, `/modify`, `/cancel` 주문 실행·정정·취소 경로 포함 | **즉시 exit 1** |
| `c10_toss_openapi_ws.spec.json` | `realtime-trade`, `realtime-orderbook` 외 채널(주문 이벤트 채널 `realtime-order`, `realtime-conditional-order` 등) 선언 | **즉시 exit 1** |
| POST + 주문성 URL 조합 | 주문을 전송하는 형태의 커넥터 | **즉시 exit 1** |

공식 스펙에는 주문 경로가 존재한다(`/api/v1/orders` POST, `/api/v1/orders/{orderId}/modify` POST,
`/api/v1/orders/{orderId}/cancel` POST, `/api/v1/conditional-orders` 계열). 커넥터는 이 중 **시세·호가
조회(GET) 전용 경로만** 선언해야 하며, 주문 계열 경로가 `spec_paths`에 하나라도 들어오면 하네스가
회귀로 잡아낸다. WS도 마찬가지로 시세(`realtime-trade`)·호가(`realtime-orderbook`) 관측 채널만 허용한다.

---

## 1. REA Evidence 감사 결과 (`audit_rea_evidence.mjs`)

### 1.1 이전 요약기(`summarize_rea_evidence.mjs`)의 한계와 해결

| 문제 | 원인 | 이번 감사기의 해결 |
| :--- | :--- | :--- |
| `dom_len: 2`로 찍힘 | `records[0].normalized_result.dom`(문자열 아님)만 조회 → 사실상 빈 값 | 실제 DOM은 **`records[0].normalized_result.steps[].artifacts.dom.value.text`** 에 있음(최종 step 기준 35K~142K자 정상 캡처) |
| POST 본문 미축출 | `network-content` 이벤트의 `body.content`(base64)를 디코딩하지 않음 | `body.encoding === "base64"`이면 `Buffer.from(content,'base64')`로 디코딩. base64가 아니면 `body.text` 직접 사용 |
| 바이너리 본문 오염 | gzip/deflate 본문(예: clarity.ms)을 그대로 텍스트 처리 | 제어문자 비율 > 5%면 `binary: true` + `hex_preview` 48바이트만 보존 |
| challenge 시그널 미검출 | 같은 빈 DOM을 대상으로 검색 | 진짜 DOM 텍스트에서 captcha/cloudflare/login/error/paywall 정규식 검사 |

### 1.2 사이트별 감사 결과 요약 (2026-11-27 실행)

공통: 브라우저 Chromium 158.0.8127.38(headless launch), 5개 사이트 모두 **웹소켓 미사용**, `completeness=incomplete`(events 섹션 미포함 — REA 제공사의 정상 한계 표기).

| 사이트 | final_url | 총 요청 (doc/xhr/fetch) | DOM <title> | 핵심 소견 |
| :--- | :--- | :--- | :--- | :--- |
| **korea_gov_press** | `https://www.korea.kr/rss/rssIndex.do` | 65 (1/1/1) | **「정책브리핑 - Error」** | ⚠ **RSS URL이 Error 페이지로 응답** (아래 1.3 상세). RSS 피드 링크 자체는 DOM에 존재(`https://www.korea.kr/rss/rssIndex.do`, `https://m.korea.kr/rss/rssIndex.do`) |
| **krx_kind** | `.../todaydisclosure.do?method=searchTodayDisclosureMain` | 112 (3/5/0) | 대한민국 대표 기업공시채널 KIND | ✅ 정상. **POST 본문 완전 복원**(아래 1.4). 단 KRX 봇차단기(`/g929pR4Se0fGNAy3MA/...` XHR) 존재 — `requests`는 200이지만 탐지용 엔드포인트이므로 과도 폴링 금지 |
| **sse_scfi** | `https://en.sse.net.cn/indices/scfinew.jsp` | 32 (1/2/0) | Shanghai Shipping Exchange Institute(Prep.) | ✅ 데이터 XHR 확인: `GET /currentIndex?indexName=scfi` (200). 단 **로그인 벽 시그널 16회**(`/islogin` XHR + `/authentication/form`) — 비로그인 SCFI는 페이지 내 이미지(`www.sse.net.cn/index/indexImg?name=scfi`)로만 제공될 수 있음 → **CONDITIONAL** 등급 유지 |
| **toss_dev_portal** | `https://developers.tossinvest.com/docs` | 88 (1/1/12) | 토스증권 Open API 가이드 | ✅ 공식 스펙 소스 확인: `https://openapi.tossinvest.com/openapi-docs/latest/{openapi,asyncapi}.json` + `overview.md` (모두 200, CORS 헤더 있음 → 서버 간 fetch 가능). `_next/data/*.json` 9건 404는 Next.js 폴백으로 실서비스에 무해 |
| **trendforce** | `https://www.trendforce.com/presscenter/news` | 98 (8/4/6) | Press Center \| TrendForce | ⚠ **reCAPTCHA(v2 invisible) 9회 + 광고/추적기 다수**. RSS 랜딩 확인: `/presscenter/rss.html` 링크 존재 → RSS가 공식 최단 경로. HTML 직접 스크래핑은 captcha 리스크로 지양 |

### 1.3 `korea_gov_press` — "Error 페이지" 상세 (중요 발견)

- `https://www.korea.kr/rss/rssIndex.do`로 GET하면 **HTTP 200**을 반환하지만, DOM `<title>`이 **「정책브리핑 - Error」**이고 Google Analytics에도 `dt=정책브리핑 - Error`로 기록됨.
- 즉 **서버 오류가 200 + HTML 에러 페이지로 포장**되어 있어, 상태코드만 보면 정상으로 오판할 수 있음.
- 소견: 정책브리핑 RSS는 콘텐츠는 유지하되, 커넥터 설계 시 (a) RSS 파싱 실패 시 fail-soft 처리, (b) `<title>`에 "Error"가 있으면 샘플을 폐기하고 이전 성공값 유지, (c) 15분 이상 연속 Error면 셀을 회색(데이터 없음)으로 표시 — 를 권장한다. C02(지정학)/C08(정책) 셀에서 이 소스를 단독 근거로 쓰지 않게 `trust_weight`를 낮출 것.

### 1.4 `krx_kind` POST 본문 복원 (REA 감사 최대 성과)

`todaydisclosure.do`로 가는 XHR POST 2건의 `application/x-www-form-urlencoded` 본문이 base64 → UTF-8로 완전 복원됨:

```
method=searchTodayDisclosureSub&currentPageSize=15&pageIndex=1
&orderMode=0&orderStat=D&marketType=&forward=todaydisclosure_sub
&searchMode=&searchCodeType=&chose=S&todayFlag=Y&repIsuSrtCd=
&kosdaqSegment=&selDate=2026-11-27&searchCorpName=&copyUrl=
```

**커넥터 설계 적용:**
- `method=searchTodayDisclosureSub` + `todayFlag=Y` + `selDate=YYYY-MM-DD` 폼 인코딩 POST로 **당일 전체 공시 목록을 15건 단위 수집 가능** (HTML 테이블 파싱).
- `currentPageSize=100`으로 늘리고 `pageIndex`를 올리는 페이징도 동일 엔드포인트에서 가능.
- 단, 같은 페이지에 KRX 봇탐지 스크립트(`/g929pR4Se0fGNAy3MA/...`, Akamai 계열 난독화 JSON 본문 5KB)가 상주 → **토큰 버킷(≤6/min) 준수 + 근무시간 외 심야 폴링 권장**. 차단 시 대안은 공식 `rsstodaydistribute.do` RSS(페이지 JS에 존재 확인됨).
- `request-110~112`(봇탐지기 POST)의 본문은 난독화 JSON(`{"body":"..."}` 이중 인코딩)이라 재사용 불가·불요.

### 1.5 실패/이상 요청 목록 (JSON 리포트 `failed_or_slow` 참조)

- toss_dev_portal: `_next/data/.../{auth,market-data,stock-info,...}.json` **404 × 9** — Next.js 클라이언트 라우팅 폴백. 공식 스펙 fetch(`openapi.json`/`asyncapi.json`)는 모두 200이므로 무해.
- krx_kind: `blob:` URL 3건 unfinished — 브라우저 내부 객체, 네트워크 무관.
- 그 외 4xx/5xx 없음. **timeout/failure 0건.**

---

## 2. API 키 발급 체크리스트 (P0/P1/P2)

### P0 — 토스증권 Open API (C10 전용, 실매수 연동의 전제)

| 항목 | 내용 |
| :--- | :--- |
| 발급 위치 | 토스증권 앱/웹 `개발자 센터`(developers.tossinvest.com) → API 키 발급 |
| 사전 조건 | 토스증권 계좌 보유, 본인명의, API 이용약관 동의 |
| **허용 IP 등록** | ⚠ **발급 시 서버 공인 IP를 반드시 등록**. 집/사무실 유동 IP면 `ipconfig`로 확인 후 등록하고, IP 바뀌면 재등록. 클라우드(예: AWS/NHN)에 올릴 경우 고정 EIP 사용. **미등록 IP 요청은 401/403으로 전부 거부됨** |
| SOR 통합 설정 | ⚠ 토스 Open API는 **KRX+NXT(SOR) 통합 시세**를 제공. 주문 시 SOR 여부에 따라 체결 소요시간·수수료가 달라지므로, 갈아타기(ROTATE) 상태 머신 설계 시 SOR 경로 명시. AsyncAPI 채널 5개(`connection`, `realtime-trade`, `realtime-orderbook`, `realtime-order`, `realtime-conditional-order`)가 이에 대응 |
| 제약 | 동시 WS **2연결 제한**, 180초 PING 필수, NXT 장전 지정가 전용, 모의투자 제한 → **Phase 1 Shadow 필수** |
| 환경변수 | `TOSS_OPEN_API_KEY` (.env, 커밋 금지 — `.gitignore`에 이미 반영) |

### P1 — 무료 키 즉시 발급 (데이터 파이프라인 핵심)

| 소스 | 키 | 발급 위치 | 유의 |
| :--- | :--- | :--- | :--- |
| Open DART (C08/C09) | 무료 키 | `dart.fss.or.kr` → API 신청 | **일 10,000건 제한** → 60초 Fail-Closed 게이트 필수(설계서 §5.3). 키는 `DART_API_KEY` |
| 한국은행 ECOS (C01) | 무료 키 | `ecos.bok.or.kr` → Open API 신청 | `BOK_ECOS_API_KEY` |
| 한국수출입은행 (C01 환율) | 무료 키 | `koreaexim.go.kr` → Open API | `KEXIM_API_KEY` |
| FRED (C01 미금리) | 무료 키 | `fred.stlouisfed.org` → API Key | `FRED_API_KEY` |
| EIA (C04 에너지) | 무료 키 | `eia.gov/opendata` | `EIA_API_KEY` |
| 공공데이터포털 (C05 관세청 HS코드, C08 금융위) | 무료 키 | `data.go.kr` → 활용신청 | 소스마다 별도 활용신청 필요. `DATA_GO_KR_KEY` |
| 네이버 뉴스 검색 (C09) | 무료 키 | `developers.naver.com` | 일 25,000회. `NAVER_API_KEY`/`NAVER_API_SECRET` |

### P2 — 키 불필요 (READY_NO_KEY, 그대로 프로브 가능)

| 소스 | 방식 | 감사 근거 |
| :--- | :--- | :--- |
| KRX KIND 공시 (C09) | HTML XHR POST (§1.4 본문) 또는 RSS | REA 캡처에서 POST 본문 완전 복원 ✅ |
| SEC EDGAR (C03) | REST JSON | **User-Agent에 연락처 이메일 필수** (차단 방지) |
| GDELT 2.0 (C02) | REST JSON | 인증 불필요 |
| openFDA / ClinicalTrials (C07) | REST JSON | 무인증, 일 12만 회 |
| TrendForce (C03/C06) | RSS (`/presscenter/rss.html`) | ⚠ HTML은 reCAPTCHA → **RSS로만 수집** |

---

## 3. 전체 QA 기준

### 3.1 커넥터 스펙 검증 (verify_routes.mjs [1])

- `connectors/*.spec.json`은 `route_schema.json`의 14개 필수 필드(`site_id` ~ `token_bucket_per_min`)를 모두 갖춰야 한다.
- enum(protocol/route_tier/feasibility/method), `category`=`C01~C10`, `default_cells`=`C01-01~C10-10` 패턴, `trust_weight`∈[0,1], `poll_sec`≥0, `token_bucket_per_min`≥0 위반 시 **exit 1**.
- 통합 담당자는 커넥터를 추가할 때마다 `node scripts/verify_routes.mjs --skip-live`로 즉시 검증할 것.

### 3.2 토스 공식 스펙 100% 대조 + Zero Order Surface (verify_routes.mjs [2])

- `c10_toss_openapi_rest.spec.json`의 `spec_paths`는 `specs/tossinvest/openapi.json`의 `paths`(현재 40개)에 **1건이라도 없으면 exit 1**.
- `c10_toss_openapi_ws.spec.json`의 `spec_channels`는 `specs/tossinvest/asyncapi.json`의 `channels`(현재 5개)와 동일 기준 대조.
- **Zero Order Surface 검사(§0 원칙 강제)**가 같은 단계에서 함께 수행된다:
  - REST: `spec_paths`/`url`에 `/orders`·`/conditional-orders`·`/modify`·`/cancel` 포함 시 **exit 1**.
  - WS: `realtime-trade`·`realtime-orderbook` 외 채널 선언 시 **exit 1**.
- 의미: 토스 스펙이 갱신되어 경로가 사라지면, QA 하네스가 **자동으로 회귀를 잡아낸다.** 주문 경로가
  커넥터에 새로 추가되는 순간에도 마찬가지로 잡아낸다.

### 3.3 100셀 커버리지 (verify_routes.mjs [3])

- `config/cell_catalog.json`이 있으면 `C01-01`~`C10-10` 100셀 전부가 커넥터들의 `default_cells` 합집합에 속하는지 검사.
- 기본 실행: 파일이 없으면 **경고만**, 있으면 커버리지 %를 리포트에 남기고 미커버 셀은 경고 목록화.
- `--strict-100cells`: 통합 후 최종 게이트 — **100% 미커버면 exit 1**.
- 통합 흐름: 메인 통합 시점에 `config/cell_catalog.json` + `connectors/*.spec.json`이 모두 생기므로, 그때 기본 실행(자동 검사)이 작동한다.

### 3.4 라이브 프로브 (verify_routes.mjs [4])

- 대상: `feasibility`가 `READY_NO_KEY` 또는 `CONDITIONAL`인 커넥터.
- 방법: `probe_override_url || url`로 HTTP 요청(타임아웃 10초, User-Agent 헤더 포함), 상태코드·응답시간(ms)·형식(JSON/XML/CSV/HTML) 판정 후 **샘플 1건** 추출.
- 판정 기준:
  - `OK` (2xx) — 초록. 다만 **본문 `<title>`에 Error가 포함된 200**(예: korea.kr)은 감사기 시그널로 별도 확인.
  - `HTTP_4xx/5xx` — 경고, 커넥터 조정 필요.
  - `ERROR` (timeout/DNS/TLS) — 3회 연속 시 커넥터 비활성화 후보.
  - `SKIPPED` (키 환경변수 부재) — 실패 아님, `.env` 채워야 함.
- 프로브는 GET/폼 POST 등 **읽기 전용**만 한다. 주문·로그인 등 쓰기 요청은 절대 프로브하지 않는다.

### 3.5 종료 코드 규약

| 조건 | exit code |
| :--- | :--- |
| 스키마 위반 0건 + Toss 스펙 불일치 0건 + Zero Order 위반 0건 | 0 |
| 스키마 위반 또는 Toss 스펙 불일치 또는 **Zero Order 위반** ≥ 1건 | 1 |
| `--strict-100cells`에서 100셀 미커버 | 1 |
| 100셀 미커버(strict 아님) 또는 프로브 실패 | 0 (경고만) — 통합 전 단계에서는 막지 않음 |

### 3.6 실행 예시 (통합 담당자용)

```bash
# 오프라인 빠른 검증 (커밋 전 습관화)
node scripts/verify_routes.mjs --skip-live

# 라이브 프로브 포함 전체 검증
node scripts/verify_routes.mjs

# 통합 완료 후 최종 게이트
node scripts/verify_routes.mjs --strict-100cells

# REA 감사 (evidence 갱신 후)
node scripts/audit_rea_evidence.mjs
```

생성되는 리포트(커밋 대상 아님, `rea-evidence/`):
- `rea-evidence/REA_AUDIT_REPORT.json`
- `rea-evidence/ROUTE_HEALTH_REPORT.json`

### 3.7 감사기 신뢰성 한계 (REA 제공사 고지 사항 요약)

- 이벤트는 **수신 순서** 기록일 뿐, 동시 요청의 인과관계는 증명하지 않는다.
- 네트워크 본문은 Playwright가 노출한 바이트이며 와이어 바이트와 다를 수 있다.
- 본문 캡처는 응답 완료 전 종료 시 `not_exposed` 상태로 남을 수 있다(5개 evidence 모두 `completeness=incomplete`의 원인).
- Storage 값은 선언된 시크릿 redaction 후 해시된다. 브라우저 호스트 플랫폼/아키텍처는 미관측.

---

## 4. QA 하네스 자체 검증 로그 (요약)

픽스처 테스트(임시 스펙 4종 + 셀 카탈로그를 만들어 검증 후 **완전 삭제**)로 다음을 확인했다:

| 테스트 | 결과 |
| :--- | :--- |
| 정상 스펙 1건 → 판정 OK | ✅ |
| 결함 스펙 1건 → 스키마 위반 13건 감지, exit 1 | ✅ (category/domain/protocol/route_tier/feasibility/method/url/poll_sec/trust_weight/auth_env/extractors/default_cells/token_bucket_per_min 전 항목) |
| `spec_paths`에 가짜 경로 → `openapi.json` 대조 불일치 1건, exit 1 | ✅ |
| `spec_channels`에 가짜 채널 → `asyncapi.json` 대조 불일치 1건, exit 1 | ✅ |
| `spec_paths`에 `/api/v1/orders`, `/api/v1/orders/{orderId}/cancel` → **Zero Order 위반 2건, exit 1** | ✅ |
| `spec_channels`에 `realtime-order`, `realtime-conditional-order` → **Zero Order 위반 2건, exit 1** | ✅ |
| `--strict-100cells` + 4/100 커버 → 미커버 96셀 위반, exit 1 | ✅ |
| 라이브 프로브(KRX KIND GET) → HTTP 200 / 195ms / HTML / 샘플 추출 | ✅ |
| 실제 리포트(0 spec) 실행 → 경고만 출력, exit 0 | ✅ |
| `audit_rea_evidence.mjs` → 5사이트 전부 파싱, POST 본문 base64 디코딩, exit 0 | ✅ |
