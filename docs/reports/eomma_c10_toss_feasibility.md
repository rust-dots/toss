# C10 토스증권 Open API 계약 및 가능/불가능 정밀 감사 보고서

> 작성: C10 엄마 워커 (8-에이전트 군단, 토스증권 및 거래/상태머신 담당)
> **스코프 확정 (소유자 지침 msg_58d21a08066b, 2026-11-27): 자동매매 및 앱 내 주문 실행 일체 금지(Zero Order Surface). 실제 주문은 사용자가 토스 앱/WTS에서 직접 수행하며, 앱은 추천 종목 제시(근거·가격 가이드·리스크 감시)까지만 한다.**
> 검증 기준: `specs/tossinvest/openapi.json` v1.2.31 (REST, 40 paths) · `specs/tossinvest/asyncapi.json` v1.2.3 (WS, 5 channels) · `specs/tossinvest/overview.md` · `specs/tossinvest/faq.md` · `rea-evidence/toss_dev_portal.evidence.json`
> 산출물: `connectors/c10_toss_openapi_rest.spec.json` · `connectors/c10_toss_openapi_ws.spec.json` · `connectors/c10_shadow_feed.spec.json` · `config/toss_rate_limits.json`

---

## 0. 감사 방법 (Source-First)

- 모든 엔드포인트·헤더·TPS·에러 코드는 스펙 파일(`openapi.json`/`asyncapi.json`)에서 **직접 추출**하여 인용했다. 추측·외부 문서 참조 없음.
- 40개 경로 × 43 operation의 `**Rate Limits Group**:` 표기를 전수 파싱해 그룹별 TPS 매핑을 확정했다.
- REA 증거(`rea-evidence/toss_dev_portal.evidence.json`)는 개발자 포털 캡처로, 공식 `openapi.tossinvest.com/openapi-docs/latest/{openapi,asyncapi}.json` 다운로드가 확인된다 — 본 워크트리의 스펙이 포털 원본과 동일 출처임을 뒷받침한다.
- **READ-ONLY 스코프 선언**: 아래 §1·§2의 전수 감사(주문 경로 포함)는 토스 API 계약에 대한 감사 지식이며, 본 프로젝트 커넥터가 실제로 사용하는 경로는 §1.5의 읽기 전용 20경로·§2.4의 시세 2채널뿐이다.

## 1. REST 엔드포인트 전수 감사 (openapi.json v1.2.31, 40 paths)

### 1.1 카테고리·그룹별 엔드포인트 목록 (operation 43개 — 감사 지식)

