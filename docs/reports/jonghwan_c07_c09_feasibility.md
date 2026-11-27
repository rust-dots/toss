# C07~C09 REA 최단 루트 구축 및 가능/불가능 실증 리포트 (종환 워커)

- 작성일: 2026-11-27 (KST)
- 작업 브랜치: `kwonyoungin11/jonghwan-bio-dart`
- 담당: 종환(C07 바이오·K-소비 / C08 금융·밸류업·정책 / C09 국내 실시간 공시·실적·속보)
- 스키마 준수: `connectors/route_schema.json` 100% 통과 (검증기: `rea-evidence/jonghwan_validate_specs.py`)

---

## 1. REA Evidence 심층 해부 결과 (krx_kind.evidence.json)

### 1.1 request_body 추출 (base64 → 원문 복원)

`krx_kind.evidence.json`의 `records[0].normalized_result.events.items` 중
`transaction_id=request-91/92`의 network-content에 base64로 캡처된 요청 본문을 복원했다.

- **URL**: `POST https://kind.krx.co.kr/disclosure/todaydisclosure.do`
- **Content-Type**: `application/x-www-form-urlencoded; charset=UTF-8`
- **body (246 bytes, sha256 `8ad7eb9cb946df2073e26dc820e4c9e5cd00d46c743fd2a4d9f1c3545365ed5a`)**:

```
method=searchTodayDisclosureSub&currentPageSize=15&pageIndex=1&orderMode=0&orderStat=D&marketType=&forward=todaydisclosure_sub&searchMode=&searchCodeType=&chose=S&todayFlag=Y&repIsuSrtCd=&kosdaqSegment=&selDate=2026-11-27&searchCorpName=&copyUrl=
```

### 1.2 Akamai/봇탐지 경로 정체

`request-110/111/112`(`POST /g929pR4Se0fGNAy3MA/DGitckS3Gi5t/Nj5MLA/bGR/HcTkgHEx2AQ`)는
`{"body":"3SC2o\"w?dq1jjd;XKJR..."}` 형태의 **Akamai BMP(Basic Bot Manager) 난독화 센서 페이로드**
(1건 5,009~5,188 bytes, 3회 재전송)로 확인했다. 공시 데이터 XHR이 아니라 순수 봇탐지 텔레메트리다.

### 1.3 직접 POST 실증 — **결론: Akamai 토큰 없이도 성공**

| 케이스 | 결과 | 지연 | 비고 |
|---|---|---|---|
| Case 1: 순수 직접 POST (사전 GET 없음) | **200 OK** | 149 ms | Akamai sensor·쿠키 0개 |
| Case 2: 메인 GET 선방문 후 POST | **200 OK** | 154 ms | 동일 성공 |

2차 정밀 프로브(`rea-evidence/jonghwan_krx_kind_post_probe_result2.json`):
- **12,557 bytes** 응답, `<section class="scrarea"> > table.list > tbody` 구조의
  **공시 목록 HTML 15행**(헤더 1행 + 데이터 15행) 반환.
- 첫 데이터 행: **20:14** 공시(코넥스 아이콘 `icn_t_konex.gif` 포함) — 실데이터 확인.
- 응답 charset은 **euc-kr/CP949 계열**이므로 UTF-8 고정 파싱 시 한글 깨짐(디코딩 주의 명세 반영).

> ⚠️ 단, 동일 IP 고빈도 호출 시 Akamai 챌린지 전환 가능성은 상존(조건부 리스크).
> 우회 시도는 하지 않았으며, 20초 폴링 + 토큰버킷 3/min으로 완화하는 것을 명세에 반영.

---

## 2. 금융위·기재부 보도자료 REA 실증 (`jonghwan_kr_finance_press.evidence.json`)

### 2.1 금융위 (fsc.go.kr)

