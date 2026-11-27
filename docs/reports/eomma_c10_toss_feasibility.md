# C10 토스증권 Open API 계약 및 가능/불가능 정밀 감사 보고서

> 작성: C10 엄마 워커 (8-에이전트 군단, 토스증권 및 거래/상태머신 담당)
> 검증 기준: `specs/tossinvest/openapi.json` v1.2.31 (REST, 40 paths) · `specs/tossinvest/asyncapi.json` v1.2.3 (WS, 5 channels) · `specs/tossinvest/overview.md` · `specs/tossinvest/faq.md` · `rea-evidence/toss_dev_portal.evidence.json`
> 산출물: `connectors/c10_toss_openapi_rest.spec.json` · `connectors/c10_toss_openapi_ws.spec.json` · `connectors/c10_shadow_feed.spec.json` · `config/toss_rate_limits.json`

---

## 0. 감사 방법 (Source-First)

- 모든 엔드포인트·헤더·TPS·에러 코드는 스펙 파일(`openapi.json`/`asyncapi.json`)에서 **직접 추출**하여 인용했다. 추측·외부 문서 참조 없음.
- 40개 경로 × 43 operation의 `**Rate Limits Group**:` 표기를 전수 파싱해 그룹별 TPS 매핑을 확정했다.
- REA 증거(`rea-evidence/toss_dev_portal.evidence.json`)는 개발자 포털 캡처로, 공식 `openapi.tossinvest.com/openapi-docs/latest/{openapi,asyncapi}.json` 다운로드가 확인된다 — 본 워크트리의 스펙이 포털 원본과 동일 출처임을 뒷받침한다.

## 1. REST 엔드포인트 전수 감사 (openapi.json v1.2.31, 40 paths)

### 1.1 카테고리·그룹별 엔드포인트 목록 (operation 43개)

| 태그 | 엔드포인트 (메서드) | Rate Limits Group | TPS |
|---|---|---|---|
| Auth | `POST /oauth2/token` | AUTH | 5 |
| Market Data | `GET /api/v1/orderbook` | MARKET_DATA | 15 |
| Market Data | `GET /api/v1/prices` | MARKET_DATA | 15 |
| Market Data | `GET /api/v1/trades` | MARKET_DATA | 15 |
| Market Data | `GET /api/v1/price-limits` | MARKET_DATA | 15 |
| Market Data | `GET /api/v1/candles` | MARKET_DATA_CHART | 20 |
| Stock Info | `GET /api/v1/stocks` | STOCK | 5 |
| Stock Info | `GET /api/v1/stocks/all` | STOCK_ALL | 1 |
| Stock Info | `GET /api/v1/stocks/{symbol}/warnings` | STOCK | 5 |
| Stock Info | `GET /api/v1/stocks/{symbol}/investor-trading` | STOCK_TRADING_TREND | 10 |
| Stock Info | `GET /api/v1/stocks/{symbol}/program-trades` | STOCK_TRADING_TREND | 10 |
| Stock Info | `GET /api/v1/stocks/{symbol}/short-selling` | STOCK_TRADING_TREND | 10 |
| Stock Info | `GET /api/v1/stocks/{symbol}/credit-trades` | STOCK_TRADING_TREND | 10 |
| Stock Info | `GET /api/v1/stocks/{symbol}/securities-lending` | STOCK_TRADING_TREND | 10 |
| Market Info | `GET /api/v1/exchange-rate` | MARKET_INFO | 3 |
| Market Info | `GET /api/v1/market-calendar/KR` | MARKET_INFO | 3 |
| Market Info | `GET /api/v1/market-calendar/US` | MARKET_INFO | 3 |
| Ranking | `GET /api/v1/rankings` | RANKING | 5 |
| Ranking | `GET /api/v1/rankings/investor-trading` | RANKING | 5 |
| Market Indicators | `GET /api/v1/market-indicators/prices` | MARKET_INDICATOR | 10 |
| Market Indicators | `GET /api/v1/market-indicators/{symbol}/candles` | MARKET_INDICATOR_CHART | 5 |
| Market Indicators | `GET /api/v1/market-indicators/{symbol}/investor-trading` | MARKET_INDICATOR | 10 |
| Sector | `GET /api/v1/sectors` | SECTOR | 5 |
| Sector | `GET /api/v1/sectors/rankings` | SECTOR_RANKING | 5 |
| Sector | `GET /api/v1/sectors/{sectorId}` | SECTOR | 5 |
| Sector | `GET /api/v1/sectors/{sectorId}/stocks` | SECTOR | 5 |
| Sector | `GET /api/v1/sectors/{sectorId}/etfs` | SECTOR | 5 |
| Account | `GET /api/v1/accounts` | ACCOUNT | **1** |
| Asset | `GET /api/v1/holdings` | ASSET | 5 |
| Transaction | `GET /api/v1/transactions` | TRANSACTION | 5 |
| Order History | `GET /api/v1/orders` | ORDER_HISTORY | 5 |
| Order | `POST /api/v1/orders` | ORDER | 10 |
| Order History | `GET /api/v1/orders/{orderId}` | ORDER_HISTORY | 5 |
| Order | `POST /api/v1/orders/{orderId}/modify` | ORDER | 10 |
| Order | `POST /api/v1/orders/{orderId}/cancel` | ORDER | 10 |
| Conditional Order | `POST /api/v1/conditional-orders` | CONDITIONAL_ORDER | 5 |
| Cond. Order History | `GET /api/v1/conditional-orders` | CONDITIONAL_ORDER_HISTORY | 10 |
| Cond. Order History | `GET /api/v1/conditional-orders/{conditionalOrderId}` | CONDITIONAL_ORDER_HISTORY | 10 |
| Conditional Order | `DELETE /api/v1/conditional-orders/{conditionalOrderId}` | CONDITIONAL_ORDER | 5 |
| Conditional Order | `POST /api/v1/conditional-orders/{conditionalOrderId}/modify` | CONDITIONAL_ORDER | 5 |
| Order Info | `GET /api/v1/buying-power` | ORDER_INFO | 6 (장초 3) |
| Order Info | `GET /api/v1/sellable-quantity` | ORDER_INFO | 6 (장초 3) |
| Order Info | `GET /api/v1/commissions` | ORDER_INFO | 6 (장초 3) |

