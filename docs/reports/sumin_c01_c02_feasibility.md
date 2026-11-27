# 수민 C01·C02 실현가능성 & 최단 루트 보고서

- 작성: 수민 워커(C01 글로벌 매크로·금리·환율 / C02 지정학·국방·통상·관세 담당)
- 실측 일시: **2026-11-27 20:53~21:10 KST**
- 실측 방법: REA `capture-browser-scenario`(Chromium 158.0.8127.38 headless, 소유 프로필) + Node v22.23.5 `fetch` 직접 프로브(Chrome UA, redirect follow)
- 독점 파일: `connectors/c01_*.spec.json`, `connectors/c02_*.spec.json`, 본 문서, `rea-evidence/sumin_*.evidence.json`

---

## 1. 결론 요약 (3줄)

1. **C01은 전부 풀린다.** FRED 무인증 CSV, 업비트/바이낸스 WS가 `READY_NO_KEY`로 즉시 사용 가능하며, FRED/ECOS/수출입은행은 무료 키만 있으면 `T0_OFFICIAL_REST`로 보강된다.
2. **C02의 최단 루트는 GDELT 15분 벌크 + 백악관/USTR/BBC/Al Jazeera RSS다.** GDELT Doc API는 실측 12.2초 대기 후 HTTP 429라 폴링 원천이 아니며, 벌크 체인(lastupdate.txt → export zip 다운로드)은 전 구간 200 OK로 확인됐다.
3. **죽은 것은 정직하게 기록했다.** 대한민국 정책브리핑 RSS(200이지만 Error 페이지), 외교부(리다이렉트 무한 루프), 기재부(Error 페이지), 국방부·방위사업청(404), Reuters RSS(401), AP RSS(403), commerce.gov(Cloudflare 403). 한국 부처 소식은 korea.kr HTML 목록(T2) + 네이버 뉴스 API(T0 폴백)로 담는다.

---

## 2. C01·C02 100-히트맵 셀 매핑표

### C01 글로벌 매크로 · 금리 · 환율

| 셀 | 세부 카테고리 | 담당 커넥터 (route_tier / feasibility) | 실측 상태 |
| :--- | :--- | :--- | :--- |
| C01-01 | Fed·FOMC | `c01_fred_csv` (T1/READY_NO_KEY) + `c01_fred_api` (T0/KEY) + `c01_investing_kr_rss` | CSV 200 OK |
| C01-02 | 미 10y/2y 금리 | `c01_fred_csv` `DGS10,DGS2` | **200 OK, 97ms, 일반 CSV 확인** |
| C01-03 | 원/달러 USD/KRW | `c01_koreaexim_fx` (T0/KEY) + `c01_yahoo_macro` `KRW=X` (T2/COND) | 수은 oapi 생존 확인(키 필요) / Yahoo 200 OK |
| C01-04 | 미 CPI/PCE/고용 | `c01_fred_csv` `CPIAUCSL,PCEPI,PAYEMS` + `c01_fred_api` | CSV 루트 생존 확인 |
| C01-05 | DXY·엔화 | `c01_yahoo_macro` `DX-Y.NYB` | Yahoo 200 OK |
| C01-06 | 한은 금리·국고채 | `c01_bok_ecos` (T0/KEY) | 200 OK JSON(키 검증 응답) |
| C01-07 | 미 선물 NDX/SPX | `c01_yahoo_macro` `^NDX,^GSPC` | **200 OK, ^GSPC 438ms** |
| C01-08 | VIX·신용스프레드 | `c01_yahoo_macro` `^VIX` + `c01_fred_csv` `BAMLH0A0HYM2` | 둘 다 200 OK |
| C01-09 | BTC 리스크심리 | `c01_upbit_ws` (T0 WS) + `c01_binance_ws` (T0 WS) | **REST probe 61ms / 77ms 200 OK** |
| C01-10 | 채권·달러·인버스 | `c01_fred_csv` + `c01_yahoo_macro`(DXY) 파생 | 상동 루트 재사용 |

### C02 지정학 · 국방 · 통상 · 관세