| 항목 | 결과 |
|---|---|
| 구 RSS (`/rss/press`) | **200이지만 soft-404** — HTML 404 페이지 반환(RSS 아님) |
| 실제 보도자료 경로 | **`https://www.fsc.go.kr/no010101`** (메인 네비에서 발견) |
| REA 브라우저 캡처 (ev_46c25fda…) | 총 83 요청 중 **POST 0건, XHR 1건**(자기 자신) → **서버사이드 렌더링 HTML** |
| DOM 구조 | `div.board-list-wrap > ul > li > div.subject > a[href='/no010101/<게시글ID>'][title=<제목>]` + `div.day=YYYY-MM-DD` |
| 최신 샘플 | ① 2026-11-27 「2026년도 금융회사 지역재투자 평가결과 발표」(88261) ② 「금융시장 동향 및 증시안정조치 진행상황 점검」(88256) ③ 「금융행정 쇄신방안」(88250) |
| 페이지네이션 | 페이지 1/1551, 총 15,505건 |

**판정**: RSS/XHR 없음. **HTML 파싱 CONDITIONAL 루트** (`c08_kr_policy_press.spec.json`) +
네이버 뉴스 API 폴백 병기.

### 2.2 기재부 (moef.go.kr)

| 항목 | 결과 |
|---|---|
| 잘못된 후보 경로들 (`/lw/press/list.do` 등 4건) | 전부 `<title>Error</title>` 소프트 에러 |
| 실제 보도·참고자료 경로 | **`https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100`** |
| REA 브라우저 캡처 (ev_68030748…) | 총 77 요청 중 **POST 0건, XHR 0건** → 서버사이드 렌더링 HTML |
| DOM 구조 | `ul.boardType3.explnList > li > h3 > a[href^=javascript:fn_egov_select('MOSF_<id>')]` + `span.date=YYYY.MM.DD.` |
| 최신 샘플 | ① 2026.11.27 「시장상황점검회의 개최」(80084) ② 「한중일·아세안+3 재무차관 회의」(80066) ③ 「개인투자용 국채 12월 발행 미실시」(80049) |

**판정**: RSS/XHR 없음 + 상세 이동이 **JS 폼 제출**(fn_egov_select)이라 상세 본문 직접 URL 접근 불가.
목록 제목·날짜만 셀 신호로 사용 가능.

### 2.3 data.go.kr (공공데이터포털)

- `api.odcloud.kr` 후보 서비스 3종 핑: 전부 **401 `{"code":-401,"msg":"인증정보가 없습니다"}`**
  → 엔드포인트 생존 확인, **무료 키 발급 시 즉시 사용 가능**(`DATA_GO_KR_API_KEY`).

---

## 3. 실제 HTTP 프로브 수치 전체 (2026-11-27 UTC)

| # | 대상 | Method | 상태 | 지연(ms) | 샘플 확인 |
|---|---|---|---|---|---|
| 1 | openFDA `/drug/drugsfda.json?limit=5` | GET | **200** | 839 | `meta+results`, submission_type=SUPPL/AP 등 |
| 2 | openFDA `/device/510k.json?limit=5` | GET | **200** | 945 | meta+results |
| 3 | ClinicalTrials v2 `studies?pageSize=5` | GET | **200** | 394 | NCT01887535 등 studies 배열 |
| 4 | 연합인포맥스 `rss/allArticle.xml` | GET | **200** | 66 | RSS 2.0 XML 정상 |
| 5 | 한경 `feed/all-news` | GET | **200** | 51 | RSS 2.0 (CDATA 한글 정상) |
| 6 | 매경 `rss/30000001/` | GET | **200** | 75 | RSS 2.0 (nyt 네임스페이스) |
| 7 | 이데일리 `rss.edaily.co.kr/edaily_news.xml` | GET | **200** | 69 | RSS 2.0 (http 전용) |
| 8 | **KRX KIND 직접 POST** (captured body 재현) | POST | **200** | **149~154** | 공시 15행 HTML, 첫 행 20:14 |
| 9 | 금융위 `/no010101` | GET | 200 | 547~85 | 보도자료 11건 목록 SSR |
| 10 | 금융위 `/rss/press` | GET | 200(soft-404) | 77 | HTML 404 → RSS 폐기 |
| 11 | 기재부 `nesdta.do?bbsId=MOSFBBS_…28` | GET | 200 | 490~620 | 보도·참고자료 SSR 목록 |
| 12 | DART `list.json` 키 없음 | GET | 200 | 171 | **HTML 에러 페이지**(JSON 아님) → 엔드포인트 생존 |
| 13 | DART `fnlttSinglAcntAll.json` 키 없음 | GET | 200 | 132 | 동일 |
| 14 | odcloud 주식시세 후보 3종 | GET | **401** | 31~48 | `{"code":-401}` → 키 필요 |
| 15 | 네이버 뉴스 API 키 없음 | GET | **401** | 57 | `errorCode 024` → 키 필요 |

