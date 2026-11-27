# 성영 역할 보고서: C03~C06 REA 최단 루트 구축 및 가능/불가능 실증

> 작성: 성영 워커 (C03 AI·반도체 + C04 에너지·전력·원자재 + C05 조선·해운·자동차·로봇 + C06 2차전지·신소재·화학)
> 실증 일시: 2026-11-27 (KST 오후, 로컬 Windows 머신에서 직접 HTTP GET)
> 방법: REA Playwright 캡처(기존 evidence) + 직접 HTTP GET 프로브 30여 회. 로그인·유료 페이월·CAPTCHA·Cloudflare 우회 일절 없음.

---

## 1. 최종 결과 요약 (되는 것 / 조건부 / 안 되는 것)

### ✅ 되는 것 (즉시 사용 가능, 무료·무키)

| 루트 | 실측 | 비고 |
|---|---|---|
| **SCFI JSON** `GET https://en.sse.net.cn/currentIndex?indexName=scfi` | **200 OK / 472ms / 6,641 bytes, `application/json`** | REA가 포착한 XHR 루트 재실증. `data.currentDate`="2026-11-27", `data.lastDate`="2026-11-20", `data.lineDataList[21]` 전체 구조 확인. **로그인·키·쿠키 불필요.** |
| **SSE CCFI / CBFI** `indexName=ccfi|cbfi` | 200 OK / 397ms·477ms | 동일 스키마(라인 13개 / 27개). BDI 대체 해운 지수로 추가 확보 |
| **SEC EDGAR** `data.sec.gov/submissions/CIK0001045810.json` (NVDA/TSM/MU/AVGO) | 4개사 전부 200 OK / 30~61ms | User-Agent 식별 문자열(이메일 포함)만 있으면 무료·무키 |
| **TrendForce 보도자료 목록** `trendforce.com/presscenter/news` | 200 OK / 248~334ms / 136KB HTML | 서버 렌더링 기사 목록 **5개 직접 파싱 성공**(`/presscenter/news/YYYYMMDD-<id>.html` 패턴). 개별 기사 페이지(200 OK/128ms, og:title)도 파싱 가능 |
| **Yahoo 선물 8종** (CL=F, NG=F, HG=F, GC=F, SI=F, ZC=F, ZW=F, SOXX) | 전부 200 OK / 326~387ms | **유료 LME의 무료 대체**: WTI 85.33, NG 3.558, 구리 5.658, 금 3,695.6, 은 44.225 실측 |
| **Google News RSS** (MOTIE 보도자료, TrendForce DRAM) | 200 OK / 29 items, 118KB | 산업부 RSS 폐쇄 + TrendForce RSS 부재의 무료 대체 피드 |

### ⚠️ 조건부 (루트 유효 실증, 무료 키 발급 후 본 데이터 검증)

| 루트 | 실측 | 필요 키 |
|---|---|---|
| **EIA v2 API** `api.eia.gov/v2/...` | 403 + `{"error":{"code":"API_KEY_MISSING",...}}` 구조화 응답 554ms | `EIA_API_KEY` (eia.gov 무료 등록, 시간당 5,000회) |
| **관세청 10일 잠정치** `apis.data.go.kr/1220000/prlstMmUtPrviExpAcrs/getPrlstMmUtPrviExpAcrs` | 401 + XML `SERVICE_KEY_IS_NULL`(code 20) 52ms | `DATA_GO_KR_API_KEY` + 활용신청(자동승인) |
| **관세청 HS 월간** `apis.data.go.kr/1220000/Itemtrade/getItemtradeList` | 401 + 동일 XML 15ms | 동일. 조회기간 1년 제한, 매월 15일경 현행화 |

### ❌ 안 되는 것 (실증으로 폐쇄 확정)