### 1.2 필수 헤더·인증 계약

| 항목 | 계약 (스펙 인용) |
|---|---|
| 토큰 발급 | `POST /oauth2/token`, Client Credentials Grant, `application/x-www-form-urlencoded` (`grant_type=client_credentials&client_id=...&client_secret=...`) |
| Bearer | `Authorization: Bearer {access_token}` — 모든 API 필수 (openapi.json global security: `oauth2ClientCredentials`) |
| 계좌 헤더 | `X-Tossinvest-Account: {accountSeq}` — **16개 operation**(accounts, holdings, transactions, orders 생성/목록/상세/정정/취소, conditional-orders 등록/목록/상세/수정/취소, buying-power, sellable-quantity, commissions)에 `components.parameters.AccountSeq`(in=header, required=true)로 적용. 스펙 인용: *"API 요청 시 사용할 계좌의 accountSeq. GET /api/v1/accounts 응답의 accountSeq 값을 사용합니다."* |
| 허용 IP | WTS 설정 > Open API > 허용 IP 관리 등록 필수 — 미등록 IP는 403 (토큰 발급은 OAuth2 형식 `access_denied`). 고정 IP 확보 필수 |
| 단일 토큰 | *"클라이언트당 유효한 토큰은 1개입니다. 새로 발급하면 직전 토큰은 즉시 무효화되어 `401 token-revoked`"* (faq.md) → 단일 TokenManager + 뮤텍스 락으로 전 모듈 공유 |

### 1.3 장초(09:00~09:10 KST) 특례 — 스펙 원문 대조 결과

| 그룹 | 평시 | 장초 09:00~09:10 | 스펙 원문 |
|---|---|---|---|
| **ORDER** | 초당 10회 | **초당 10회 (축소 없음)** | overview.md: "`ORDER` \| 초당 최대 10회 \| 09:00 ~ 09:10 KST: **초당 최대 10회**" |
| **ORDER_INFO** | 초당 6회 | **초당 3회로 축소** | overview.md: "`ORDER_INFO` \| 초당 최대 6회 \| 09:00 ~ 09:10 KST: **초당 최대 3회**" |

> **과제 서술 대비 교정 노트**: 과제문에는 "ORDER[장초 09:00~09:10 축소 포함]"으로 적혀 있으나, 스펙 원문 기준 장초에 **축소되는 그룹은 ORDER_INFO(6→3)이고 ORDER는 10TPS 유지**다. `config/toss_rate_limits.json`에는 스펙 원문대로 반영했다(과제 요구보다 스펙이 원천).

### 1.4 에러 코드 계약 (스펙 에러 표 전수 인용)