---

## 4. C07~C09 30개 셀 매핑 (히트맵 커넥터 커버리지)

| 셀 | 항목 | 1차 루트 | 커넥터 | 판정 |
|---|---|---|---|---|
| **C07-01** | FDA 승인·임상 | openFDA + ClinicalTrials v2 | c07_openfda, c07_clinicaltrials_v2 | **되는 것** (키 불필요) |
| C07-02 | 빅파마 기술수출 | DART corp=대상 + 네이버 뉴스 | c09_opendart_list, c09_naver_news_api | 조건부(키) |
| C07-03 | 비만치료(GLP-1) | 네이버 뉴스 키워드 + CT.gov 조건검색 | c09_naver_news_api, c07_clinicaltrials_v2 | 조건부(키)/되는 것 |
| C07-04 | ADC·면역항암 | CT.gov conditions 필터 | c07_clinicaltrials_v2 | 되는 것 |
| C07-05 | 시밀러·CDMO 수주 | openFDA + DART | c07_openfda, c09_opendart_list | 조건부(키) |
| C07-06 | 의료AI·미용기기 | openFDA /device/510k | c07_openfda | 되는 것 |
| C07-07 | K-뷰티 수출 | 관세청 HS코드 API(C05 소관, 키) | (C05 공용) | 조건부(키) |
| C07-08 | K-푸드 북미/유럽 | 관세청 HS코드 API | (C05 공용) | 조건부(키) |
| C07-09 | 엔터·게임 흥행 | 네이버 뉴스 + DART 실적 | c09_naver_news_api | 조건부(키) |
| C07-10 | 면세·인바운드 | 네이버 뉴스 | c09_naver_news_api | 조건부(키) |
| **C08-01** | 은행·금융지주 | odcloud 주식시세(PER/PBR) + DART 재무 | c08_fsc_stock_price, c08_opendart_financials | 조건부(키) |
| C08-02 | 증권·거래대금 | odcloud 일별 데이터 | c08_fsc_stock_price | 조건부(키), 실시간은 C10 전용 |
| C08-03 | 보험·주주환원 | DART list(자사주/배당) | c09_opendart_list | 조건부(키) |
| **C08-04** | 저PBR 지주·밸류업 | **PER/PBR 자체 산출**(§5 루트) | c08_opendart_financials + 시세 | 조건부(키) |
| C08-05 | 자사주 소각·배당 | DART list 키워드 | c09_opendart_list | 조건부(키) |
| **C08-06** | 상법·세제·정책 | 금융위/기재부 SSR HTML | c08_kr_policy_press | **조건부**(HTML 파싱) |
| C08-07 | 건설·부동산 PF | 금융위 보도자료 | c08_kr_policy_press | 조건부 |
| C08-08 | 통신·유틸리티 | odcloud 시세 | c08_fsc_stock_price | 조건부(키) |
| C08-09 | M&A·행동주의 | 네이버 뉴스 + 금융위 | c09_naver_news_api | 조건부 |
| C08-10 | MSCI·KOSPI200 편입 | odcloud 시가총액 | c08_fsc_stock_price | 조건부(키) |
| **C09-01** | 어닝 서프라이즈 | KIND 실시간 + DART | c09_krx_kind_today, c09_opendart_list | **되는 것**(KIND) + 조건부 |
| C09-02 | 단일판매·공급계약 | DART list 키워드 | c09_opendart_list | 조건부(키) |
| C09-03 | 신규시설 투자 | KIND 실시간 | c09_krx_kind_today | 되는 것 |
| C09-04 | 특허·국책과제 | KIND + 뉴스 RSS | c09_krx_kind_today | 되는 것 |
| C09-05 | 무증·액면분할 | DART list 키워드 | c09_opendart_list | 조건부(키) |
| C09-06 | 유증·CB·BW (지뢰) | DART list + 뉴스 2단 검증 | c09_opendart_list (+c09_naver) | 조건부(키) |
| C09-07 | 관리·감사의견 (차단) | DART list 키워드 | c09_opendart_list | 조건부(키) |
| C09-08 | 블록딜·오버행 | KIND + 뉴스 | c09_krx_kind_today | 되는 것 |
| C09-09 | 목표가 상향 | 뉴스 RSS 4종 + 네이버 | c09_*_rss, c09_naver_news_api | **되는 것**(RSS) |
| C09-10 | 관세청 10/20일 수출 | 관세청 API(C05 공용) | (C05) | 조건부(키) |