| 태그 | 엔드포인트 (메서드) | Rate Limits Group | TPS | C10 스코프 |
|---|---|---|---|---|
| Auth | `POST /oauth2/token` | AUTH | 5 | **사용** (토큰 발급, 유일한 POST) |
| Market Data | `GET /api/v1/orderbook` | MARKET_DATA | 15 | **사용** |
| Market Data | `GET /api/v1/prices` | MARKET_DATA | 15 | **사용** |
| Market Data | `GET /api/v1/trades` | MARKET_DATA | 15 | **사용** |
| Market Data | `GET /api/v1/price-limits` | MARKET_DATA | 15 | **사용** |
| Market Data | `GET /api/v1/candles` | MARKET_DATA_CHART | 20 | **사용** |
| Stock Info | `GET /api/v1/stocks` | STOCK | 5 | **사용** |
| Stock Info | `GET /api/v1/stocks/all` | STOCK_ALL | 1 | 미사용 |
| Stock Info | `GET /api/v1/stocks/{symbol}/warnings` | STOCK | 5 | **사용** |
| Stock Info | `GET /api/v1/stocks/{symbol}/investor-trading` | STOCK_TRADING_TREND | 10 | **사용** |
| Stock Info | `GET /api/v1/stocks/{symbol}/program-trades` | STOCK_TRADING_TREND | 10 | **사용** |
| Stock Info | `GET /api/v1/stocks/{symbol}/short-selling` | STOCK_TRADING_TREND | 10 | **사용** (리스크 참고) |
| Stock Info | `GET /api/v1/stocks/{symbol}/credit-trades` | STOCK_TRADING_TREND | 10 | 미사용 |
| Stock Info | `GET /api/v1/stocks/{symbol}/securities-lending` | STOCK_TRADING_TREND | 10 | 미사용 |
| Market Info | `GET /api/v1/exchange-rate` | MARKET_INFO | 3 | **사용** (매크로 보조) |
| Market Info | `GET /api/v1/market-calendar/KR` | MARKET_INFO | 3 | **사용** |
| Market Info | `GET /api/v1/market-calendar/US` | MARKET_INFO | 3 | 미사용 |
| Ranking | `GET /api/v1/rankings` | RANKING | 5 | **사용** |
| Ranking | `GET /api/v1/rankings/investor-trading` | RANKING | 5 | **사용** |
| Market Indicators | `GET /api/v1/market-indicators/prices` | MARKET_INDICATOR | 10 | **사용** |
| Market Indicators | `GET /api/v1/market-indicators/{symbol}/candles` | MARKET_INDICATOR_CHART | 5 | 미사용 |
| Market Indicators | `GET /api/v1/market-indicators/{symbol}/investor-trading` | MARKET_INDICATOR | 10 | 미사용 |
| Sector | `GET /api/v1/sectors` | SECTOR | 5 | **사용** (섹터 그룹핑) |
| Sector | `GET /api/v1/sectors/rankings` | SECTOR_RANKING | 5 | **사용** |
| Sector | `GET /api/v1/sectors/{sectorId}` | SECTOR | 5 | 미사용 |
| Sector | `GET /api/v1/sectors/{sectorId}/stocks` | SECTOR | 5 | 미사용 |
| Sector | `GET /api/v1/sectors/{sectorId}/etfs` | SECTOR | 5 | 미사용 |
| Account | `GET /api/v1/accounts` | ACCOUNT | 1 | **선택적 읽기 전용** (기본 OFF) |
| Asset | `GET /api/v1/holdings` | ASSET | 5 | **선택적 읽기 전용** (기본 OFF) |
| Transaction | `GET /api/v1/transactions` | TRANSACTION | 5 | **제외** |
| Order History | `GET /api/v1/orders` | ORDER_HISTORY | 5 | **제외** |
| Order | `POST /api/v1/orders` | ORDER | 10 | **제외 (주문 쓰기)** |
| Order History | `GET /api/v1/orders/{orderId}` | ORDER_HISTORY | 5 | **제외** |
| Order | `POST /api/v1/orders/{orderId}/modify` | ORDER | 10 | **제외 (주문 쓰기)** |
| Order | `POST /api/v1/orders/{orderId}/cancel` | ORDER | 10 | **제외 (주문 쓰기)** |
| Conditional Order | `POST /api/v1/conditional-orders` | CONDITIONAL_ORDER | 5 | **제외 (주문 쓰기)** |
| Cond. Order History | `GET /api/v1/conditional-orders` | CONDITIONAL_ORDER_HISTORY | 10 | **제외** |
| Cond. Order History | `GET /api/v1/conditional-orders/{conditionalOrderId}` | CONDITIONAL_ORDER_HISTORY | 10 | **제외** |
| Conditional Order | `DELETE /api/v1/conditional-orders/{conditionalOrderId}` | CONDITIONAL_ORDER | 5 | **제외 (주문 쓰기)** |
| Conditional Order | `POST /api/v1/conditional-orders/{conditionalOrderId}/modify` | CONDITIONAL_ORDER | 5 | **제외 (주문 쓰기)** |
| Order Info | `GET /api/v1/buying-power` | ORDER_INFO | 6 (장초 3) | **제외** |
| Order Info | `GET /api/v1/sellable-quantity` | ORDER_INFO | 6 (장초 3) | **제외** |
| Order Info | `GET /api/v1/commissions` | ORDER_INFO | 6 (장초 3) | **제외** |

### 1.2 필수 헤더·인증 계약

| 항목 | 계약 (스펙 인용) |
|---|---|
| 토큰 발급 | `POST /oauth2/token`, Client Credentials Grant, `application/x-www-form-urlencoded` (`grant_type=client_credentials&client_id=...&client_secret=...`) |
| Bearer | `Authorization: Bearer {access_token}` — 모든 API 필수 (openapi.json global security: `oauth2ClientCredentials`) |
| 계좌 헤더 | `X-Tossinvest-Account: {accountSeq}` — 계좌/자산/주문 계열 16개 operation에 `components.parameters.AccountSeq`(in=header, required=true)로 적용. **READ-ONLY 스코프에서는 선택적 읽기 전용 계좌 조회(accounts/holdings, 기본 OFF) 시에만 필요** — 시세·수급·랭킹 등 시장 데이터는 토큰만으로 호출 가능 |
| 허용 IP | WTS 설정 > Open API > 허용 IP 관리 등록 필수 — 미등록 IP는 403 (토큰 발급은 OAuth2 형식 `access_denied`). 고정 IP 확보 필수 |
| 단일 토큰 | *"클라이언트당 유효한 토큰은 1개입니다. 새로 발급하면 직전 토큰은 즉시 무효화되어 `401 token-revoked`"* (faq.md) → 단일 TokenManager + 뮤텍스 락으로 전 모듈 공유 |

### 1.3 장초(09:00~09:10 KST) 특례 — 스펙 원문 대조 결과

| 그룹 | 평시 | 장초 09:00~09:10 | 스펙 원문 |
|---|---|---|---|
| **ORDER** | 초당 10회 | **초당 10회 (축소 없음)** | overview.md: "`ORDER` \| 초당 최대 10회 \| 09:00 ~ 09:10 KST: **초당 최대 10회**" |
| **ORDER_INFO** | 초당 6회 | **초당 3회로 축소** | overview.md: "`ORDER_INFO` \| 초당 최대 6회 \| 09:00 ~ 09:10 KST: **초당 최대 3회**" |