| HTTP | 에러 코드 | 의미 |
|---|---|---|
| 400 | `invalid-request` | 요청 유효성 실패(호가 유형·방향·수량·금액·파라미터 누락 등) |
| 400 | `confirm-high-value-required` | 1억원 이상 주문에 `confirmHighValueOrder: true` 누락 |
| 400 | `account-header-required` | `X-Tossinvest-Account` 헤더 누락 |
| 400 | `unsupported-ranking-duration` | TOP_GAINERS/LOSERS에 duration=realtime 불가 |
| 400 | `unsupported-symbol` | 지원하지 않는 시장 지표 심볼 |
| 400 | `unsupported-market` | KR 전용 API에 다른 시장 요청 |
| 401 | `invalid-token` / `edge-blocked` / `expired-token` / `token-revoked` / `login-user-not-found` | 토큰 무효/누락/만료/폐기(재발급으로 대체)/로그인 정보 없음 |
| 403 | `edge-blocked` / `ip-not-allowed` / `forbidden` | 미허용 요청 / **허용 IP 미등록** / 권한 부족 |
| 404 | `edge-blocked` / `stock-not-found` / `exchange-rate-not-found` / `account-not-found` / `order-not-found` / `conditional-order-not-found` / `sector-not-found` | 리소스 없음 |
| 409 | `request-in-progress` | 동일 clientOrderId 처리 중 |
| 409 | `already-filled` / `already-canceled` / `already-modified` / `already-rejected` / `already-processing` | 정정·취소 대상 상태 충돌 |
| 409 | `opposite-pending-order-exists` | **동일 종목 반대 방향 체결 대기 주문 존재 — ROTATE 핵심 장애점** |
| 422 | `insufficient-buying-power` / `order-hours-closed` / `stock-restricted` / `price-out-of-range` / `order-type-not-allowed` / `prerequisite-required` / `market-not-supported-for-stock` / **`investor-exchange-not-integrated`** / `amount-order-outside-regular-hours` / `modify-restricted` / `cancel-restricted` / `insufficient-sellable-quantity` / `order-limit-exceeded` / `duplicate-conditional-order` / `condition-already-met` / **`idempotency-key-conflict`** / `account-restricted` / `max-order-amount-exceeded` | 주문 접수 불가 사유 |
| 429 | `edge-rate-limit-exceeded` / `rate-limit-exceeded` | TPS 초과 — Retry-After 대기 + 지수 백오프 |

## 2. WebSocket 감사 (asyncapi.json v1.2.3, 5 channels)

### 2.1 채널·메시지 스키마

| 채널 | 송신(클라이언트→서버) | 수신 | 핵심 스키마 (스펙 직접 인용) |
|---|---|---|---|
| `connection` | PING(텍스트 "PING" 4글자), 구독 선언 배열 | `subscriptions` ack, `error` 프레임, `pong` | ack required=[type, subscribed, rejected]; error required=[type, error]; pong required=[type] |
| `realtime-trade` | 선언 `{"type":"trade:kr","codes":["005930"]}` | `message` 프레임 | data required=[**price, volume, timestamp, currency**] — 체결가·체결량·체결시각·통화. **매수/매도 구분 필드 없음** |
| `realtime-orderbook` | 선언 `{"type":"orderbook:kr","codes":["005930"]}` | `message` | data required=[timestamp?, **currency, asks, bids**] — asks 낮은 가격순/bids 높은 가격순 **전체 스냅샷(증분 없음)** |
| `realtime-order` | 선언 `{"type":"personal:order","codes":["3"]}` (accountSeq 문자열) | `message` | data required=[event, accountSeq, order]. event enum: **PENDING/PARTIAL_FILL/FILL/CANCELING/CANCELED/REPLACING/REPLACED/REJECTED/CANCEL_REJECTED/REPLACE_REJECTED** |
| `realtime-conditional-order` | 선언 `{"type":"personal:conditional-order","codes":["3"]}` | `message` | data required=[event, accountSeq, conditionalOrder]. event enum: **WATCHING/ORDERING/ORDERED/COMPLETED/PAUSED/EXPIRED/CANCELED/MODIFIED** |

- topic 형식: `trade:kr:{symbol}`, `orderbook:kr:{symbol}`, `personal:order:{accountSeq}`, `personal:conditional-order:{accountSeq}`.
- `data.order`는 `GET /api/v1/orders/{orderId}`와 동일 모양이나 **`execution.filledAt` 미포함** — 매도 체결 확정 시각은 REST 상세로 보강.
- 조건주문 `first/second` leg: type enum **STOP(가격 하락)·PROFIT_RATE(목표 수익률)**, leg status에 HOLDING 포함.