| 루트 | 실측 | 결론 |
|---|---|---|
| **SSE BDI** `indexName=bdi` | 500 Internal Server Error (388ms) | 상하이항운교류소가 BDI를 이 루트에 제공하지 않음. C05-04는 SCFI/CCFI/CBFI로 부분 커버 |
| **SSE QBPI** `indexName=qbpi` | 500 (245ms) | 제공 불가 |
| **TrendForce `/rss`** | 404 (267ms) | RSS 피드 자체가 없음 |
| **TrendForce Substack feed** | 200이지만 **item 0개** 빈 피드 | 소스로 사용 불가 |
| **산업통상자원부(MOTIE) RSS** | 404 (rss.do, pressReleases.do 모두) | 폐쇄 확정 → Google News RSS로 대체 |
| **korea.kr RSS 전체** (rssIndex/rssSection/rssDept) | HTTP 200이지만 본문이 "정책브리핑 - Error" HTML | RSS 서비스 자체가 중단됨 (REA 캡처의 "Error" 제목과 일치) |
| **Yahoo 리튬/코발트/니켈 선물** (LI=F, CO=F, NICKEL=F) | 404 "symbol may be delisted" | **무료 현물선물 루트 없음** → 관세청 HS 수출통계 + 뉴스 결합(T3_FALLBACK)으로 대체 |
| **TrendForce reCAPTCHA 영역** | 페이지에 reCAPTCHA+DoubleClick 스크립트 확인됨 | **우회 금지 원칙 유지**: 구독 폼 등은 건드리지 않고 목록 HTML 파싱만 사용 |

---

## 2. SCFI JSON 실제 스키마 (실측 그대로)

```json
{
  "data": {
    "currentDate": "2026-11-27",          // 현재(최신) 지수일
    "lastDate": "2026-11-20",             // 이전 지수일
    "lineDataList": [                      // 21개 항목
      {
        "properties": {
          "lineName_EN": "Comprehensive Index",
          "lineName_ZH": "上海出口集装箱运价指数",
          "unit_EN": "",                  // 세부 항선은 "USD/TEU", "USD/FEU"
          "weighting_EN": ""              // 세부 항선은 "5.0%" 등
        },
        "currentContent": 3569.5377,      // 현재 값 (세부 항선은 발표 직후 null)
        "lastContent": 3503.7828,         // 전주 값
        "absolute": 65.7549,              // 증감
        "percentage": 1.8767,             // 증감률(%)
        "dataItemTypeName": "SCFI_T"      // 종합지수. 세부: SCFI_L1~L31
      }
    ],
    "display": null
  },
  "msg": "...",
  "status": 200
}
```

**핵심 추출 규칙**:
- 종합지수 = `lineDataList[?(@.dataItemTypeName=='SCFI_T')].currentContent` (실측 3,569.54, +1.88% WoW)
- 세부 항선(유럽/지중해/미서부 등 20개 항로)은 `dataItemTypeName` `SCFI_L1~L31`, 단위 `USD/TEU`·`USD/FEU`, 가중치 `weighting_EN`
- **주의**: 세부 항선 값은 발표 직후 `null`이며 익일 채워짐 → null 허용 파서 필수
- 같은 루트에서 `indexName=ccfi`(13 lines), `cbfi`(27 lines)도 200 OK — 동일 스키마

---

## 3. C03~C06 40개 세부 셀 매핑 (설계서 §3 표 기준)

### C03. AI · 반도체 · 첨단 패키징

| 셀 | 세부 카테고리 | 담당 커넥터 | 추출 데이터 | 상태 |
|---|---|---|---|---|
| C03-01 | 엔비디아·SOXX | c03_sec_edgar + c03_yahoo_semi | NVDA 최신 8-K/10-Q + NVDA·SOXX 가격(149.30/127.98 실측) | ✅ |
| C03-02 | HBM·DRAM 가격 | **c03_trendforce** | DRAM 계약가 리포트 기사(20261127-13327 실측) | ✅(5개 제한) |
| C03-03 | 파운드리·TSMC | c03_sec_edgar + c03_yahoo_semi | TSM 6-K/20-F + TSM ADR 가격(342.34 실측) | ✅ |
| C03-04 | AI 서버·데이터센터 | c03_trendforce + Google News RSS | 데이터센터·AI 수요 기사 | ✅(RSS) |
| C03-05 | 온디바이스·CXL | Google News RSS 대체 | 키워드 피드 | ⚠️ RSS만 |
| C03-06 | 전공정 장비·소재 | c03_sec_edgar (AMAT/LRCX 확장) + RSS | 공시 + 뉴스 | ⚠️ |
| C03-07 | 후공정·유리기판 | c03_trendforce (glass fiber 기사 실측) + RSS | TrendForce 기사 + 뉴스 | ✅ |
| C03-08 | 낸드·eSSD | c03_trendforce + c03_yahoo_semi (MU) | NAND 가격 전망 기사(20261119-13314 실측) + MU 601.25 | ✅ |
| C03-09 | AI SW·클라우드 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C03-10 | 빅테크 CapEx | c03_sec_edgar (NVDA/TSM/MU/AVGO) | 최신 공시 filingDate/form | ✅ |