> 과제 서술에는 "ORDER[장초 축소 포함]"으로 적혀 있으나, 스펙 원문 기준 장초에 **축소되는 그룹은 ORDER_INFO(6→3)이고 ORDER는 10TPS 유지**다. `config/toss_rate_limits.json`에는 스펙 원문대로 반영했다.
> **READ-ONLY 스코프에서는 ORDER·ORDER_INFO 그룹 자체를 사용하지 않는다** — 이 특례는 감사 지식으로만 남는다(§5 이점 참조).

### 1.4 에러 코드 계약 (스펙 에러 표 전수 인용 — 감사 지식)

| HTTP | 에러 코드 | 의미 |
|---|---|---|
| 400 | `invalid-request` / `confirm-high-value-required` / `account-header-required` / `unsupported-ranking-duration` / `unsupported-symbol` / `unsupported-market` | 요청 유효성·확인 플래그·헤더·지원 범위 |
| 401 | `invalid-token` / `edge-blocked` / `expired-token` / `token-revoked` / `login-user-not-found` | 토큰 무효/누락/만료/폐기(재발급으로 대체)/로그인 정보 없음 |
| 403 | `edge-blocked` / `ip-not-allowed` / `forbidden` | 미허용 요청 / **허용 IP 미등록** / 권한 부족 |
| 404 | `edge-blocked` / `stock-not-found` / `exchange-rate-not-found` / `account-not-found` / `order-not-found` / `conditional-order-not-found` / `sector-not-found` | 리소스 없음 |
| 409 | `request-in-progress` / `already-filled` / `already-canceled` / `already-modified` / `already-rejected` / `already-processing` / `opposite-pending-order-exists` | **주문 계열 충돌 — READ-ONLY 스코프에서 미발생** |
| 422 | `insufficient-buying-power` / `order-hours-closed` / `stock-restricted` / `price-out-of-range` / `order-type-not-allowed` / `prerequisite-required` / `market-not-supported-for-stock` / `investor-exchange-not-integrated` / `amount-order-outside-regular-hours` / `modify-restricted` / `cancel-restricted` / `insufficient-sellable-quantity` / `order-limit-exceeded` / `duplicate-conditional-order` / `condition-already-met` / `idempotency-key-conflict` / `account-restricted` / `max-order-amount-exceeded` | **주문 접수 불가 — READ-ONLY 스코프에서 미발생** |
| 429 | `edge-rate-limit-exceeded` / `rate-limit-exceeded` | TPS 초과 — Retry-After 대기 + 지수 백오프 (READ-ONLY 스코프에서도 429는 유효한 관측 대상) |

### 1.5 READ-ONLY 스코프 — C10이 실제 사용하는 20경로

`connectors/c10_toss_openapi_rest.spec.json`의 `spec_paths`/`spec_methods` = 아래 20경로(20 GET + 1 POST=token). **주문 쓰기 operation 0개.**

- 인증: `POST /oauth2/token`
- 시세: `GET /api/v1/prices` · `/orderbook` · `/trades` · `/price-limits` · `/candles`
- 종목: `GET /api/v1/stocks` · `/stocks/{symbol}/warnings` · `/stocks/{symbol}/investor-trading` · `/stocks/{symbol}/program-trades` · `/stocks/{symbol}/short-selling`
- 랭킹: `GET /api/v1/rankings` · `/rankings/investor-trading`
- 시장정보: `GET /api/v1/market-calendar/KR` · `/exchange-rate`
- 섹터: `GET /api/v1/sectors` · `/sectors/rankings`
- 지표: `GET /api/v1/market-indicators/prices`
- 선택적 읽기 전용(기본 OFF, 사용자 명시적 계좌 연동 시에만): `GET /api/v1/accounts` · `/holdings`
- **제외**: 주문 생성/정정/취소(POST×3), 조건주문 등록/수정/취소(POST×2+DELETE), 주문·조건주문·거래내역·매수가능금액·판매가능수량·수수료 조회(GET×8)

## 2. WebSocket 감사 (asyncapi.json v1.2.3, 5 channels)

### 2.1 채널·메시지 스키마 (감사 지식 — 전 채널)