### 2.2 연결·구독·한도 계약

| 항목 | 값 | 스펙 인용 |
|---|---|---|
| 핸드셰이크 | `Authorization: Bearer` 헤더, TLS 필수. 101/401/403/503 | asyncapi connection 채널 description |
| 구독 모델 | **선언형 Full-Replace**: JSON 배열 1개 = 구독 전체. 빠진 항목 자동 해제, `[]` = 전체 해제, subscribe/unsubscribe 액션 없음 | asyncapi declare payload: *"배열 1개가 곧 현재 구독 전체입니다(선언형 full-replace)... subscribe/unsubscribe 액션은 없습니다."* |
| 동시 연결 | **계정당 2개** — 초과 시 새 연결 수락, **가장 오래된 연결이 서버에 의해 조용히 종료** | overview.md: *"계정당 동시 연결 최대 2개 — 초과해 연결하면 새 연결이 수락되고, 가장 오래된 연결이 서버에 의해 종료됩니다."* |
| 구독 수 | 연결당 **100건** (codes 합산, 채널×종목 조합; personal:order의 accountSeq도 1건) | overview.md: *"연결당 구독 수 \| 100건 (codes 합산 — 주문 accountSeq 포함)"* |
| 선언 빈도 | 5회/초 — 초과 시 `rate-limit-exceeded`(Retry-After 헤더 없음, 약 1초 대기 후 재선언) | overview.md WS Rate Limits 표 |
| 무응답 단절 | **180초** — 클라이언트 수신 없으면 종료, 서버 푸시는 타이머 리셋 안 함 | overview.md: *"서버는 클라이언트로부터의 수신이 180초간 없으면 연결을 종료합니다. 서버가 보내주는 데이터는 이 타이머를 리셋하지 않으므로..."* |
| PING 권장 | **60초 간격** | overview.md: *"180초 이내 주기로 PING 을 보내세요(60초 간격 권장)"* |
| 토큰 재검증 | 연결 중에도 재검증 — 만료·재발급·삭제·IP 제외·계좌 부적격 시 `auth-revoked` 프레임 직후 연결 종료 | asyncapi connection 채널 |
| 전달 보장 | trade/orderbook **LOSSY**(유실 감지 sequence 없음), personal:order/conditional-order **LOSSLESS**(backlog 유지, 수신 2초 정지 시 연결 종료, 세션 내 한정) | overview.md 데이터 전달 보장 표 |
| 재동기화 | 재연결 후 `GET /api/v1/orders` + `GET /api/v1/conditional-orders`로 상태 재동기화 필수 | overview.md: *"연결이 끊긴 구간의 이벤트는 다시 전달되지 않으므로..."* |

## 3. 안 되는 것 100% 구분 (스펙·FAQ 원문 근거)