| 셀 | 세부 카테고리 | 담당 커넥터 (route_tier / feasibility) | 실측 상태 |
| :--- | :--- | :--- | :--- |
| C02-01 | 중동·호르무즈 | `c02_aljazeera_rss` + `c02_bbc_world_rss` + GDELT | 둘 다 200 OK RSS |
| C02-02 | 러-우·유럽 재무장 | `c02_bbc_world_rss` + GDELT 벌크 | 200 OK |
| C02-03 | 미-중·대만 | `c02_whitehouse_rss` + GDELT | 백악관 200 OK, 12 items |
| C02-04 | 미 관세·USTR 제재 | `c02_ustr_rss` (T1) + `c02_google_news_geo_rss` | **USTR rss.xml 200 OK, 145ms** |
| C02-05 | 한반도·동북아 | `c02_korea_gov_press` (T2) + `c02_naver_news_gov` (T0/KEY 폴백) | korea.kr 목록 200 OK / 부처 사이트는 아래 3장 참조 |
| C02-06 | K-방산 수주 | `c02_korea_gov_press` + `c02_naver_news_gov` | 방위사업청 사이트 404 → API 폴백 |
| C02-07 | 사이버보안·드론 | `c02_bbc_world_rss` + GDELT | 200 OK |
| C02-08 | 희토류·핵심광물 | `c02_google_news_geo_rss` (T3) + GDELT | Google News RSS 200 OK |
| C02-09 | 글로벌 물류 병목 | GDELT 벌크(ActionGeo) + `c02_bbc_world_rss` | **lastupdate→zip 전 구간 200 OK** |
| C02-10 | 재건·인프라 복구 | `c02_whitehouse_rss` + GDELT | 200 OK |

---

## 3. REA 발견 사항

### 3.1 대한민국 정책브리핑 (korea.kr) — `rea-evidence/sumin_korea_gov.evidence.json`

- 캡처 대상: `https://www.korea.kr/briefing/pressReleaseList.do` (보도자료 목록)
- 결과: **document 200 OK, 84개 네트워크 트랜잭션, 336개 이벤트, 캡처 6.1초**
- 당일(2026.11.27) 첨부 이미지(`newsWeb/resources/attaches/2026.11/27/...jpg`)가 정상 로드 → **페이지 생존 + 당일 갱신 확인**
- RSS는 여전히 사망: `/rss/rssIndex.do`, `/rss/pressRelease.do` 모두 HTTP 200을 반환하지만 본문은 **"정책브리핑 - Error"** 페이지(기존 `korea_gov_press.evidence.json`과 동일한 소프트 오류)
- 결론: **최단 루트는 HTML 목록 페이지 파싱(T2)**. RSS 복구는 불가(우회 대상 아님 — 죽은 것으로 기록). 부처별 소식은 네이버 뉴스 API 폴백.

### 3.2 미국 무역대표부 (USTR) — `rea-evidence/sumin_ustr.evidence.json`

- 캡처 대상: `https://ustr.gov/about-us/policy-offices/press-office/press-releases`
- 결과: **document 200 OK, 29개 트랜잭션, 캡처 6.3초**, 사이트 내부에 별도 XHR/API 프런트 없음(서버 렌더링)
- HTML 파싱보다 **공식 `https://ustr.gov/rss.xml`(200 OK, item 10, 최신 "Weekly Trade Focus: APEC")이 최단 루트** → `c02_ustr_rss.spec.json`으로 확정
- commerce.gov(미 상무부)는 Cloudflare "Just a moment..." **403** → 무인증 수집 불가. USTR+백악관 RSS + Google News로 대체.

---

## 4. 실측 HTTP 프로브 결과 (2026-11-27 KST)

원본: `rea-evidence/sumin_http_probe.evidence.json` (상태코드·ms·샘플 전량 보존)

### 4.1 되는 것 (READY_NO_KEY)