| 채널 | 송신(클라이언트→서버) | 수신 | 핵심 스키마 (스펙 직접 인용) | C10 스코프 |
|---|---|---|---|---|
| `connection` | PING(텍스트 "PING" 4글자), 구독 선언 배열 | `subscriptions` ack, `error` 프레임, `pong` | ack required=[type, subscribed, rejected]; error required=[type, error]; pong required=[type] | **사용** (프로토콜 공통) |
| `realtime-trade` | 선언 `{"type":"trade:kr","codes":["005930"]}` | `message` 프레임 | data required=[**price, volume, timestamp, currency**] — 체결가·체결량·체결시각·통화. **매수/매도 구분 필드 없음** | **사용** |
| `realtime-orderbook` | 선언 `{"type":"orderbook:kr","codes":["005930"]}` | `message` | data required=[timestamp?, **currency, asks, bids**] — asks 낮은 가격순/bids 높은 가격순 **전체 스냅샷(증분 없음)** | **사용** |
| `realtime-order` | 선언 `{"type":"personal:order","codes":["3"]}` | `message` | data required=[event, accountSeq, order]. event enum: PENDING/PARTIAL_FILL/FILL/CANCELING/CANCELED/REPLACING/REPLACED/REJECTED/CANCEL_REJECTED/REPLACE_REJECTED | **제외** (주문 기능 없음) |
| `realtime-conditional-order` | 선언 `{"type":"personal:conditional-order","codes":["3"]}` | `message` | data required=[event, accountSeq, conditionalOrder]. event enum: WATCHING/ORDERING/ORDERED/COMPLETED/PAUSED/EXPIRED/CANCELED/MODIFIED | **제외** (주문 기능 없음) |

- topic 형식: `trade:kr:{symbol}`, `orderbook:kr:{symbol}`, `personal:order:{accountSeq}`, `personal:conditional-order:{accountSeq}`.
- `data.order`는 `GET /api/v1/orders/{orderId}`와 동일 모양이나 `execution.filledAt` 미포함 — **READ-ONLY 스코프에서는 미사용**.
- 조건주문 leg: type enum STOP(가격 하락)·PROFIT_RATE(목표 수익률) — **OCO 추천 가이드 설계 참고용 지식으로만 유지**(앱이 제시하는 목표가·손절가 가이드가 사용자의 OCO 직접 등록과 자연스럽게 대응되도록).

### 2.2 연결·구독·한도 계약

| 항목 | 값 | 스펙 인용 |
|---|---|---|
| 핸드셰이크 | `Authorization: Bearer` 헤더, TLS 필수. 101/401/403/503 | asyncapi connection 채널 description |
| 구독 모델 | **선언형 Full-Replace**: JSON 배열 1개 = 구독 전체. 빠진 항목 자동 해제, `[]` = 전체 해제, subscribe/unsubscribe 액션 없음 | asyncapi declare payload |
| 동시 연결 | **계정당 2개** — 초과 시 새 연결 수락, **가장 오래된 연결이 서버에 의해 조용히 종료** | overview.md 웹소켓 연결 |
| 구독 수 | 연결당 **100건** (codes 합산, 채널×종목 조합) | overview.md WS Rate Limits 표 |
| 선언 빈도 | 5회/초 — 초과 시 `rate-limit-exceeded`(Retry-After 헤더 없음, 약 1초 대기 후 재선언) | overview.md |
| 무응답 단절 | **180초** — 클라이언트 수신 없으면 종료, 서버 푸시는 타이머 리셋 안 함 | overview.md |
| PING 권장 | **60초 간격** | overview.md |
| 토큰 재검증 | 연결 중에도 재검증 — 만료·재발급·삭제·IP 제외·계좌 부적격 시 `auth-revoked` 프레임 직후 연결 종료 | asyncapi connection 채널 |
| 전달 보장 | trade/orderbook **LOSSY**(유실 감지 sequence 없음), personal:* **LOSSLESS** | overview.md 데이터 전달 보장 표 |
| 재동기화 | 재연결 후 REST 재조회 — **READ-ONLY 스코프에서는 시세 REST(prices/orderbook/trades/candles)로 재동기화** | overview.md 재연결 지침의 READ-ONLY 적용 |

### 2.3 READ-ONLY 구독 스코프

- 구독 채널: `realtime-trade` + `realtime-orderbook` **2개만**. `personal:order`·`personal:conditional-order`는 구독하지 않는다(감시할 본인 주문이 없음).
- 이점: 구독 한도 100건 전량을 시세 구독에 사용(종목당 trade+orderbook 2건이므로 이론상 최대 50종목 동시 감시).
- 토픽 예: `trade:kr:005930`, `orderbook:kr:005930`.

## 3. 안 되는 것 100% 구분 (스펙·FAQ 원문 근거)