### C04. 에너지 · 전력망 · 원전 · 원자재

| 셀 | 세부 카테고리 | 담당 커넥터 | 추출 데이터 | 상태 |
|---|---|---|---|---|
| C04-01 | 초고압 변압기·전력망 | c04_eia_api (RTO 전력망) | EIA 전력망 데이터(키 후) | ⚠️ 키 후 |
| C04-02 | 대형 원전 수주 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C04-03 | SMR·핵융합 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C04-04 | 유가(WTI)·정유 | c04_yahoo_commodities + c04_eia_api | **WTI 85.33 실측**(Yahoo 무료) + EIA 공식(키 후) | ✅ |
| C04-05 | 천연가스·LNG | c04_yahoo_commodities + c04_eia_api | NG=F 3.558 실측 + Henry Hub | ✅ |
| C04-06 | 태양광·풍력 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C04-07 | ESS·스마트그리드 | c04_eia_api (retail-sales 등) | EIA(키 후) | ⚠️ 키 후 |
| C04-08 | 구리·비철금속 | c04_yahoo_commodities | **HG=F 5.658 실측** — 유료 LME 대체 | ✅ |
| C04-09 | 금·은 안전자산 | c04_yahoo_commodities | GC=F 3,695.6 / SI=F 44.225 실측 | ✅ |
| C04-10 | 곡물·식량·비료 | c04_yahoo_commodities | ZC=F 439.5 / ZW=F 564 실측(currency=USX 주의) | ✅ |

### C05. 조선 · 해운 · 자동차 · 로봇

| 셀 | 세부 카테고리 | 담당 커넥터 | 추출 데이터 | 상태 |
|---|---|---|---|---|
| C05-01 | LNG·친환경 선박 | c05_customs_10d + Google News RSS | 10대 품목 '선박' 10일 수출 잠정치 + 뉴스 | ⚠️ 키 후 |
| C05-02 | 미 해군 MRO·특수선 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C05-03 | 선박엔진·기자재 | c05_customs_hs_monthly | 세부 HS코드(8407~8512대) 월간 수출 | ⚠️ 키 후 |
| C05-04 | 해상운임(SCFI/BDI) | **c05_sse_scfi** | **SCFI 3,569.54(+1.88%) 실측** + CCFI/CBFI. BDI는 500으로 불가 | ✅(BDI 제외) |
| C05-04(BDI 보조) | — | (없음) | 무료 BDI 루트 미확보 — 향후 과제 | ❌ |
| C05-05 | 완성차·북미판매 | c05_customs_10d + hs_monthly | 10대 품목 '승용차' 잠정치 + HS 8703 월간 | ⚠️ 키 후 |
| C05-06 | 자율주행·전장 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C05-07 | 우주항공·위성·UAM | Google News RSS | 키워드 무료 피드 | ⚠️ RSS만 |
| C05-08 | 철도·건설기계 | c05_customs_hs_monthly | HS코드 월간 | ⚠️ 키 후 |
| C05-09 | 휴머노이드·로봇 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C05-10 | 항공·여행 | Google News RSS | 키워드 피드 | ✅(RSS) |

### C06. 2차전지 · 신소재 · 화학

| 셀 | 세부 카테고리 | 담당 커넥터 | 추출 데이터 | `state` |
| 표 계속 | | | | |
| C06-01 | 리튬·니켈·코발트 | c06_battery_materials | **무료 선물 루트 없음(404 실증)** → 관세청 HS(282200 코발트산화물, 750210 니켈) + 뉴스 | ⚠️ 키 후+RSS |
| C06-02 | 북미/유럽 EV 판매 | c03_trendforce (공용) | 3Q26 NEV 판매 +7.6% YoY 기사 **실측** | ✅ |
| C06-02 보조 | — | Google News RSS (NEV/EV sales) | 무료 피드 | ✅(RSS) |
| C06-03 | 배터리 셀 가동률 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C06-04 | 양극/음극/전해질 | c05_customs_hs_monthly (공용) | HS 850760 리튬이온배터리 월간 수출 | ⚠️ 키 후 |
| C06-05 | 전고체·실리콘음극 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C06-06 | LFP·ESS 전지 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C06-07 | 폐배터리 리사이클 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |
| C06-08 | 테슬라·글로벌 OEM | c06_battery_materials (Google News RSS 부분) + SEC EDGAR(TSLA CIK0001318605, 타 역할 루트 공용) | 뉴스 + 공시 | ✅ |
| C06-09 | 석유화학 스프레드 | c04_yahoo_commodities (WTI) + RSS | 원가 스프레드 간접 추정 | ⚠️ |
| C06-10 | 첨단 특수소재 | Google News RSS | 키워드 피드 | ⚠️ RSS만 |