| # | 대상 | 상태 | 시간 | 샘플 |
| :--- | :--- | :--- | :--- | :--- |
| 1 | FRED CSV `id=DGS10` | 200 | 97ms | `observation_date,DGS10 1962-01-02,4.06 ...` |
| 2 | FRED CSV `id=DGS10,DGS2` | 200 | ~21ms | 일반 CSV 338KB (2계열 OK) |
| 3 | FRED CSV `id=DGS10,DGS2,FEDFUNDS,CPIAUCSL,PCEPI,PAYEMS,BAMLH0A0HYM2` | 200 | 1.3s | **application/zip으로 반환됨(주의!)** |
| 4 | FRED CSV `id=BAMLH0A0HYM2` | 200 | - | 단일은 일반 CSV(단, 2023-11-27 이후만 반환) |
| 5 | FRED API(api_key=demo) | 400 | 268ms | JSON 에러 본문 → **엔드포인트 생존 확인**(키만 있으면 됨) |
| 6 | BOK ECOS(TESTKEY) | 200 | 196ms | `RESULT.CODE=INFO-100`(키 무효) → 스키마·엔드포인트 생존 확인 |
| 7 | 수출입은행 `oapi.koreaexim.go.kr`(TESTKEY) | 200 | 112ms | `result=3` null 배열 → 엔드포인트 생존 확인 |
| 8 | Yahoo chart `^GSPC` / `KRW=X` | 200 | 438ms / 154ms | `meta.regularMarketPrice` 정상 |
| 9 | Investing.com KR RSS | 200 | 129ms | item 10개 |
| 10 | 업비트 REST `KRW-BTC` | 200 | 61ms | 체결가 83,287,000 KRW |
| 11 | 바이낸스 REST `BTCUSDT` | 200 | 77ms | 61,680.23 USDT |
| 12 | GDELT `lastupdate.txt` | 200 | 238~263ms | 3줄 텍스트(export/mentions/gkg) |
| 13 | **GDELT export zip 다운로드** | 200 | 204ms | 42,203B, ZIP 시그니처 `PK` — **벌크 체인 완결** |
| 14 | BBC World RSS | 200 | 175ms | RSS 2.0 정상 |
| 15 | Al Jazeera RSS | 200 | 158ms | RSS 정상 |
| 16 | 백악관 `/news/feed/` | 200 | 144ms | item 12개 |
| 17 | USTR `rss.xml` | 200 | 145ms | item 10개 |
| 18 | Google News RSS(관세/USTR 쿼리) | 200 | 570ms/520ms | item 정상 |

### 4.2 조건부 가능 (CONDITIONAL)

| # | 대상 | 조건 |
| :--- | :--- | :--- |
| 1 | Yahoo chart XHR | 비공식 공개 엔드포인트. Chrome UA 필요(실측 OK). 계약·SLA 없음 → 차단 즉시 폴백 |
| 2 | Google News 검색 RSS | 쿼리 품질 의존, 집계 링크(trust_weight 0.5) |
| 3 | korea.kr HTML 목록 | 서버 렌더링 HTML 파싱 — 셀렉터 검증 헬스체크 필수 |

### 4.3 안 되는 것 (정직 기록)

| # | 대상 | 증상 | 합법적 대체 |
| :--- | :--- | :--- | :--- |
| 1 | 정책브리핑 RSS `/rss/rssIndex.do`, `/rss/pressRelease.do` | HTTP 200이지만 본문이 "정책브리핑 - Error" | korea.kr HTML 목록(T2) + 네이버 API |
| 2 | 외교부 `mofa.go.kr` (리스트·RSS·루트 전부) | Node fetch **redirect count exceeded**(무한 리다이렉트, 1.7s) | 네이버 뉴스 API(외교부 키워드) |
| 3 | 기재부 `mofe.go.kr` (루트 제외 전 경로) | HTTP 200이지만 title="Error" | 네이버 뉴스 API(기재부 키워드) |
| 4 | 국방부 `mnd.go.kr` 보도 목록 | **404 페이지 없음** | 네이버 뉴스 API(국방부 키워드) |
| 5 | 방위사업청 `dapa.go.kr` 공지 | **404** | 네이버 뉴스 API(방위사업청 키워드) |
| 6 | 수출입은행 `www.koreaexim.go.kr` | TLS 인증서 오류 + ECONNRESET | **`oapi.koreaexim.go.kr` 사용**(정상) |
| 7 | Reuters RSS `reuters.com/rssFeed/worldNews` | **401** | Google News RSS / BBC / Al Jazeera |
| 8 | AP RSS `apnews.com/index.rss` | Cloudflare **403** "Just a moment..." | 상동 |
| 9 | commerce.gov(상무부) 프레스·RSS | Cloudflare **403** | USTR + 백악관 RSS + Google News |
| 10 | GDELT Doc API | **12.2초 경과 후 HTTP 429** "one every 5 seconds" | **15분 벌크 lastupdate.txt 체인(최단)** |
| 11 | FRED CSV 7계열 일괄 | 200이지만 ZIP 반환 | 요청당 1~2계열 CSV로 쪼개기 |