| # | 불가능 항목 | 근거 (원문 인용/요지) |
|---|---|---|
| N1 | **모의투자(모의계좌) 없음** | openapi.json·overview.md·faq.md 어디에도 모의투자·모의계좌 언급 없음(전수 확인). `.env.example`도 "실계좌 전용 - 모의투자 없음" 명시 → Phase 1은 ShadowFeed로 대체 |
| N2 | **KRX vs NXT 거래소 분리 지정·조회 불가 (SOR 통합 전용)** | faq.md: *"거래소를 지정해 조회하는 파라미터나 거래소를 식별하는 응답 필드는 없습니다"* · *"Open API 주문은 통합(SOR) 모드만 지원"*. 국내 WS는 `trade:kr`/`orderbook:kr` 통합만 존재. (주문 시 422 `investor-exchange-not-integrated` — READ-ONLY 스코프 미발생) |
| N3 | **장전·장후 시간외종가 미지원** | openapi.json /orders description: *"장후시간외 종가 · 장전시간외 종가 등 Open API 로 주문할 수 없는 호가 유형의 주문은 OPEN·CLOSED 목록과 주문 상세 조회 모두에서 조회되지 않습니다"* |
| N4 | **토스 자체 속보·커뮤니티 API 부재** | 40개 경로 어디에도 뉴스·커뮤니티 엔드포인트 없음 → 국내 속보는 C09(DART·네이버·언론 RSS) 담당 |
| N5 | **재무제표·PER·PBR 부재** | 40개 경로 어디에도 재무·밸류에이션 엔드포인트 없음 → C08은 KRX Open API·공공데이터로 보강 |
| N6 | **실시간 투자자별·프로그램 WS 채널 부재 (REST 폴링만 가능)** | asyncapi 5채널 중 시세는 trade/orderbook뿐 — 투자자별·프로그램 매매는 REST 일별 시계열만 존재. 당일 잠정치는 null이었다가 저녁에 확정 |
| N7 | **체결에 매수/매도 구분(aggressor side) 없음** | Trade 스키마 required=[price, volume, timestamp, currency] — 방향 필드 부재 → 체결강도 직접 산출 불가, 호가 잔량 비율로 근사 |
| N8 | **제3자 배포 금지 (본인 매매 전용)** | faq.md: *"API를 통해 제공받는 정보는 투자자 본인의 매매 목적에 한하여 이용하여야 합니다... 제 3자에게 배포하는 행위는 엄격히 금지됩니다"* |
| N9 | 종목별 전일 기준가·등락률 단독 API 없음 | faq.md: *"종목별로 조회하는 API 는 제공하지 않습니다... rankings 조회 응답 항목에만 포함됩니다"* |
| N10 | 최근 체결 과거 페이지네이션 없음 (최대 50건) | faq.md |
| N11 | 국내 1분봉: 2022-11-23 이후만 제공 | faq.md 과거 데이터 항목 |
| N12 | 자동환전 없음 (미국 주식) | faq.md: 422 insufficient-buying-power 거부 |
| N13 | 클라이언트당 토큰 1개 (동시 다중 토큰 불가) | faq.md 인증·접속 |
| N14 | 계정당 WS 동시 연결 2개 한도 | overview.md 웹소켓 연결 |
| N15 | OCO/OTO 조건주문 종목당 1개 | openapi.json: 422 `duplicate-conditional-order` |
| N16 | 조건주문 감시 장(거래소) 선택 불가 | faq.md: *"앱의 '장 상관없이' 설정으로 감시합니다"* |
| **N17** | **앱 내 주문 실행 일체 금지 (소유자 확정)** | 소유자 지침 msg_58d21a08066b(2026-11-27): 자동매매·앱 내 주문 실행 금지, 실제 주문은 사용자가 토스 앱/WTS에서 직접. 앱은 추천 종목 제시까지만 → 주문 쓰기 경로·personal:* 채널 스코프 완전 제외 |

## 4. C10-01~C10-10 히트맵 셀 ↔ 토스 API 필드 1:1 매핑

> 마스터 설계서 §3 C10 셀 정의를 토스 API 실제 필드와 매핑. `result.*`는 REST 응답 래퍼(ApiResponse) 내부 경로. 모든 셀은 READ-ONLY 데이터만으로 산출된다.