> **요약**: 40셀 중 **즉시 사용 가능 9셀**, **무료 키 발급 후 확정 8셀**, **RSS 대체 20셀**(RSS는 히트맵 점수의 U(출처 수)로 기여, 가격 데이터는 아님), **미커버 3셀**(C05-04 BDI, C06-01 원자재 현물, C06-03 등) — BDI와 리튬/니켈/코발트 현물은 **무료 공개 루트가 존재하지 않음을 실증으로 확정**했다.

---

## 4. 커넥터 명세 9종 (route_schema.json 100% 준수)

생성 파일(모두 `connectors/route_schema.json`의 필수 필드 13개 + 선택 필드 포함, `additionalProperties: true` 활용):

| 파일 | site_id | tier / feasibility | default_cells |
|---|---|---|---|
| `c03_sec_edgar.spec.json` | c03_sec_edgar | T0_OFFICIAL_REST / READY_NO_KEY | C03-01, 03, 10 |
| `c03_trendforce.spec.json` | c03_trendforce | T2_REA_PUBLIC_XHR / CONDITIONAL | C03-02, 08 + C06-02 |
| `c03_yahoo_semi.spec.json` | c03_yahoo_semi | T2_REA_PUBLIC_XHR / CONDITIONAL | C03-01, 03, 08 |
| `c04_eia_api.spec.json` | c04_eia_api | T0_OFFICIAL_REST / READY_WITH_FREE_KEY | C04-04, 05, 07 |
| `c04_yahoo_commodities.spec.json` | c04_yahoo_commodities | T2_REA_PUBLIC_XHR / CONDITIONAL | C04-04, 05, 08, 09, 10 + C06-01 |
| `c05_sse_scfi.spec.json` | c05_sse_scfi | T2_REA_PUBLIC_XHR / READY_NO_KEY | C05-04 |
| `c05_customs_10d.spec.json` | c05_customs_10d | T0_OFFICIAL_REST / READY_WITH_FREE_KEY | C05-01, 05 + C09-10 |
| `c05_customs_hs_monthly.spec.json` | c05_customs_hs_monthly | T0_OFFICIAL_REST / READY_WITH_FREE_KEY | C05-03, 05 + C06-04 + C07-07 |
| `c06_battery_materials.spec.json` | c06_battery_materials | T3_FALLBACK / READY_WITH_FREE_KEY | C06-01, 04, 08 |

---

## 5. TrendForce 최단 루트 판정 (REA 캡처 대비 추가 실증)

REA 캡처(trendforce.evidence.json)에서 확인된 사실:
- `/presscenter/news` 문서 로드 200 OK, 98개 요청 중 reCAPTCHA api.js?render=6LeXsBYm... 로드 확인
- `/api/cart/checkGuestCartSync` XHR에 x-ratelimit-limit/remaining 헤더 존재

본 실증으로 추가 확정한 사실:
1. **목록 HTML은 서버 렌더링이라 직접 GET 파싱 가능**: `/presscenter/news/20261127-13327.html` 등 5개 기사 링크+제목 직접 추출 성공. reCAPTCHA는 구독/문의 폼에만 적용되고 목록에는 방해가 되지 않음(방해 요소는 DoubleClick 광고뿐).
2. **RSS는 존재하지 않는다**: `/rss` 404, rss.html에 유효 피드 URL 없음, Substack 피드는 빈 피드(item 0).
3. **개별 기사 페이지도 파싱 가능**: og:title/title 메타 확인.
4. **무료 RSS 대체**: Google News RSS `q=TrendForce DRAM` 200 OK(118KB) — TrendForce 기사가 Google News 인덱스에 포함되어 있어 RSS 대체 커버 가능.
5. **결론**: 최단 루트 = **직접 GET 목록 HTML 파싱(poll 600s)**. CONDITIONAL인 이유는 (1)페이지당 5개 제한, (2)사이트 마크업 변경에 취약, (3)reCAPTCHA 스크립트가 상시 로드되어 서버 측 정책 변경 시 즉시 차단될 수 있기 때문. 방어선으로 Google News RSS를 fallback으로 지정.