**판정 요약**
- **되는 것(키 불필요, 실측 200)**: openFDA 2종, ClinicalTrials v2, 뉴스 RSS 4종, **KRX KIND 직접 POST**, 금융위/기재부 HTML 목록(파싱 조건부)
- **조건부(무료 키)**: DART list/fnltt(필수 코어), odcloud 주식시세, 네이버 뉴스, 관세청
- **안 되는 것(실증으로 폐기)**: 금융위 RSS(`/rss/press` soft-404), 기재부 XHR/RSS(없음), KRX Open API의 실시간 시세·PER/PBR·외국인/기관 순매수(미제공), `data.krx.co.kr` 무계정 루트(규칙상 시도 금지)

---

## 5. KRX PER/PBR 미제공 → Open DART + 토스 시세 자체 산출 루트

KRX Open API(openapi.krx.co.kr)는 실시간 시세·PER/PBR·외국인/기관 순매수를 미제공한다(실증 및 설계서 §2 C08 행).
최단 대체 루트(`c08_opendart_financials.spec.json`에 명세):

1. **분모/분자 (DART)**: `fnlttSinglAcntAll.json?corp_code=<코드>&bsns_year=<연도>&reprt_code=11011&fs_div=CFS`
   - 자본총계(지배주주지분): `sj_div='BS'`, `account_nm='지배기업 소유주지분'`(없으면 '자본총계')
   - 당기순이익: `sj_div='IS'`, `account_nm='당기순이익'` (분기 누적값)
2. **주식수 (토스 시세 / odcloud listedShareCount)**: 발행주식수 취득
3. **산출**: `EPS = 지배주주순이익 / 발행주식수` → `PER = 현재가 / EPS`,
   `PBR = 현재가 / (지배주주자본 / 발행주식수)`
4. **주의**: 분기 누적 이익 기반이므로 연율화 정책을 Jev 판정 단에서 통일. 외국인/기관 순매수는 C10 토스 WS로만 확보 가능.

DART 공식 응답 스키마(`status/message/list`, account_nm/fs_div/sj_div/thstrm_amount)는
Context7 OpenDartReader 문서로 대조 확인했다.

---

## 6. C09 60초 Fail-Closed 게이트 설계 (`c09_opendart_list.spec.json`)

- `gate.fail_closed_freshness_sec: 60` — 마지막 DART 정상 갱신 경과 > 60초 시 **신규 BUY 지정 자동 중단**,
  C09 셀에 `RISK_STALE` 표출. (설계서 §5-3 원문 반영)
- `token_bucket_per_min: 3` — DART 일일 10,000건 보호, 유증/CB 지뢰 감시에 우선 할당.
- 폴링 15초 × page_count=100 → 일 최대 5,760회(한도 이내).