| 셀 | 설계서 셀 정의 | 데이터 원천 (커넥터) | 토스 API 필드 (1:1) | 산출 방식 | 판정 |
|---|---|---|---|---|---|
| **C10-01** | NXT 장전 거래대금 급증 | REST candles 1d×21 + rankings | `result.candles[].volume`·`closePrice`, `result.rankings[].tradingAmount` | 당일 누적 거래대금 ÷ 직전 20거래일 평균 ≥ 3 → 점등. NXT 단독 구분 불가(N2)이므로 **통합 기준** | **조건부** — NXT 단독 대신 통합 거래대금으로 축소 |
| **C10-02** | 시초가 눌림 지지 | WS orderbook:kr + REST candles 1m | `data.bids[].price/volume`, `result.candles[].openPrice` | 시초 30분 내 저점(`min(lowPrice)`), 시초가 대비 -3% 이내 눌림에서 bids 최우선 잔량 확대 → 지지 판정 | **가능** |
| **C10-03** | 외국인 순매수 전환 | REST stocks/{symbol}/investor-trading + rankings/investor-trading | `result[].foreigner.netBuyVolume`, 랭킹 `result.foreigner.netBuy[].symbol/netBuyAmount` | 일별 시계열에서 netBuyVolume 부호 전환 감지. 랭킹은 시장 전체 외국인 순매수 상위로 보강 | **조건부** — 일별 단위(당일 잠정치는 저녁 확정), 틱 단위 아님 |
| **C10-04** | 기관 연속 순매수 | REST stocks/{symbol}/investor-trading | `result[].institution.netBuyVolume` (+breakdown 7분류) | 연속 N일(기본 3일) netBuyVolume > 0 → 연속 순매수 | **조건부** — 일별 단위, 당일 잠정치 null 가능 |
| **C10-05** | 프로그램 매수 | REST stocks/{symbol}/program-trades | `result[].arbitrage.netBuyVolume` + `result[].nonArbitrage.netBuyVolume` | 일별 차익/비차익 netBuyVolume 합산 → 임계 초과 시 점등 | **조건부** — 일별 집계, 실시간 아님 |
| **C10-06** | 체결강도 >= 120% | WS trade:kr + orderbook:kr | trade: `data.price/volume`, orderbook: `data.bids[]/asks[]` | 공식 체결강도 필드가 없어(N7) **호가 잔량 근사**: 누적 매수호가 잔량 ÷ 누적 매도호가 잔량 × 100 | **조건부** — 호가 잔량비 근사, 공식 체결강도 아님 |
| C10-07 | 거래대금 3x+ 폭증 | WS trade:kr + REST candles 1m | `data.price×volume` 누적, `result.candles[].volume×closePrice` | 최근 5분 거래대금 ÷ 직전 20거래일 분당 평균 ≥ 3 → 점등 | **가능** |
| **C10-08** | 과매도 VWAP 회복 | WS trade:kr + REST candles 1m | trade `data.price/volume`, candle `closePrice/volume` | 세션 누적 VWAP = Σ(price×volume)/Σ(volume) — 당일 저점 대비 VWAP 상향 돌파 | **가능** |
| **C10-09** | 대장→2등주 확산 | REST rankings + sectors + market-indicators/prices | `result.rankings[]` (rank, symbol, price.changeRate, tradingAmount), `result.sectors[]`(sectorId, depth), 섹터 랭킹 `changeRate` | 동일 섹터(sectors 그룹핑) 내 대장주 대비 2등주 changeRate·거래대금 배율 역전 감지 | **가능** |
| **C10-10** | 단기 과열 경보 | REST stocks/{symbol}/warnings + price-limits + short-selling | `result[].warningType` (enum: **OVERHEATED, INVESTMENT_WARNING, INVESTMENT_RISK, LIQUIDATION_TRADING, VI_STATIC_AND_DYNAMIC, VI_STATIC, VI_DYNAMIC, STOCK_WARRANTS**), 상/하한가, 공매도 비중 | warningType=OVERHEATED/VI_* 활성 경보 + 상한가 근접도·공매도 비중 급등 보조 | **가능** (공식) |

## 5. 주문 기능 스코프 제외(Zero Order Surface)에 따른 단순화 및 이점

> 기존 설계(마스터 설계서 v2.0 §5-4)는 장중 갈아타기 `1-CLICK ROTATE` 주문 실행 상태 머신(OCO 취소 → 매도 체결 WS 확인 → 신규 매수(clientOrderId 10분 멱등) → OCO 재등록)을 상정했다. **소유자 확정(2026-11-27)에 따라 주문 실행 기능을 스코프에서 완전히 제외**하며, 상태 머신은 삭제하고 그 자리에 아래 단순화·이점을 확정한다.

### 5.1 사라지는 위험·복잡도 (주문 경로를 아예 쓰지 않으므로)

| 제거된 위험 | 원래 위험 내용 (감사 지식) | 제거 효과 |
|---|---|---|
| **모의투자 서버 부재 리스크** | 주문 경로를 검증할 모의계좌가 없어 실계좌로 첫 테스트를 해야 하는 부담 | 주문 코드 자체가 없어 "주문 검증 불가" 문제가 성립하지 않음 — ShadowFeed는 이제 시세 파이프라인 검증용으로만 존재 |
| **SOR 통합거래소 주문 제약** | 거래소(KRX/NXT) 지정 불가, 계좌의 투자자지시 거래소가 통합이 아니면 422 `investor-exchange-not-integrated` | 주문을 내지 않으므로 계좌 거래소 설정과 무관하게 시세·수급만으로 앱 기능 완결 |
| **409 opposite-pending-order-exists** | 동일 종목 반대 방향 대기 주문 충돌 — ROTATE 매수 단계의 핵심 장애점 | 발생 원천 자체가 없음 |
| **422 investor-exchange-not-integrated** | 통합(SOR) 설정 아닌 계좌의 주문 거부 | 발생 원천 자체가 없음 |
| **clientOrderId 멱등성 관리** | 10분 유효 멱등 키 생성·추적, 409 request-in-progress / 422 idempotency-key-conflict 처리, 10분 경과 재발주 위험 | 멱등 키·재시도 로직 전부 불필요 |
| **장초 주문 TPS 축소 위험** | ORDER_INFO 6→3TPS(09:00~09:10) 등 주문 계열 그룹 한도 관리 | ORDER·ORDER_INFO·CONDITIONAL_ORDER 그룹을 아예 사용하지 않음 — Rate Limit 관리 대상이 읽기 그룹으로만 한정 |
| 그 외 | 조건주문 종목당 1개 제한(422 duplicate-conditional-order), 조건주문 수정의 취소+재생성(ID 교체), 주문 어뷰징 스로틀, 1억원 이상 confirmHighValueOrder 확인 | 전부 스코프 외 |

