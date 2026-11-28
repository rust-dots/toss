# Radial Intelligence Trading Cockpit (`C:\Users\권을\Documents\toss`)

이 저장소는 `radial_intelligence_trading_design.md` v2.0 기반 10×10 방사형 트레이딩 인텔리전스 조종석이다. 시세 수집·분석·추천은 읽기 전용이며, Wave 8 주문 창은 사람이 확인한 수동 주문만 처리한다.

## 1. Zero Unattended Auto-Trading (무인 자동매매 금지)

- **무인 자동매매는 전면 금지한다.** HTTP·WS·DB·Tauri IPC·UI에 타이머나 자동 트리거로 실행하는 주문, 예약·조건 주문, 주문 정정, 실시간 주문 스트림을 추가하지 않는다. `conditional-orders`, `realtime-conditional-order`, `realtime-order`, `personal:order`, `personal:conditional-order`, `/orders/{orderId}/modify`, `shadow_orders`, `submit_shadow_order`, `place_order`, `auto_trade`, `autoTrade`, `execute_auto_order`는 금지한다.
- `crates/cockpit-collector/`, `crates/cockpit-parsers/`, `crates/cockpit-engine/`, `crates/cockpit-app/src/background.rs`, `scripts/openbot_runner.mjs`에 주문 경로나 호출을 추가하지 않는다. 엔진의 `C09-06`/`C09-07` 지뢰 판정은 순수 함수로 둔다. 시세 폴링은 `TossReadOnlyRestClient`와 `fetch_multi_quotes_readonly`의 읽기 전용 경로 검사를 유지한다.
- **Wave 8 토스 수동 주문 창은 명시적으로 확인한 주문만 허용한다.** 사용자가 `ManualOrderWindow.tsx`의 확인 버튼을 누르면 기본값으로 만들 수 없는 `ManualOrderConfirmation { user_confirmed: true, confirmed_at_ms, client_order_id }`를 생성한다. `user_confirmed`가 불리언 `true`가 아니거나, 확인 시각이 서버 기준 30초보다 오래됐거나 5초보다 미래면 거부한다.
- 토스 OpenAPI 주문 호출은 `crates/cockpit-toss/src/order.rs`의 `TossOrderClient`로만 수행한다. 앱의 허용 경로는 `POST /api/toss/manual-orders`, `POST /api/toss/manual-orders/{orderId}/cancel`, `GET /api/toss/buying-power`, `GET /api/toss/sellable-quantity`, `GET /api/toss/order-readiness`다. 조회는 창 열기나 확인 클릭에 따라 요청한다.
- 수동 제출은 사람 확인, DART 지뢰, 호가 단위·수량·고액 확인, 하방 리스크, 자격 증명 5개 검증을 거친다. `C09-06`/`C09-07` 지뢰에 걸린 종목의 BUY는 `409 mine_shield_buy_blocked`로 거부한다. 하방 계획은 `max_loss_pct <= 3.0%` 상한과 `risk_reward_ratio >= 1.80` 하한을 지킨다. `TOSS_CLIENT_ID`, `TOSS_CLIENT_SECRET`, `TOSS_ACCOUNT_SEQ`가 누락되면 준비 상태는 `toss_keys_missing`과 누락된 변수 이름만 반환한다.
- `ANY /api/orders` 및 `/api/orders/*rest` 요청은 항상 `HTTP 403 {"ok":false,"error":"order_submission_disabled"}`를 반환해야 한다.
- 모든 보유종목 대응책(`HoldingPlaybook`) 응답에 `read_only_notice_ko`를 유지한다. 수동 주문 창에는 "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다."를 표시한다.
- 로그인·유료 페이월·CAPTCHA·봇차단 우회 및 토스증권 비공개 웹 스크래핑은 금지한다. 공식/공개·REA 검증 루트(`connectors/*.spec.json`)만 사용한다.
  수동 주문은 토스 공식 OpenAPI(`specs/tossinvest/openapi.json` v1.2.31)만 사용한다.

## 2. 데이터·정보의 질 및 라이브 수집 불변식
- 40개 커넥터는 `READY_NO_KEY`, `READY_WITH_FREE_KEY`/`READY_WITH_TOSS_KEY`(`WAITING_KEY`), `CONDITIONAL`, `LOCAL_ONLY` 구분을 유지하며 API 키 없이도 무키 라우트와 품질 점수화(`A/B/C/REJECT`)가 정상 동작해야 한다.
- 중복제거(SimHash + Jaccard), 한국어/영어 부정·취소 렉시콘(`gate.rs`), DART 60초 Fail-Closed 게이트 계약을 약화하지 않는다.
- 한국어 HTML/XML/RSS 등 멀티바이트 UTF-8 문자열 바이트 슬라이싱 시 반드시 `str::is_char_boundary`로 인덱스 내림 보정을 수행한다(패닉 방지).
- `apply_shadow_snapshots` 등 ShadowFeed 반영 시 `row() == 10` 가드로 `C01..C09` 라이브 셀 점등 상태를 덮어쓰지 않도록 보호한다.

## 3. 워크스페이스·보안·검증 게이트
- `src-tauri/`는 루트와 분리된 독립 `[workspace]`이므로 빌드·테스트 시 `--manifest-path src-tauri/Cargo.toml`을 별도 검증한다.
- `.env`, 실제 API 키/토큰, `data/*.db*`, `ui/dist/`, `ui/node_modules/`, `target/` 산출물은 절대 Git에 커밋하지 않는다.
- 작업 완료를 보고하기 전 반드시 아래 게이트를 실행하고 출력 수치로 확인한다:
  1. `cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`
  2. `ui/`: `npm test` (Vitest) & `npm run build` (`tsc && vite build`)
  3. `src-tauri/`: `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` / `clippy` / `test` / `build`
  4. Zero Unattended Auto-Trading 검증. `node scripts/verify_zero_order_surface.mjs`에서 무인 자동매매 위반 0건, 수동 주문 허용 목록과 레거시 403 계약을 확인한다.
  5. `node scripts/verify_routes.mjs --strict-100cells` & `node scripts/verify_data_quality.mjs`
  6. 라이브 `cockpit-server.exe` 대상 `node scripts/verify_e2e_cockpit.mjs` (14단계 PASS)