---

## 5. 커넥터 명세 (16개, `connectors/route_schema.json` 100% 준수)

스키마 검증 스크립트: `scripts/sumin_validate_specs.mjs` → **ALL 16 SPECS PASS**

| site_id | tier | feasibility | URL | 셀 |
| :--- | :--- | :--- | :--- | :--- |
| `c01_fred_csv` | T1_OFFICIAL_FEED | READY_NO_KEY | `fredgraph.csv?id=DGS10,DGS2` | C01-01/02/04/08 |
| `c01_fred_api` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY | `api.stlouisfed.org/.../observations` | C01-01/02/04/08 |
| `c01_bok_ecos` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY | `ecos.bok.or.kr/api/StatisticSearch/...` | C01-06 |
| `c01_koreaexim_fx` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY | `oapi.koreaexim.go.kr/.../exchangeJSON` | C01-03 |
| `c01_yahoo_macro` | T2_REA_PUBLIC_XHR | CONDITIONAL | `query1.finance.yahoo.com/v8/finance/chart` | C01-03/05/07/08 |
| `c01_investing_kr_rss` | T1_OFFICIAL_FEED | READY_NO_KEY | `kr.investing.com/rss/news.rss` | C01-01/03 |
| `c01_upbit_ws` | T0_OFFICIAL_WS | READY_NO_KEY | `wss://api.upbit.com/websocket/v1` (+REST probe) | C01-09 |
| `c01_binance_ws` | T0_OFFICIAL_WS | READY_NO_KEY | `wss://stream.binance.com:9443/ws/btcusdt@ticker` (+REST probe) | C01-09 |
| `c02_gdelt_v2_bulk` | T1_OFFICIAL_FEED | READY_NO_KEY | `data.gdeltproject.org/gdeltv2/lastupdate.txt` | C02-01/02/03/05/09 |
| `c02_bbc_world_rss` | T1_OFFICIAL_FEED | READY_NO_KEY | `feeds.bbci.co.uk/news/world/rss.xml` | C02-01/02/07/09 |
| `c02_aljazeera_rss` | T1_OFFICIAL_FEED | READY_NO_KEY | `aljazeera.com/xml/rss/all.xml` | C02-01/09 |
| `c02_whitehouse_rss` | T1_OFFICIAL_FEED | READY_NO_KEY | `whitehouse.gov/news/feed/` | C02-03/04/10 |
| `c02_ustr_rss` | T1_OFFICIAL_FEED | READY_NO_KEY | `ustr.gov/rss.xml` | C02-03/04 |
| `c02_google_news_geo_rss` | T3_FALLBACK | CONDITIONAL | `news.google.com/rss/search?...` | C02-04/05/08/09 |
| `c02_korea_gov_press` | T2_REA_PUBLIC_XHR | READY_NO_KEY | `korea.kr/briefing/pressReleaseList.do` | C02-05/06 |
| `c02_naver_news_gov` | T0_OFFICIAL_REST | READY_WITH_FREE_KEY | `openapi.naver.com/v1/search/news.json` | C02-05/06 |

참고: 과업 지정 14개에 더해, REA 실증으로 살아있음을 확인한 `c02_ustr_rss`와 막힌 부처의 폴백인 `c02_naver_news_gov`를 추가해 총 16개다. 모든 spec은 실측 근거를 `limitations`에 기록했다.

---

## 6. 남은 일 (다른 워커/이후 턴)

1. FRED·ECOS·수은·네이버 무료 키 발급 후 `.env` 주입(스펙의 `auth_env` 참조) — 키 없이는 T0 루트가 잠겨 있다.
2. `c02_korea_gov_press`의 HTML 셀렉터(`list_selector`)는 첫 운용 런에서 실제 DOM과 대조해 확정해야 한다(REA 캡처는 DOM artifact 미수집).
3. GDELT export.CSV.zip 압축 해제·61컬럼 파서는 collector 구현 단계(Phase 1)에서 착수.
4. Yahoo는 차단 시 수은(환율)+공식 선물 소스로의 대체표를 Phase 3에서 확정.