### 5.2 앱의 새 책임 정의 (주문 없는 조종석)

1. **추천 종목 제시**: 오늘 매수 검토 후보 #1~#3을 근거(히트맵 셀·U/K 수렴 게이트)·참고 매수가·목표가·손절가 가이드와 함께 표시. **주문 접수 UI는 존재하지 않는다.**
2. **가격 가이드**: 참고 매수가(눌림 지지·VWAP 회복 레벨), 목표가(직전 고점·익절 배율), 손절가(STOP 레벨)는 토스 시세 데이터로 산출한 **참고값**이며, 사용자가 토스 앱/WTS에서 직접 주문할 때 참조한다. 손절가·목표가는 사용자가 토스 앱에서 OCO(SINGLE/OCO 조건주문)로 직접 등록할 수 있도록 값만 제공.
3. **실시간 수급·호가·리스크 모니터링**: C10-01~C10-10 셀을 realtime-trade/orderbook + 읽기 전용 REST로 구동. 보유 종목 리스크 감시는 사용자가 명시적으로 계좌 연동(선택적 읽기 전용 holdings)을 켠 경우에만 동작.
4. **사용자 직접 주문 안내**: 추천 종목 확인 후 실제 주문은 사용자가 토스 앱/WTS에서 직접. 앱은 주문 결과를 대행·전송하지 않는다.
5. **당일 완결 리듬**: 15:10 신규 추천 잠금 → 15:18 청산 검토 알림(알림만, 실행 없음) → 15:20 이후 EOD Flat 판정은 **사용자의 실제 정리 여부를 시세(보유량 연동 시)로 확인하는 감시**로 전환 — 앱이 정리 주문을 내지 않는다.

### 5.3 남는 기술적 과제 (READ-ONLY 영역)

- 시세 LOSSY 채널의 유실 — REST 재조회로 보정(기존 설계 유지).
- WS 2연결·180초 PING·100구독 한도 관리(§2.2).
- 단일 토큰 락(REST+WS가 같은 토큰 공유) — 주문이 없어도 토큰 관리는 그대로 필요.
- ACCOUNT 1TPS 계좌 목록 캐시 — 선택적 계좌 연동 ON 시에만 해당.

## 6. 되는 것 / 조건부 / 안 되는 것 완결 정리

### 되는 것 (READ-ONLY 스코프 내, T0 공식 지원)

1. KRX+NXT **통합** 실시간 체결·호가 WS 구독(trade:kr, orderbook:kr — 전체 스냅샷 호가).
2. 시세·캔들·상하한가·종목 마스터·매수 유의사항 조회(MARKET_DATA 15TPS / MARKET_DATA_CHART 20TPS).
3. 일별 투자자별·프로그램·공매도 시계열(STOCK_TRADING_TREND 10TPS).
4. 랭킹(거래대금·거래량·등락률·투자자별 순매수 상위) — 추천 풀링 원천.
5. 섹터 계층·섹터 랭킹 — 대장→2등주 확산 판정의 그룹핑.
6. 장 운영 시간(통합 세션) — 감시 활성 시간·EOD 판정 게이트.
7. 환율·지수 현재가 — 매크로 보조.
8. 시초가/눌림/VWAP/거래대금 배율 산출(체결·캔들·호가 조합).
9. 선택적 읽기 전용 계좌 조회(accounts/holdings, 기본 OFF) — 보유 종목 리스크 감시 보조.

### 조건부 (가능하나 제약·근사 동반)

| 항목 | 조건·제약 |
|---|---|
| C10-01 "NXT 장전" | 거래소 분리 불가(N2) → 통합 거래대금 급증으로 재정의 |
| C10-03/04/05 수급 셀 | **일별 REST 폴링**만 가능, 당일 잠정치는 null→저녁 확정. 실시간 아님 |
| C10-06 체결강도 | 공식 필드 없음(N7) → 호가 잔량 비율 근사로 재정의 필요 |
| 목표가·손절가 가이드 | 앱이 제시하는 참고값 — 사용자가 토스 앱에서 직접 주문·OCO 등록할 때의 참조 |
| 계좌 연동(선택적) | ACCOUNT 1TPS — 캐시(TTL 1시간) 필수, 기본 OFF |
| 실시간 투자자별 수급 | 일별 집계 + 잠정치 지연 — 틱 단위 수급은 체결 틱에서 직접 추정 불가(N7) |