| # | 불가능 항목 | 근거 (원문 인용/요지) |
|---|---|---|
| N1 | **모의투자(모의계좌) 없음** | openapi.json·overview.md·faq.md 어디에도 모의투자·모의계좌 언급 없음(전수 확인). `.env.example`도 "실계좌 전용 - 모의투자 없음" 명시 → Phase 1은 ShadowFeed로 대체 |
| N2 | **KRX vs NXT 거래소 분리 지정·조회 불가 (SOR 통합 전용)** | faq.md: *"거래소를 지정해 조회하는 파라미터나 거래소를 식별하는 응답 필드는 없습니다"* · *"Open API 주문은 통합(SOR) 모드만 지원해 거래소를 지정한 주문 자체가 불가능"*. 국내 WS는 `trade:kr`/`orderbook:kr` 통합만 존재. 계좌의 투자자지시 거래소가 통합이 아니면 422 `investor-exchange-not-integrated` |
| N3 | **장전·장후 시간외종가 미지원** | openapi.json /orders description: *"장후시간외 종가 · 장전시간외 종가 등 Open API 로 주문할 수 없는 호가 유형의 주문은 OPEN·CLOSED 목록과 주문 상세 조회 모두에서 조회되지 않습니다"* |
| N4 | **토스 자체 속보·커뮤니티 API 부재** | 40개 경로 어디에도 뉴스·커뮤니티 엔드포인트 없음(전수 확인) → 국내 속보는 C09(DART·네이버·언론 RSS) 담당 |
| N5 | **재무제표·PER·PBR 부재** | 40개 경로 어디에도 재무·밸류에이션 엔드포인트 없음 → C08은 KRX Open API·공공데이터로 보강 |
| N6 | **실시간 투자자별·프로그램 WS 채널 부재 (REST 폴링만 가능)** | asyncapi 5채널 중 시세는 trade/orderbook뿐 — 투자자별·프로그램 매매는 REST 일별 시계열(stocks/{symbol}/investor-trading, program-trades)만 존재. **당일 잠정치는 null이었다가 저녁에 확정치 반영**(스펙: *"당일 잠정 기록은 개인 잠정치로 채워지지 않아 null"*) |
| N7 | **체결에 매수/매도 구분(aggressor side) 없음** | Trade 스키마 required=[price, volume, timestamp, currency] — 방향 필드 부재 → 체결강도(매수체결량/매도체결량) 직접 산출 불가, 호가 잔량 비율로 근사 |
| N8 | **제3자 배포 금지 (본인 매매 전용)** | faq.md: *"API를 통해 제공받는 정보는 투자자 본인의 매매 목적에 한하여 이용하여야 합니다... 제 3자에게 배포하는 행위는 엄격히 금지됩니다"* |
| N9 | 종목별 전일 기준가·등락률 단독 API 없음 | faq.md: *"종목별로 조회하는 API 는 제공하지 않습니다... rankings 조회 응답 항목에만 포함됩니다"* |
| N10 | 최근 체결 과거 페이지네이션 없음 (최대 50건) | faq.md: *"최근 체결은 과거 방향 페이지네이션 파라미터가 없어 당일 전체 체결을 조회할 수 없습니다"* |
| N11 | 국내 1분봉: 2022-11-23 이후만 제공 | faq.md 과거 데이터 항목 |
| N12 | 자동환전 없음 (미국 주식) | faq.md: 422 insufficient-buying-power 거부 |
| N13 | 클라이언트당 토큰 1개 (동시 다중 토큰 불가) | faq.md 인증·접속 — 프로세스별 별도 발급 시 서로 무효화 |
| N14 | 계정당 WS 동시 연결 2개 한도 | overview.md 웹소켓 연결 |
| N15 | OCO/OTO 조건주문 종목당 1개 | openapi.json: 422 `duplicate-conditional-order` *"동일 종목에 이미 그룹 조건주문(OCO/OTO)이 있습니다 (OCO·OTO 는 종목당 1개 / SINGLE 은 제한 없음)"* |
| N16 | 조건주문 감시 장(거래소) 선택 불가 | faq.md: *"선택할 수 없습니다. Open API 로 등록한 조건주문은 앱의 '장 상관없이' 설정으로 감시합니다"* |

## 4. C10-01~C10-10 히트맵 셀 ↔ 토스 API 필드 1:1 매핑

> 마스터 설계서 §3 C10 셀 정의를 토스 API 실제 필드와 매핑. `result.*`는 REST 응답 래퍼(ApiResponse) 내부 경로.