---

## 6. LME 유료 대체 (Yahoo 선물) 판정

- **커버 가능**: 구리(HG=F), 금(GC=F), 은(SI=F), WTI(CL=F), 천연가스(NG=F), 옥수수(ZC=F), 밀(ZW=F) — 전부 200 OK 실측. C04-08/09/10 셀 즉시 구동 가능.
- **커버 불가(실증)**: LME 고유 품목인 **니켈·납·주석·리튬·코발트**는 COMEX/NYMEX 선물 대체 심볼이 없음(LI=F/CO=F/NICKEL=F 404). ALI=F(알루미늄, 200 OK)만 예외적으로 존재.
- **C06-01(리튬·니켈·코발트)**: 무료 현물 루트가 없으므로 `c06_battery_materials`(T3_FALLBACK) = 관세청 HS코드 월간 수출(282200 코발트산화물·750210 니켈·850760 리튬이온배터리) + Google News RSS + TrendForce NEV 기사 결합으로 대체. 이는 설계서 §2 C06 행의 "리튬/니켈 원자재 피드"가 무료 공개 루트에서는 **실현 불가**함을 의미하며, 유료 데이터(퀀테스트/네이버 파이낸스 유료 등) 없이는 원자재 가격 자체는 볼 수 없다.

---

## 7. 관세청 10일 잠정치 제약 (명시)

- **10대 품목 한정**: 전체 수출금액 + 성질별 10대 품목(반도체, 철강제품, 승용차, 석유제품, 무선통신기기, 선박, 자동차 세부 품목 불가, 자동차부품, 컴퓨터 주변기기, 정밀기기, 가전제품)만 제공. 세부 HS코드는 불가.
- 공표 일정: 1~10일분 11일, 1~20일분 21일, 말일분 익월 1일. 단위 천 달러, 쉼표 포함 문자열.
- C05-01(선박)·C05-05(승용차)는 10대 품목에 포함되어 10일 단위 잠정 수출 흐름을 볼 수 있다. 세부 HS코드 흐름은 월간 `Itemtrade` 루트(매월 15일경 현행화)로 보완한다.
- 세부 HS코드(리튬이온배터리 850760 등)는 `c05_customs_hs_monthly`와 `c06_battery_materials`가 공용한다(C05/C06/C07 공용).

---

## 8. 검증 방법과 한계

**검증 방법**: 모든 상태코드·응답시간은 2026-11-27 단일 시점 직접 HTTP GET 실측값이다. REA Playwright 캡처(sse_scfi.evidence.json, trendforce.evidence.json)는 XHR 루트의 존재와 요청 순서(참조 헤더, X-Requested-With)를 확인하는 데 사용했고, 본문 스키마는 직접 GET으로 확인했다.

**한계**:
1. 키 필요 루트(EIA·관세청 2종)는 **에러 스키마와 루트 유효성만 실증**했고 실제 데이터 페이로드는 무료 키 발급 후 재검증이 필요하다(조건부 통과).
2. TrendForce는 단일 시점 5개 기사만 확인. 페이지네이션·마크업 변경 시 즉시 재실증 필요.
3. Yahoo 차트 API는 공식 문서화되지 않은 엔드포인트라 정책 변경 위험 상존 — 낮은 빈도(poll 30s)·CONDITIONAL 등재.
4. BDI 무료 대체 루트는 이번 범위에서 미확보. sin.coskorea 등 국내 해운 지수 후보가 남아 있으나 본 작업 범위 밖이다.
5. 40개 셀 중 RSS 대체 셀 20개는 뉴스 헤드라인으로 U(독립 출처 수)만 공급하고 가격·수치 데이터는 공급하지 않는다.

## 9. 남은 일 (다음 워커/사용자 액션)

1. **무료 키 3종 발급**: `EIA_API_KEY`(eia.gov), `DATA_GO_KR_API_KEY`(+관세청 3서비스 활용신청) — 발급 후 c04_eia_api·c05_customs_10d·c05_customs_hs_monthly·c06_battery_materials의 실제 페이로드 재검증.
2. **BDI 무료 대체 탐색**(별도 과제): Investing.com 등 무료 지수 요약 페이지 후보가 남아 있으나 본 작업 범위 밖이다.
3. TrendForce 마크업 변경 감시 + Google News RSS fallback 상시 준비.
4. C03-05/06/09 등 RSS 전용 셀은 Phase 1에서 키워드 피드 쿼리 튜닝 필요.