### 안 되는 것 (§3 표 N1~N17 참조)

모의투자, KRX/NXT 분리 지정·조회, 장전·장후 시간외종가, 토스 속보·커뮤니티, 재무제표·PER·PBR, 실시간 투자자별·프로그램 WS, 체결 방향 구분, 제3자 배포, 종목별 기준가 단독 API, 체결 과거 페이지네이션, 2022-11-23 이전 1분봉, 자동환전, 다중 토큰, 3개 이상 WS 연결, OCO 종목 2개 이상, 조건주문 감시 거래소 선택, **그리고 소유자 확정에 따라 앱 내 주문 실행·자동매매 전체(N17) — 영구 스코프 제외**.

## 7. 위험·운영 노트 (READ-ONLY 관점)

1. **토큰 단일성**: 프로세스를 나눠도 토큰은 하나. TokenManager 락 없이 임의 발급 시 상호 무효화(401 token-revoked) 장애 — REST+WS가 같은 토큰 공유.
2. **WS 연결 2개 한도**: 재연결 전 기존 연결 종료 습관화 — 초과 연결은 오래된 연결이 조용히 끊어져 구독 유실의 원인.
3. **LOSSY 시세 채널**: 유실 감지 수단 없음 — 셀 판단의 마지막 진실은 REST 재조회.
4. **허용 IP**: 클라우드/서버리스처럼 공인 IP가 바뀌는 환경은 403 — 고정 IP 환경 필수.
5. **데이터 이용**: 본인 매매 목적 한정, 제3자 배포 금지 — 리포트에도 원시 틱 데이터를 외부 공유하지 않는다.
6. **스코프 침범 방지**: 어떤 상황에서도 앱이 주문 경로를 호출하지 않는다 — 커넥터 명세의 `order_surface` 정책과 코드 리뷰 게이트로 강제. 추천→사용자 직접 주문의 인적 경로를 코드가 대행하지 않는다.
7. **probe 한계**: 실계좌 키·허용 IP가 있어야 실연 검증 가능 — 이번 감사는 스펙 대조(static) 검증이며 실연(probe)은 키 발급 후 수행.

## 8. 교차 검증 요약 (openapi.json ↔ 산출물)

| 검증 항목 | 방법 | 결과 |
|---|---|---|
| REST 경로 1:1 | `c10_toss_openapi_rest.spec.json`의 `spec_paths` 20개 × `openapi.json` 40경로 존재 대조 + 메서드 대조 | 20/20 경로 존재·메서드 일치(20 GET + token POST). 미포함 20경로는 주문 계열 11경로(스코프 제외) + 미사용 조회 9경로(stocks/all, credit-trades, securities-lending, market-calendar/US, market-indicators 2경로, sectors 상세 3경로) |
| 주문 쓰기 배제 | `spec_methods`에 POST /orders*, conditional-orders 쓰기, DELETE 존재 여부 확인 | 0개 — 유일한 POST는 /oauth2/token |
| WS 채널 | `c10_toss_openapi_ws.spec.json`의 `spec_channels` 3개(connection, realtime-trade, realtime-orderbook) ⊂ asyncapi.json 5채널 | 3/3 모두 실채널. `excluded_asyncapi_channels`에 realtime-order·realtime-conditional-order 명시 |
| Rate Limits 그룹 | 43 operation 전수 파싱, 그룹별 TPS 표 1.1과 대조 | 43/43 일치 |
| 장초 특례 | overview.md Rate Limits 표 원문 대조 | ORDER 10TPS 유지 / ORDER_INFO 6→3 축소 확인 (READ-ONLY 스코프에서는 미사용 그룹) |
| 계좌 헤더 | AccountSeq $ref 적용 operation 16개 추출 | READ-ONLY 스코프에서는 선택적 accounts/holdings 읽기에만 필요로 명세 반영 |
| 에러 코드 | openapi.json 에러 응답 표 전수 인용 | overview.md 에러 표와 일치 — 주문 계열 409/422는 명세의 `order_rest_errors_never_seen`으로 분류 |
| WS 한도 | overview.md + asyncapi connection 채널 대조 | 2연결/100구독/5선언-초/180초/60초 PING 일치 |
| 스키마 준수 | route_schema.json required/enums/pattern 자동 검증 | 193/193 PASS (이전 커밋 기준; 재작성 후 재실행 요약은 worker_done 참조) |

---

*본 보고서는 토스증권 공식 OpenAPI/AsyncAPI 스펙에만 근거하며, 비공개 웹(WTS/MTS 내부 API) 스크래핑·우회 정보는 일절 포함하지 않는다.*
*주문 실행 기능은 소유자 확정(2026-11-27)에 따라 스코프에서 완전히 제외되었다 — 본 보고서의 주문 관련 기술은 감사 지식이며 구현 대상이 아니다.*