| 셀 | 설계서 셀 정의 | 데이터 원천 (커넥터) | 토스 API 필드 (1:1) | 산출 방식 | 판정 |
|---|---|---|---|---|---|
| **C10-01** | NXT 장전 거래대금 급증 | REST candles 1d×21 + rankings | `result.candles[].volume`·`closePrice`, `result.rankings[].tradingAmount` | 당일 누적 거래대금 ÷ 직전 20거래일 평균 ≥ 3 → 점등. NXT 단독 구분 불가(N2)이므로 **통합 기준** | **조건부** — NXT 단독 대신 통합 거래대금으로 축소 |
| **C10-02** | 시초가 눌림 지지 | WS orderbook:kr + REST candles 1m | `data.bids[].price/volume`, `result.candles[].openPrice` | 시초 30분 내 저점(`min(lowPrice)`), 시초가 대비 -3% 이내 눌림에서 bids 최우선 잔량 확대 → 지지 판정 | **가능** |
| **C10-03** | 외국인 순매수 전환 | REST stocks/{symbol}/investor-trading + rankings/investor-trading | `result[].foreigner.netBuyVolume` (buyVolume, sellVolume 동시 취득), 랭킹 `result.foreigner.netBuy[].symbol/netBuyAmount` | 일별 시계열에서 netBuyVolume 부호 전환 감지. 랭킹은 시장 전체 외국인 순매수 상위로 보강 | **조건부** — 일별 단위(당일 잠정치는 저녁 확정), 틱 단위 아님 |
| **C10-04** | 기관 연속 순매수 | REST stocks/{symbol}/investor-trading | `result[].institution.netBuyVolume` (+breakdown 7분류) | 연속 N일(기본 3일) netBuyVolume > 0 → 연속 순매수 | **조건부** — 일별 단위, 당일 잠정치 null 가능 |
| **C10-05** | 프로그램 매수 | REST stocks/{symbol}/program-trades | `result[].arbitrage.netBuyVolume` + `result[].nonArbitrage.netBuyVolume` | 일별 차익/비차익 netBuyVolume 합산 → 임계 초과 시 점등 | **조건부** — 일별 집계, 실시간 아님 |
| **C10-06** | 체결강도 >= 120% | WS trade:kr + orderbook:kr | trade: `data.price/volume`, orderbook: `data.bids[]/asks[]` | 공식 체결강도 필드가 없어(N7) **호가 잔량 근사**: 누적 매수호가 잔량 ÷ 누적 매도호가 잔량 × 100. 체결 틱 방향 구분 불가 | **조건부** — 호가 잔량비 근사, 공식 체결강도 아님 |
| **C10-06b** | (보강) 체결강도 대체 원천 | REST stocks/{symbol}/investor-trading | `result[].foreigner/institution/individual.netBuyVolume` | 일별 수급으로 방향성 보조 판단 | 보조 |
| C10-07 | 거래대금 3x+ 폭증 | WS trade:kr + REST candles 1m | `data.price×volume` 누적, `result.candles[].volume×closePrice` | 최근 5분 거래대금 ÷ 직전 20거래일 분당 평균 ≥ 3 → 점등 | **가능** |
| **C10-08** | 과매도 VWAP 회복 | WS trade:kr + REST candles 1m | trade `data.price/volume`, candle `closePrice/volume` | 세션 누적 VWAP = Σ(price×volume)/Σ(volume) — 체결 틱·1분봉으로 산출, 당일 저점 대비 VWAP 상향 돌파 | **가능** |
| **C10-09** | 대장→2등주 확산 | REST rankings + market-indicators/prices | `result.rankings[]` (rank, symbol, price.changeRate, tradingAmount) | 시총 대장주 대비 동일 섹터 2등주 changeRate·거래대금 배율 역전 감지 | **가능** |
| **C10-10** | 단기 과열 경보 | REST stocks/{symbol}/warnings + price-limits | `result[].warningType` (enum: **OVERHEATED, INVESTMENT_WARNING, INVESTMENT_RISK, LIQUIDATION_TRADING, VI_STATIC_AND_DYNAMIC, VI_STATIC, VI_DYNAMIC, STOCK_WARRANTS**), exchange, startDate/endDate | warningType=OVERHEATED/VI_* 활성 경보 + 상한가 근접도 보조 | **가능** (공식) |

## 5. 1-CLICK ROTATE 상태 머신 설계

> 목표: 장중 갈아타기(매도 → 신규 매수 → OCO 재등록)를 부분 체결·장애에도 안전하게. 모든 실주문은 사용자 1-CLICK 승인 후에만 실행되며(비자동매매 원칙), 영속 상태로 재시작 시에도 이어간다.

### 5.1 상태 정의 (영속 저장: SQLite `shadow_orders` 확장)

| 상태 | 의미 | 다음 전이 (트리거) |
|---|---|---|
| `IDLE` | 대기 | 사용자 ROTATE 승인 클릭 |
| `CANCEL_OCO` | 기존 OCO 조건주문 취소 중 | DELETE conditional-orders 204 → `WAIT_SELL_CANCEL`; 409 already-processing → 재시도(백오프) |
| `WAIT_SELL_CANCEL` | 보유 매도 주문 잔존 확인·정리 중 | GET orders?status=OPEN(symbol) — 매도 잔존 없음 → `PLACE_SELL`; 잔존 → cancel 후 재확인 |
| `PLACE_SELL` | 매도 주문 접수 | POST orders(clientOrderId=rot-{ts}-{seq}) 200 → `WATCH_SELL_FILL`; 409 opposite-pending-order-exists → 반대 방향 잔존 정리 후 재시도 |
| `WATCH_SELL_FILL` | 매도 체결 감시 (WS personal:order) | event=FILL && order.symbol·side 일치 → `PLACE_BUY`; PARTIAL_FILL → 누적 집계, 전량 체결까지 대기; CANCELED/REJECTED → `ABORTED` (사유 기록) |
| `PLACE_BUY` | 신규 매수 접수 (10분 멱등 키) | POST orders 200 → `REGISTER_OCO`; 422 insufficient-buying-power → `HOLD_FUNDS` (사용자 재승인 대기) |
| `REGISTER_OCO` | 신규 OCO 등록 (STOP + PROFIT_RATE) | POST conditional-orders 200 → `DONE`; 422 duplicate-conditional-order → 기존 OCO 정리 후 1회 재시도 |
| `DONE` / `ABORTED` / `HOLD_FUNDS` | 종료 상태 (사유·타임스탬프 기록) | — |

