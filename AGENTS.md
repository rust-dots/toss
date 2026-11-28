# Radial Intelligence Trading Cockpit (`C:\Users\권을\Documents\toss`)

이 저장소는 `radial_intelligence_trading_design.md` v2.0 기반 **100% 읽기 전용(Zero Order Surface)** 10×10 방사형 트레이딩 인텔리전스 조종석이다.

## 1. Zero Order Surface (100% 읽기 전용 불변식)
- 주문 실행·예약·조건주문·주문 정정/취소 기능을 HTTP/WS/DB/Tauri IPC/UI 어느 계층에도 추가하지 않는다 (`shadow_orders` 테이블, `personal:*` WS 토픽, 주문 버튼/모달/수량 입력 UI 금지).
- `ANY /api/orders` 및 `/api/orders/*rest` 요청은 항상 `HTTP 403 {"ok":false,"error":"order_submission_disabled"}`를 반환해야 한다.
- 모든 보유종목 대응책(`HoldingPlaybook`) 응답에는 `read_only_notice_ko`를 유지하며, 실제 매매 주문은 사용자가 토스 앱/WTS에서 직접 수행한다.
- 로그인·유료 페이월·CAPTCHA·봇차단 우회 및 토스증권 비공개 웹 스크래핑은 금지한다. 공식/공개·REA 검증 루트(`connectors/*.spec.json`)만 사용한다.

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
  4. `node scripts/verify_zero_order_surface.mjs` (위반 0건)
  5. `node scripts/verify_routes.mjs --strict-100cells` & `node scripts/verify_data_quality.mjs`
  6. 라이브 `cockpit-server.exe` 대상 `node scripts/verify_e2e_cockpit.mjs` (14단계 PASS)