---

## 7. 생성 파일 목록

### 커넥터 명세 12건 (route_schema.json 100% 준수 — 검증기 통과)
| 파일 | tier | feasibility |
|---|---|---|
| `connectors/c07_openfda.spec.json` | T0_OFFICIAL_REST | READY_NO_KEY |
| `connectors/c07_clinicaltrials_v2.spec.json` | T0_OFFICIAL_REST | READY_NO_KEY |
| `connectors/c08_fsc_stock_price.spec.json` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY |
| `connectors/c08_opendart_financials.spec.json` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY |
| `connectors/c08_kr_policy_press.spec.json` | T2_REA_PUBLIC_XHR | CONDITIONAL |
| `connectors/c09_opendart_list.spec.json` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY (60초 Fail-Closed) |
| `connectors/c09_krx_kind_today.spec.json` | T2_REA_PUBLIC_XHR | READY_NO_KEY (직접 POST 실증) |
| `connectors/c09_naver_news_api.spec.json` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY |
| `connectors/c09_einfomax_rss.spec.json` | T1_OFFICIAL_FEED | READY_NO_KEY |
| `connectors/c09_hankyung_rss.spec.json` | T1_OFFICIAL_FEED | READY_NO_KEY |
| `connectors/c09_mk_rss.spec.json` | T1_OFFICIAL_FEED | READY_NO_KEY |
| `connectors/c09_edaily_rss.spec.json` | T1_OFFICIAL_FEED | READY_NO_KEY |

### REA 증거·프로브 산출물 (`rea-evidence/`)
- `jonghwan_krx_kind_direct_post_probe.py` / `jonghwan_krx_kind_direct_post_probe2.py` — KIND 직접 POST 재현 스크립트
- `jonghwan_krx_kind_post_probe_result.json`, `jonghwan_krx_kind_post_probe_result2.json` — 실측 결과(200 OK, 15행)
- `jonghwan_http_probe_all.py` / `jonghwan_http_probe_results.json` — 1차 일괄 프로브(12건)
- `jonghwan_http_probe_round2.py` / `jonghwan_http_probe_results_r2.json` — 2차 정밀 프로브(11건)
- `jonghwan_fsc_moef_path_scan.py`, `jonghwan_fsc_path_scan2.py`, `jonghwan_fsc_no010101_check.py`,
  `jonghwan_fsc_no010101_parse.py` / `jonghwan_fsc_no010101_result.json` — 금융위 경로 탐색·실측
- `jonghwan_moef_scan.py`, `jonghwan_moef_main_scan.py`, `jonghwan_moef_nesdta*.py` / `jonghwan_moef_nesdta_result.json` — 기재부 경로 탐색·실측
- `jonghwan_kr_finance_press.evidence.json` — **REA 브라우저 캡처 2건 정리**(금융위 ev_46c25fda…, 기재부 ev_68030748…)
- `jonghwan_validate_specs.py` — route_schema 준수 검증기(12/12 통과)

---

## 8. 제한 사항 및 후속 조치

1. **KIND Akamai 리스크**: 직접 POST는 성공하지만 고빈도 호출 시 챌린지 전환 가능성(조건부). 20초 폴링·3/min 버킷으로 완화. 차단 발생 시 DART list로 폴백.
2. **euc-kr 응답**: KIND 응답은 CP949 계열 — 파서에서 charset 자동 감지 필요.
3. **odcloud 정확한 serviceId**: 401 응답으로 엔드포인트 생존만 확인 — 키 발급 후 정확한 서비스명 확정 필요.
4. **금융위/기재부 HTML 파싱**: 사이트 개편 시 깨질 수 있는 CONDITIONAL 루트 — 네이버 뉴스 API 폴백 병기.
5. **openFDA 무료 키 한도**: 키 없이 시간당 240회/일 1,000회. 과제 명세의 "일 12만 회"는 키 사용 시 한도(최신 문서 기준 24만/일로 상향된 것으로 보이나 표기는 원문 유지).