### 5.2 장애 복구 규칙 (부분 체결·연결 끊김)

1. **WS 세션 끊김**: LOSSLESS라도 세션 내 보장이므로 재연결 즉시 `GET /api/v1/orders?status=OPEN` + `GET /api/v1/orders/{orderId}`로 매도 주문 상태 재동기화 → 상태 머신 재개. `execution.filledAt`은 WS 프레임에 없으므로 REST 상세로 보강.
2. **부분 체결 후 응답 두절**: `clientOrderId`(10분 멱등, ≤36자 `[a-zA-Z0-9\-_]`)로 **같은 내용 재요청** — 처음 결과 그대로 반환(중복 주문 방지). 409 request-in-progress는 처리 중 신호로 짧은 대기 후 재확인. 내용이 다르면 422 idempotency-key-conflict이므로 금지.
3. **10분 멱등 키 만료 후**: 같은 값 재요청도 새 주문이 되므로, 재시도는 반드시 10분 안에. 상태 기록에 clientOrderId 발급 시각 저장.
4. **409 opposite-pending-order-exists**: 동일 종목 반대 방향 대기 주문 정리(취소) 후 재시도 — 상태 머신이 `WAIT_SELL_CANCEL`·`PLACE_BUY`에서 상시 점검.
5. **OCO 종목당 1개 제한**: 신규 OCO 등록 전 기존 OCO CANCELED 확인(WS personal:conditional-order event=CANCELED 또는 REST 상세). 422 duplicate-conditional-order 수신 시 재정리 후 1회 재시도.
6. **EOD 타임락**: 15:10 이후 신규 매수 제안 잠금, 15:18 청산 알림, 15:20 이전 전량 현금화 — 세션 시간은 `GET /api/v1/market-calendar/KR`로 확인.

### 5.3 멱등 키 생성 규칙

- 형식: `rot-{yyyymmddHHMMSS}-{seq4}` (예: `rot-20261127093000-0001`), ≤36자, `[a-zA-Z0-9\-_]` 준수.
- 매도/매수/OCO 각각 독립 키. 발급 시각을 상태 레코드에 저장해 10분 유효기간 관리.

## 6. 되는 것 / 조건부 / 안 되는 것 완결 정리

### 되는 것 (T0 공식 지원)

1. KRX+NXT **통합** 실시간 체결·호가 WS 구독(trade:kr, orderbook:kr — 전체 스냅샷 호가).
2. 본인 주문·조건주문 실시간 이벤트(LOSSLESS) — ROTATE 상태 머신의 감각(센서).
3. 지정가/시장가 주문 생성·정정·취소(ORDER 10TPS, 장초에도 유지).
4. **OCO/OTO/SINGLE 조건주문** 등록·수정·취소 — 1-CLICK ROTATE의 OCO 재등록이 공식 지원됨.
5. 10분 멱등 키(clientOrderId) — 부분 체결·응답 두절 복구의 공식 수단.
6. 일별 투자자별·프로그램 매매 시계열(STOCK_TRADING_TREND 10TPS) — C10-03/04/05.
7. 매수 유의사항(정리매매·과열·투자경고/위험·VI) — C10-10 공식 원천.
8. 랭킹(거래대금·거래량·등락률·투자자별 순매수) — C10-01/07/09 보강.
9. 장 운영 시간(통합 세션) — 세션 게이트·EOD Flat 판단.
10. 시초가/눌림/VWAP/거래대금 배율 산출(체결·캔들·호가 조합) — C10-02/07/08.

### 조건부 (가능하나 제약·근사 동반)

| 항목 | 조건·제약 |
|---|---|
| C10-01 "NXT 장전" | 거래소 분리 불가(N2) → 통합 거래대금 급증으로 재정의 |
| C10-03/04/05 수급 셀 | **일별 REST 폴링**만 가능, 당일 잠정치는 null→저녁 확정. 실시간 아님 |
| C10-06 체결강도 | 공식 필드 없음(N7) → 호가 잔량 비율 근사로 재정의 필요 |
| ROTATE 매수 직전 잔고 확인 | ORDER_INFO 장초 6→3TPS 축소 — 장초 집중 호출 시 큐잉 필요 |
| 매도 체결 확정 시각 | WS order.execution.filledAt 미포함 → REST 상세 보강 |
| 계좌 목록 | ACCOUNT 그룹 1TPS — 캐시(TTL 1시간) 필수 |
| 조건주문 수정 | 취소+재생성 방식 — conditionalOrderId 변경(새 ID 발급) 전제 |

### 안 되는 것 (§3 표 N1~N16 참조)

모의투자, KRX/NXT 분리 지정·조회, 장전·장후 시간외종가, 토스 속보·커뮤니티, 재무제표·PER·PBR, 실시간 투자자별·프로그램 WS, 체결 방향 구분, 제3자 배포, 종목별 기준가 단독 API, 체결 과거 페이지네이션, 2022-11-23 이전 1분봉, 자동환전, 다중 토큰, 3개 이상 WS 연결, OCO 종목 2개 이상, 조건주문 감시 거래소 선택.

## 7. 위험·운영 노트

1. **토큰 단일성**: 프로세스를 나눠도 토큰은 하나. TokenManager 락 없이 임의 발급 시 상호 무효화(401 token-revoked) 장애.
2. **WS 연결 2개 한도**: 재연결 전 기존 연결 종료 습관화 — 초과 연결은 오래된 연결이 조용히 끊어져 구독 유실의 원인.
3. **LOSSY 시세 채널**: 유실 감지 수단 없음 — 셀 판단의 마지막 진실은 REST 재조회(특히 당일 완결·ROTATE 트리거).
4. **장초 ORDER_INFO 3TPS**: buying-power/sellable-quantity 사전 검증이 장초에 몰리면 3TPS 안에서 큐잉.
5. **허용 IP**: 클라우드/서버리스처럼 공인 IP가 바뀌는 환경은 403 — 고정 IP 환경 필수.
6. **어뷰징 스로틀**: 소액 주문 수백 건 반복은 매매 제한 — ROTATE 빈도 상한 유지.
7. **데이터 이용**: 본인 매매 목적 한정, 제3자 배포 금지 — 리포트에도 원시 틱 데이터를 외부 공유하지 않는다.
8. **probe 한계**: 실계좌 키·허용 IP가 있어야 실연 검증 가능 — 이번 감사는 스펙 대조(static) 검증이며 실연(probe)은 키 발급 후 수행.

## 8. 교차 검증 요약 (openapi.json ↔ 산출물)

| 검증 항목 | 방법 | 결과 |
|---|---|---|
| REST 경로 1:1 | `c10_toss_openapi_rest.spec.json`의 `spec_paths` 27개 × `openapi.json` 40경로 존재 대조 + 메서드 대조 | 27/27 경로 존재, 30 operation 포함(전체 43 operation 중 35 operation 대응 경로). 미포함 13경로는 미사용(stocks/all, short-selling, credit-trades, securities-lending, exchange-rate, market-calendar/US, market-indicators candles/investor-trading, sectors 6경로) — 의도적 축소(사용 계획 없는 경로는 명세에서 제외) |
| WS 채널 1:1 | `c10_toss_openapi_ws.spec.json`의 `spec_channels` 5개 = asyncapi.json channels 5개 | 5/5 정확 일치 |
| Rate Limits 그룹 | 43 operation 전수 파싱, 그룹별 TPS 표 1.1과 대조 | 43/43 일치 |
| 장초 특례 | overview.md Rate Limits 표 원문 대조 | ORDER 10TPS 유지 / ORDER_INFO 6→3 축소 확인 |
| 계좌 헤더 | AccountSeq $ref 적용 operation 16개 추출 | 16/16 명세 auth_contract에 기재 |
| 에러 코드 | openapi.json 에러 응답 표 전수 인용 | overview.md 에러 표와 일치 |
| WS 한도 | overview.md + asyncapi connection 채널 대조 | 2연결/100구독/5선언-초/180초/60초 PING 일치 |

---

*본 보고서는 토스증권 공식 OpenAPI/AsyncAPI 스펙에만 근거하며, 비공개 웹(WTS/MTS 내부 API) 스크래핑·우회 정보는 일절 포함하지 않는다.*
