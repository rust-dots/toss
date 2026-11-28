# Radial Intelligence Trading Cockpit — Wave 6A~8 통합 보고서

> **원칙**: 무인 자동매매는 금지한다. `ANY /api/orders*` 는 HTTP `403 order_submission_disabled` 이다. Wave 8 수동 주문은 사람이 확인한 뒤에만 `POST /api/toss/manual-orders` 로 토스 OpenAPI에 나간다. 창 문구는 "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다."

---

## 1. 최종 통합 결과 요약 (`main` 브랜치)

`C:\Users\권을\Documents\toss` (`radial_intelligence_trading_design.md` v2.0 기반)에서 **3-에이전트 정밀 감사 및 분담 구현(영인 `codex` · 영아 `grok` · 가을이 `antigravity`)** 으로 Wave 6A·6B·6C를 완료한 데 이어, Wave 7(Zero-Scroll · Glow Holo UI · Autopilot) 및 Wave 8(`PromisingSectorDesk` · `PRIME_VALUE_VOLUME` · `-3%` 하방방어 두뇌 · 사람 클릭 확정 토스 수동 주문창 · 18단계 E2E · 19개 Tauri IPC)을 `main`에 통합하고 **단독 네이티브 `radial-cockpit-tauri.exe` WebView2 이중 뷰포트(`1480×920`·`3462×1390`) CDP 실측 및 재기동**까지 완료했다.

### Wave 5 기반 커밋 (`main`)
| 커밋 | 내용 |
| :--- | :--- |
| `c1dba51` / `38e17dc` | **Wave 5A UI 정렬**: Pick 품질 메타 5종, `BULLISH`/`BEARISH`/`MIXED` → `UP`/`DOWN`/`FLAT`, `PlaybookAction` 매핑 |
| `71bca42` / `a30a70f` | **Wave 5A App 통합**: 실데이터 품질/중복제거/C01~C09 셀 점등, 1H 정세 루프, 대응책·셀 근거 HTTP 라우트 |
| `6f39caf` / `9464603` | **Wave 5B Tauri 통합**: `CockpitService::boot_with_file_db`, 4개 백그라운드 루프 + 4Hz `cockpit:tick`, 15개 읽기 전용 IPC |
| `2d62cdb` / `f0da0ec` | **Wave 5 Live Fix**: 토큰 버킷 시드, `apply_shadow_snapshots` `C01..C09` 보호, `buffer_unordered(12)` 스트리밍 수집 |
| `ee4cdb0` / `7d72d61` | **Wave 5 UTF-8 패닉 수정**: `is_char_boundary` 안전 슬라이싱 |
| `fbda377` / `b4c8125` | **Wave 5 UI 흐름선 폴리싱**: 대기(`!traceMode`) 방사형 흐름선 상위 8개 제한 |

### Wave 6A~6C — 3-에이전트 정밀 감사 · 결함 완치 · 자비스 듀얼 트랙 (`main`)
| Wave | 에이전트 | 커밋 | 구현·완치 내역 |
| :--- | :--- | :--- | :--- |
| 6A | 영아 (`grok`) | `2b6f305` / `72a17e1` | 41종목 유니버스 정합, 지뢰(`전환사채`)·부정(`부정적`) 렉시콘 수정, SimHash TTL(`DEFAULT_TTL`), 40스펙 내장(`load_all_or_embedded`), `Heatmap::set_pin` 즉시 재계산, 헤드라인 파서 4종(Fred/Bok/Exim/EIA 포함) |
| 6A | 가을이 (`antigravity`) | `f2d96fa` / `67c3a4b` | `PublicQuoteClient`(Yahoo 공개 KRX 시세 + 14일 ATR%), 긍정 극성·지뢰·`C09-08` 필터 추천, 평단 손절 고정·`15:18` EOD 대응책, 주말 가드·소등 섹터 역성장 계산 |
| 6A | 영인 (`codex`) | `6c38ea0` / `90bdf24` | Tauri IPC 페이로드 키 정렬, 조종석 상태/홀딩 편집/1H 이력 보존, 동적 실 Yahoo KRX 시세 `openbot_runner.mjs`, Zero Order 줄 수 계측 보정 |
| 6B | 영아 (`grok`) | `e13958b` / `44c8896` | KRX 단축코드 정합: 현대로템 `064350`, LS `006260`, SK텔레콤 `017670` (카탈로그·파서·시세·섀도우·OpenBot 일괄) |
| 6B | 가을이 (`antigravity`) | `5ff8c87` / `f07b4cc` | `BootPaths`, 파일 DB 히트맵/핀 복원, 공개 KRX 루프(`PUBLIC_KRX`), DART 60초 Fail-Closed 재연결, `generate_recommended_picks_v2`·`apply_cell_pin`, 4Hz `watchlist_alert`, 멱등 실종가 EOD 채점 |
| 6B | 영인 (`codex`) | `c3bdc24` / `18613ec` | `src-tauri` `default = ["custom-protocol"]`, `app_local_data_dir` SQLite WAL + 40스펙 자동 시드(`provision_specs`), `Lagged` 복원력 틱 포워더, 읽기 전용 15 IPC 계약 정렬, `RUNBOOK_AND_QA.md` |
| 6C | 가을이 (`antigravity`) | `0c94498` / `dc4da39` | `crates/cockpit-engine/src/breaking.rs` (`JarvisCommandBriefing`, `BreakingFlashVerdict`, `FlashStockSelection`), `GET /api/breaking`, `/api/snapshot`·4Hz `TickMessage` 통합 |
| 6C | 영인 (`codex`) | `f6752e0` / `ecf0a8b` | `JarvisCommandBar.tsx` 상단 전술 HUD + 5번째 탭 `속보 대응`(`전체`·`매수 선별`·`매도·회피`·`내 보유 직결` 필터), 보유중 즉시 경보 및 `TRACE FLOW` |
| 6C | 코디 · 영아 (`grok`) | `1bb4a2e`, `6ee8400` / `7b233a0` | `service.rs` `data_root` OpenBot 브리핑 우선 로드 수정, `verify_e2e_cockpit.mjs` 16단계 JARVIS·`PUBLIC_KRX`·`w_pin` 검증 통합 |

### Wave 7 — Zero-Scroll · Glow Holo UI · Autopilot (`main`)

| Wave | 에이전트 | 커밋 | 구현 내역 |
| :--- | :--- | :--- | :--- |
| 7A | 가을이 (`gemini`) | `7397e52` / `95d77c5` | 홀로그램 `FlowCanvas`, 컴팩트 `JarvisCommandBar` 리본, `RadialWindow` 센서 타일 |
| 7A | 영아 (`grok`) | `5a30674` / `9ac209e` | 읽기 전용 `VizWidgets`(가격 범위, 국면, 섹터 모멘텀, 적중률 도넛, 커넥터 리본, 컴팩트 페이저)와 `vizWidgets.test.tsx` |
| 7A | 영인 (`gpt`) | `c83f3fe` / `d8ebf4c` | Autopilot 자동 재연결(틱 침묵·WS 지수 백오프, `autopilot-pill`)과 Zero-Scroll HUD (`html`/`body`/`#root` `overflow: hidden`, 확장 `glass.css`) |

조종석 루트는 스크롤 없이 한 화면에 머문다. 흐름선은 단일 캔버스 홀로그램이고, 셀 DOM에는 블러를 걸지 않는다. 틱이 끊기면 클라이언트가 백오프로 다시 구독하고 상단 알약에 `AUTOPILOT · 자동복구` 또는 `자동 재연결 중…`을 표시한다. 위젯은 참고 표시만 한다.

### Wave 8 — PromisingSectorDesk · 사람 확인 수동 주문 · 18단계 E2E

#### Wave 8A (이 브랜치에 병합된 커밋)

| Wave | 에이전트 | 커밋 | 구현 내역 |
| :--- | :--- | :--- | :--- |
| 8A | 가을이 (`gemini`) | `c8b6c3d` / `1ca345c` | `PromisingSectorDesk` (`C01`..`C09` 9섹터), `PRIME_VALUE_VOLUME`, `DownsideShieldPlan` (`max_loss_pct <= 3.0`, `risk_reward_ratio >= 1.80`) |
| 8A | 영인 (`gpt`) | `618624c` / `5fde29c` | 무인 자동매매 금지 유지, 수동 주문 허용 목록·레거시 `/api/orders` 403 계약, `verify_zero_order_surface.mjs` 가드 |
| 8A | 영아 (`grok`) | `9047182` / `a3c51fa` | `TossOrderClient`(사람 확인 `ManualOrderConfirmation`, 공유 `TokenManager`)와 3개월 OHLCV 공개 시세 |

#### Wave 8B 통합 완료 & 실전 지뢰 격리 완치 (`main`)

| Wave | 에이전트 | 커밋 | 구현 내역 |
| :--- | :--- | :--- | :--- |
| 8B | 가을이 (`gemini`) | `cfefad8` / `1cdc047` | `cockpit-app` · `src-tauri`: `/api/sector-desk`, `snapshot.sector_desk`, `TossOrderClient` 단일 `Arc<TokenManager>` 공유, 5중 수동주문 게이트, 19 Tauri IPC(`wave8_sector_and_manual_order.rs`·`contract.rs`) |
| 8B | 영인 (`gpt`) | `0a942cb` / `b8f70e1` | `ui/`: `SectorOrderDeck.tsx` · `ManualOrderWindow.tsx`(타이머 0건·클릭 전용 확정) · Wave 7B `HubTabs.tsx` Zero-Scroll 통합 · `sectorOrderDeck.test.tsx` · `zeroScrollLayout.test.tsx` |
| 8B | 영아 (`grok`) | `de9b827` / `3ede815` | `verify_e2e_cockpit.mjs` 18단계(17 섹터 데스크 · 18 수동 5중 게이트), `verify_zero_order_surface.mjs` E2E 예외 정합화, `GOAL_COMPLETION_REPORT.md` |
| 8B-Fix | 가을이 (`gemini`) | `ab2aaef` | `sector_desk.rs` · `breaking.rs` · `service.rs`: 비카탈로그 KRX KIND 공시(`mentions.is_empty()`) 전종목 `MINE_BLOCKED` 오차단 제거, 극성 `-0.30` 이하 필터, `C09-06`/`C09-07` 직접 100건 조회 |

#### Wave 8 핵심 계약 (실증 완료)

1. **유망 섹터 데스크.** `GET /api/snapshot` 의 `sector_desk` 와 `GET /api/sector-desk` 가 9개 섹터, `top_sector_id`, `read_only_notice_ko` 를 준다. `?sector=C03` 은 `active_sector_id === "C03"` 이고 구성 종목이 1개 이상이다(`C03` 9종목, 비카탈로그 공시에 삼성전자·SK하이닉스 등 우량주가 오차단되지 않음). `?sector=INVALID` 는 HTTP `400` `invalid_sector` 다. `downside_shield` 가 있는 종목은 손실 상한 `<= 3.0%` 와 손익비 `>= 1.80` 을 지키고, `highlight_tier` 는 `PRIME_VALUE_VOLUME` · `SECTOR_LEADER` · `WAIT_PULLBACK` · `MINE_BLOCKED` 중 하나다.
2. **사람 확인 수동 창.** 허용 경로는 `POST /api/toss/manual-orders`, 취소, `GET /api/toss/buying-power`, `GET /api/toss/sellable-quantity`, `GET /api/toss/order-readiness` 다. 준비 조회는 `manual_only === true` 와 창 문구를 돌려준다. 미확인은 `403 manual_confirmation_required`, 120초 지난 확인은 `400 stale_confirmation`, 호가 이탈 가격은 `422 tick_misaligned`, 키가 없으면 `503 toss_keys_missing` 이다. `enabled === true` 인 계좌에는 E2E가 정렬 주문과 매수가능금액 조회를 보내지 않는다.
3. **Tauri IPC 19개.** Wave 6의 읽기 전용 15개 명령에 `get_sector_desk`, `get_toss_order_readiness`, `submit_manual_order`, `cancel_manual_order` 를 더해 **19개** 가 등록되었다(`assert_read_only_command_surface` + `contract.rs` 14개 통합 통과).
4. **E2E 18단계.** `scripts/verify_e2e_cockpit.mjs` 기본 실행은 **18단계 PASS / FAIL 0 / SKIP 0 (534ms)** 이며 `--phase3` 는 1~10단계를 유지한다. `step9_ordersForbidden` 의 레거시 `POST /api/orders` HTTP `403 order_submission_disabled` 도 그대로 통과한다.

### 핵심 아키텍처 개선 상세 (Wave 6C)
1. **단독 네이티브 Tauri v2 (`src-tauri/`)**: `default = ["custom-protocol"]`가 `ui/dist`를 바이너리에 내장하며, 개발 루트(`COCKPIT_ROOT` 또는 `config/cell_catalog.json`)가 없는 임의 폴더에서도 `app_local_data_dir()`(폴백 `%TEMP%\com.andong.radialcockpit`)에 SQLite WAL을 생성하고 `SpecLoader::load_embedded()` 40개 스펙을 자동 시드한다. 등록된 15개 IPC 커맨드 중 주문 관련 표면은 0건이다(`assert_read_only_command_surface`).
2. **자비스(JARVIS) 듀얼 트랙**:
   - **Track 1 — 전체 정세 HUD (`JarvisCommandBriefing`)**: 상단 `WORLD & REGIME` · `BUY VERDICT` · `SELL / HOLD VERDICT` 3카드 요약으로 현재 정세(`CAUTION` 등), 점등 섹터, 최우선 참고 매수 후보(KRX 현재가·진입/목표/손절 참고가), 보유종목 긴급 경보를 100% 읽기 전용으로 제시한다.
   - **Track 2 — 실시간 속보별 매수·매도 선별 (`BreakingFlashVerdict`)**: `GET /api/breaking`과 `속보 대응` 탭이 속보마다 수혜 매수 후보(`BUY_CANDIDATE`)와 피해 매도/진입회피 종목(`SELL_HELD` / `AVOID_ENTRY` · `[지뢰 진입금지]`)을 즉시 선별하고 `[TRACE FLOW]`와 연동한다.
3. **실시간 KRX 공개 시세 & 14일 ATR%**: `PublicQuoteClient`가 키 없이 KRX `.KS`/`.KQ` OHLCV를 읽어 `market_data_mode = "PUBLIC_KRX"`와 14거래일 ATR%(`[0.012, 0.12]`)를 산출하며, `ShadowFeed`가 실가격을 `72,000원`으로 덮어쓰지 않는다.

---

## 2. 아키텍처 및 바이너리 구성 (Wave 6C 실측)

아래 숫자와 바이트 수는 Wave 6C `main` 실측이다. Wave 8 통합 후의 테스트 수·바이너리 크기·IPC 개수는 3.1절의 자리 표시를 따른다.

1. **6개 Rust 워크스페이스 크레이트 (`crates/*`)**:
   - `cockpit-core` (83 tests): 100셀·41종목 Catalog(현대로템 `064350`·LS `006260`·SK텔레콤 `017670`), SQLite WAL, SimHash TTL 중복제거, DART 60초 Fail-Closed + 한영 렉시콘, 10×10 히트맵, 품질 점수·원천 근거·1H 정세 저장소.
   - `cockpit-collector` (56 lib + 1 integration tests): 40커넥터 내장/로드, 토큰 버킷, 3-strike 서킷 브레이커, KRX KIND POST/Upbit·Binance/GDELT ZIP 수집.
   - `cockpit-parsers` (89 tests, + 1 ignored doc-test): RSS/HTML/JSON/KRX KIND/FRED/GDELT 파서 + 노이즈/품질 스코어러 + UTF-8 `is_char_boundary` 안전 슬라이싱.
   - `cockpit-engine` (94 tests): `breaking.rs`(JARVIS HUD + 속보별 매수/매도 선별), `openbot`(SHA-256 원자 브리지), `timeline`(KST 평일/장중/15:10 락/15:35 EOD), `jev`, `recommender`(품질/ATR v2), `situation.rs`(1H 정세·소등 섹터), `playbook.rs`(평단 손절·15:18 EOD 대응책), `watchlist`, `scoring`.
   - `cockpit-toss` (36 lib + 13 mock E2E tests): `PublicQuoteClient`(KRX + 14일 ATR%), 읽기 전용 Toss REST/WS, 단일토큰 락, 70% 레이트리밋, 6시나리오 `ShadowFeed`, C10 평가.
   - `cockpit-app` (31 integration tests): `CockpitService` (`BootPaths`, DB 복원, 4개 백그라운드 루프, `ANY /api/orders*` 403 차단), `cockpit-server.exe` (`20,753,408` bytes debug).
2. **프론트엔드 UI & Tauri v2 데스크톱 셸 (`ui/`, `src-tauri/`)**:
   - `ui/`: 10×10 프로스트 글래스 방사형 히트맵 + `JarvisCommandBar` 3카드 HUD + 중앙 허브 5탭(`추천 & 감시`, `정세 변화 1H`, `전진 채점`, `커넥터 헬스`, `속보 대응`) + 단일 `FlowCanvas` — **7 test files, 75 tests passed**.
   - `src-tauri/`: `radial-cockpit-tauri.exe` (`17,300,992` bytes release) — **15 tests passed** (`lib` 2 + `contract` 13).

---

## 3. 최종 검증 게이트 실측 결과 (Wave 6C `main`)

아래 표는 Wave 6C까지 측정한 값이다. Wave 8 최종 숫자는 3.1절이다.

| 검증 항목 | 명령 / 대상 | 실측 결과 |
| :--- | :--- | :--- |
| **Rust 포맷 & 린트** | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` | 경고 0건, 통과 (`exit 0`) |
| **Rust 워크스페이스 테스트** | `cargo test --workspace` | **403 passed; 0 failed** (`cockpit-app` 31, `cockpit-collector` 57, `cockpit-core` 83, `cockpit-engine` 94, `cockpit-parsers` 89 + 1 ignored doc-test, `cockpit-toss` 49) |
| **프론트엔드 테스트 & 빌드** | `npm --prefix ui test && npm --prefix ui run build` | **7 test files, 75 tests passed**, Vite 프로덕션 빌드 **461ms** (`dist/assets/index-Dh7Jazif.js` 231.01 kB) |
| **Tauri v2 셸 검증 & 빌드** | `src-tauri` `cargo fmt` / `clippy` / `test` / `build --release` | **15 passed; 0 failed** (`lib` 2 + `contract` 13), 경고 0건, `radial-cockpit-tauri.exe` (`17,300,992` bytes) 빌드 완료 |
| **Zero Order Surface 감사** | `node scripts/verify_zero_order_surface.mjs` | **135개 파일(텍스트 84 / JSON 51)**, **27,702줄** 스캔, **위반 0건** (`exit 0`) |
| **40커넥터 라우트 & 100셀 감사** | `node scripts/verify_routes.mjs --strict-100cells` | 스펙 `40/40` OK, Toss 스펙 위반 0건, 100셀 커버리지 **100%**(`100/100`), 라이브 프로브 HTTP 200 **25/25 OK** (`c10_shadow_feed` `LOCAL_ONLY`), `exit 0` — [ROUTE_HEALTH_REPORT.json](../rea-evidence/ROUTE_HEALTH_REPORT.json) |
| **실데이터 품질 감사** | `node scripts/verify_data_quality.mjs` | `total_specs=40`, `live_probed=25` **OK 25 / FAIL 0**, `READY_NO_KEY` **100% (19/19)**, `waiting_key=14`, `local_only=1`, Soft Error **0건**, 파싱 깨짐/네트워크 오류 **0건** (`PASS`) — [DATA_QUALITY_REPORT.json](../rea-evidence/DATA_QUALITY_REPORT.json) |
| **OpenBot 원자적 브리핑** | `node scripts/openbot_runner.mjs` (라이브 서버 연동 포함) | `ATOMIC_WRITE` & SHA-256 검증 OK (`data/openbot/briefing_20261128.json`), `LOCAL_SERVER` 실행 시 **평가 41종 · 후보 10종**(`YAHOO_KRX_DAILY` 실가격·14일 ATR% 반영) |
| **라이브 서버 E2E 계약 (16단계)** | `cockpit-server.exe` + `node scripts/verify_e2e_cockpit.mjs` | **PASS 16 / FAIL 0 / SKIP 0** (**482ms**): Step 1~14 전 통과 + Step 15(`jarvis_briefing` `CAUTION`, `breaking_flashes` 20건, `/api/breaking` 20건, 후보 4필드·읽기전용 안내 충족) + Step 16(`market_data_mode=PUBLIC_KRX`, 100셀 `w_pin` 유한, `C03-02` `2.0` 보존 후 `1.0` 원복), `POST /api/orders` HTTP `403` |
| **단독 네이티브 Tauri EXE 실증** | 임의 임시 폴더(`bin/radial-cockpit-tauri.exe` 단독 복사, `8787`/`5173` 미기동, 외부 `connectors/`/`config/`/`ui/` 부재) | `http://tauri.localhost/` (`1480×920`) 기동 성공: **100셀** · `JarvisCommandBar` HUD(`CAUTION`, `BUY VERDICT KODEX 반도체 87,585원`, `SELL / HOLD VERDICT`) · `PUBLIC 시세`(`DART 최신 · 0초`, `실시간 원천 384건 · 품질 47점`, `72,000원` 가짜시세 미노출) · `속보 대응` 탭(`SI=F +7.81%`·`MU +7.60%` `[매수 선별]` 및 `NG=F -4.57%` `[매도·회피 선별]`) 전환·렌더링 확인, **JS/콘솔 에러 0건**, **주문 제어 UI 0건** |

### 3.1 Wave 7·8 통합 게이트 (최종 실측 완료)

| 검증 항목 | 명령 / 대상 | 실측 결과 |
| :--- | :--- | :--- |
| **Rust 포맷·린트·테스트** | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | 경고 0건, **430 passed; 0 failed** (`+ 1 ignored` doc-test; `cockpit-app` 35, `cockpit-collector` 57, `cockpit-core` 83, `cockpit-engine` 102, `cockpit-parsers` 89, `cockpit-toss` 64) |
| **프론트엔드 테스트·빌드** | `npm --prefix ui test && npm --prefix ui run build` | **10 test files, 108 tests passed** (`0 failed`), Vite 빌드 **524ms** (47모듈, `dist/assets/index-CGtWcXX_.js` 273.42 kB) |
| **Tauri 셸 (IPC 19개)** | `src-tauri` `cargo fmt` / `clippy` / `test` / `build --release` | **16 passed; 0 failed** (`lib` 2 + `contract` 14), IPC **19개**(`assert_read_only_command_surface`), 경고 0건, `radial-cockpit-tauri.exe` (`18,262,016` bytes release) |
| **Zero Unattended Guard** | `node scripts/verify_zero_order_surface.mjs` | **147개 파일(텍스트 96 / JSON 51)**, **65,014줄** 스캔, **위반 0건** (`exit 0`) |
| **라우트·실데이터 품질** | `verify_routes.mjs --strict-100cells`, `verify_data_quality.mjs` | 스펙 `40/40` OK, `100/100` 셀 커버, 라이브 프로브 HTTP 200 **25/25 OK** (`READY_NO_KEY` **100% 19/19**, Soft Error 0건) |
| **라이브 E2E 18단계** | `cockpit-server.exe` + `node scripts/verify_e2e_cockpit.mjs` | **PASS 18 / FAIL 0 / SKIP 0** (**534ms**): 1~16단계 + 17 섹터 데스크(`C03` 9종목, `INVALID` 400, `-3%`/`1.80x`) + 18 수동 5중 게이트(미확인 403, 만료 400, 호가 422, 키없음 503, `POST /api/orders` 403) |
| **WebView2 이중 뷰포트 CDP** | `radial-cockpit-tauri.exe --remote-debugging-port=9229` (`1480×920` · `3462×1390`) | **11회 감사 전수 통과**: `100`셀 · **스크롤 오버플로 0건** · 콘솔/예외 에러 0건 · 허브 `988×594`(`1480×920`) / `2522×960`(`3462×1390`) · `사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다.` 실증 |

---

## 4. 실행 및 실키(`.env`) 전환 가이드

자세한 운영/QA 절차는 [RUNBOOK_AND_QA.md](RUNBOOK_AND_QA.md) 및 [DATA_QUALITY_AND_PLAYBOOK_GUIDE.md](DATA_QUALITY_AND_PLAYBOOK_GUIDE.md)를 참고한다.

1. **단독 네이티브 Tauri v2 데스크톱 앱 실행 (권장, 외부 서버 불필요)**
   ```powershell
   C:\Users\권을\Documents\toss\src-tauri\target\release\radial-cockpit-tauri.exe
   ```
2. **로컬 HTTP 조종석 서버 실행 (`127.0.0.1:8787`)**
   ```powershell
   cd C:\Users\권을\Documents\toss
   .\target\debug\cockpit-server.exe
   # 브라우저에서 http://127.0.0.1:8787 접속 (Ctrl+C로 종료)
   ```
3. **실시간 API 키 전환 (`.env`, 현재 14개 키 기반 라우트는 `WAITING_KEY` 상태)**
   - [`.env.example`](../.env.example)을 루트 `.env`(Git 미추적)로 복사한 뒤 필요한 키를 채우고 앱/서버를 재기동하면 `WAITING_KEY` 라우트가 자동 활성화된다:
     - **P0 핵심**: `TOSS_CLIENT_ID`, `TOSS_CLIENT_SECRET`, `TOSS_ACCOUNT_SEQ` (시세/잔고 조회 + 사람 클릭 확인 수동 주문창 활성화용, 미설정 시 안전 가이드 모드 유지), `DART_API_KEY`, `DEEPSEEK_API_KEY`, `TYPESAFE_API_KEY`
     - **P1 공식 데이터 확장**: `NAVER_CLIENT_ID`, `NAVER_CLIENT_SECRET`, `FRED_API_KEY`, `ECOS_API_KEY`, `EXIM_API_KEY`, `EIA_API_KEY`, `DATA_GO_KR_API_KEY`
     - **P2 백업/선택**: `OPENFDA_API_KEY`, `KRX_API_KEY`

---

## 5. Wave 9 — 좌우 5행 센서 레일 · 3대 핵심 질문 허브 · 무결점 텔레메트리

Wave 9은 Wave 8에서 구축한 유망 섹터 데스크·`-3%` 하방 실드·사람 클릭 확정 수동주문 창을 **시계방향 5행 좌우 센서 레일 + 풀하이트 중앙 허브** 레이아웃과 **창별 무결점 텔레메트리**로 재편하고 E2E 계약 검증을 확장했다.

### 5.1 아키텍처 & 시각/전술 설계 요약
1. **시계방향 5행 좌우 센서 레일 + 풀하이트 중앙 허브 (Zero-Scroll, 이중 뷰포트)**
   - 행 배치 `"C01 hub C02"`, `"C10 hub C03"`, `"C09 hub C04"`, `"C08 hub C05"`, `"C07 hub C06"` 의 시계방향 그리드로 중앙 풀하이트(Full-Height) 허브 양옆에 **좌측 센서 레일(5행: `C01, C10, C09, C08, C07` × 각 10셀)** 과 **우측 센서 레일(5행: `C02, C03, C04, C05, C06` × 각 10셀)** 을 배치하여 **100셀(`C01-01..C10-10`) 전수 가시성**을 유지한다.
   - `1480×920` 표준 데스크톱과 `3462×1390` 울트라와이드 이중 뷰포트에서 루트 스크롤 없는 **Zero-Scroll** 레이아웃(`overflow: hidden`)을 유지한다.
2. **엄격한 색상 규율 (Strict Color Discipline)**
   - **시그널(Green / Red)**: 상승·긍정 시그널은 **Green**, 하락·위험·지뢰 시그널은 **Red** 로만 표현한다.
   - **중앙 허브(Black / White)**: 중앙 의사결정 허브 배경·타이포그래피는 고대비 **Black / White** 무채색 기조로 통일해 시그널 색채와의 간섭을 차단한다.
   - **Electric Blue 제한 배정**: **Electric Blue** 는 수동 집행 데스크(수동 주문 확인 영역)와 현재 선택·고정·추적 중인 포컬 타겟(Focal Targets)에만 제한적으로 사용한다.
3. **3대 핵심 의사결정 질문 구조 (3 Core Decision Questions)**
   - **지금 뭘 사야 하나**: 유망 섹터 데스크(`C01..C09`) 내 선도주·`PRIME_VALUE_VOLUME` 종목과 인과 셀 근거를 제시한다.
   - **뭘 사면 안 되나**: DART/KRX KIND 지뢰(`C09-06`/`C09-07` `MINE_BLOCKED`), 부정 극성 뉴스, 추격 위험 구간(`WAIT_PULLBACK`)을 즉시 배제한다.
   - **어떻게 돈을 안 잃을까**: 손절 상한 **`-3%` (`max_loss_pct <= 3.0%`)**, 손익비 하한 **`R:R >= 1.80x` (`risk_reward_ratio >= 1.80`)**, 추격매수 방지(anti-chase) 실드를 강제하고, 모든 수동 주문은 사람 클릭 확정 5중 게이트(`ManualOrderConfirmation`)로만 전송한다(무인 자동매매 0건).
4. **`FlowCanvas` 16-아크 멀티윈도우 플라즈마 도관 + `dirty_cells` 버스트 FX**
   - 단일 홀로그램 캔버스(`FlowCanvas`)가 다중 센서 창(`C01..C10`)과 중앙 허브를 연결하는 **16-arc multi-window plasma conduits** 를 그리며, 4Hz `cockpit:tick` 의 `dirty_cells` 갱신에 반응하는 **버스트 FX(`dirty_cells` burst FX)** 를 셀 DOM 블러 없이 구동한다.
5. **무결점 텔레메트리 (Zero-Error Telemetry) & E2E 계약**
   - **백엔드/IPC & 수집 안정화**: `ConnectorSummaryCache` 기반 `GET /api/health/summary`(`total === 40`, `error_count >= 0`, `verified_live_ok >= 0`, `by_window` `C01..C10`) 및 Tauri 읽기 전용 IPC `get_connector_summary` 를 제공한다. 또한 `crates/cockpit-app/src/background.rs` 에서 `c01_fred_csv` 수집을 Windows GUI 창 노출 없는(`CREATE_NO_WINDOW`) `curl.exe --http1.1` Schannel 경로와 서킷 오픈 전 60초 실패 재시도로 보강하여 **`verified_live_ok: 25/25`, `error_count: 0`** 을 달성했다.
   - **UI 배지**: 상단 바 `data-integrity-badge`(`● 수신 무결점 · 에러 0건 (실증 25/25 정상)`)와 10개 창 헤더 `window-health-C01..C10`(`C01..C09`: `verified`/`pending`/`error`, `C10`: `quote`/`error`)으로 실시간 수집 상태를 즉시 판별한다.
   - **E2E 하네스(`scripts/verify_e2e_cockpit.mjs`)**: 18단계(`18/18`) 구성을 유지하면서 Step 1(`connectors_summary.ok + degraded + waiting_key === total === 40` 및 `by_window` `C01..C10`)과 Step 7(`GET /api/health/summary` HTTP 200, `total === 40`, 정수 `error_count >= 0`, `verified_live_ok >= 0`, `by_window` `C01..C10`) 검증을 추가했다(`--phase3` 레거시 호환 유지).

### 5.2 Wave 9 통합 게이트 실측 결과 (`main @ 12c5af9`)

| 검증 항목 | 명령 / 대상 | 실측 결과 |
| :--- | :--- | :--- |
| **Rust 포맷·린트·워크스페이스 테스트** | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | 경고 0건, **434 passed, 0 failed, 1 ignored** (`cockpit-app` 39, `cockpit-collector` 57, `cockpit-core` 83, `cockpit-engine` 102, `cockpit-parsers` 89, `cockpit-toss` 64) |
| **프론트엔드 테스트·빌드** | `npm --prefix ui test && npm --prefix ui run build` | **10 files · 121/121 passed**, Vite **47 modules (592ms)** |
| **Tauri 셸 검증·빌드** | `src-tauri` `cargo fmt` / `clippy` / `test` / `build --release` | `fmt` / `clippy` OK, **17/17 passed** (`2` unit + `15` contract), release build **`radial-cockpit-tauri.exe` (`18,349,056` bytes)** |
| **Zero Unattended Guard** | `node scripts/verify_zero_order_surface.mjs` | **147 files (96 text / 51 JSON), 67,070 lines, 0 violations** |
| **라우트·실데이터 품질** | `verify_routes.mjs --strict-100cells`, `verify_data_quality.mjs` | **PASS** (`40/40` specs, `100/100` cells, Soft Error `0`) |
| **라이브 E2E 18단계 + 텔레메트리** | `cockpit-server.exe` + `node scripts/verify_e2e_cockpit.mjs` | **PASS 18 / FAIL 0 / SKIP 0 (595ms)** (`verified_live_ok=25`, `error_count=0`, `by_window C01..C10`) |
| **WebView2 이중 뷰포트 CDP** | `1480×920` & `3462×1390`, `11/11` views | **`totalOverflows=0`, `totalOverlaps=0`, `totalNoticeClipped=0`, `badCells=0`, `badWindowHealth=0`, `consoleErrors=[]`, `exceptions=[]`, top badge `● 수신 무결점 · 에러 0건 (실증 25/25 정상)`** |

---

## 6. Wave 10 — 초단순 3-Zone 허브 · 단일 코어 녹/적 과장 FX · 코스피 우량주(≤2) · 토스 핫연결 · 셀 ERROR 진실 계약

Wave 10은 3대 Council 통합 명세(`Council 1` 초단순 3-Zone 허브 & 토스 수동 집행 지원, `Council 2` 코스피 보통주 우량주 `<= 2` & 토스 라이브 핫연결 & 셀 `ERROR` 진실 계약, `Council 3` 단일 코어 녹/적 과장 `FlowCanvas` FX & `SignalConvergenceCore`)를 구현하고, `verify_e2e_cockpit.mjs` 18단계 게이트에 신규 불변식을 통합했다.

### 6.1 아키텍처 & 핵심 계약 상세

1. **초단순 3-Zone 중앙 허브 & 이중 뷰포트 정밀 좌표 (`1480×920` / `3462×1390`, Zero-Scroll)**
   - 외곽 5행 × 2개 창(`C01`..`C10`, 각 10셀 = 100셀) 레일은 유지하고, 중앙 허브(`.center-hub`)에서 기존 다단 JARVIS 카드·섹터 9칩·중복 추천 목록을 제거한 **3-Zone 고정 그리드(`Zone 1 → Zone 2 → Zone 3`)** 로 통합했다.
   - 6개 모드(`cockpit` 메인, `situation` 1H 정세, `scorecard` 전진 채점, `health` 커넥터 헬스, `breaking` 속보 대응, `holdings` 보유종목 감시)를 한 줄 탭으로 제공하며, 모드 전환 시에도 Zone 1과 Zone 2는 동일 DOM 위치를 유지한다.
   - 루트/허브/모달 스크롤 오버플로 `0px`, `backdrop-filter` 선언 `<= 4`개(`.window-frame` + `.center-hub` 표준·`-webkit-`만 허용) 불변식을 유지한다.

   | 요소 | `1480×920` `(x, y, w, h)` | `3462×1390` `(x, y, w, h)` |
   | :--- | ---: | ---: |
   | 좌·우 각 레일 폭 | `343` | `554` |
   | 중앙 허브 (`.center-hub`) | `(365, 46, 750, 862)` | `(576, 60, 2310, 1318)` |
   | **Zone 1** 전체 (`.hub-zone--overview`) | `(378, 59, 724, 116)` | `(597, 81, 2268, 148)` |
   | ├─ 계좌 스트립 (`AccountSummaryStrip`) | `(378, 59, 724, 50)` | `(597, 81, 2268, 62)` |
   | ├─ 정세·수급 스트립 (`GlobalMoneyFlowStrip`) | `(378, 109, 724, 38)` | `(597, 143, 2268, 50)` |
   | └─ 모드 스위처 (`HubModeSwitcher`) | `(378, 147, 724, 28)` | `(597, 193, 2268, 36)` |
   | **Zone 2** 수렴 코어 (`[data-testid="signal-convergence-core"]`) | `(378, 185, 724, 176)` | `(597, 245, 2268, 272)` |
   | **Zone 3** 작업면 (`[data-testid="decision-desk"]`) | `(378, 371, 724, 524)` | `(597, 533, 2268, 824)` |
   | ├─ 좌측 추천 (`[data-testid="kospi-prime-picks"]`) | `(378, 371, 356, 524)` | `(597, 533, 1124, 824)` |
   | └─ 우측 수동 주문 (`[data-testid="manual-order-window"]`) | `(746, 371, 356, 524)` | `(1741, 533, 1124, 824)` |

2. **`global_money_flow` 전세계 국면·자금 유입/유출 DTO**
   - `GET /api/snapshot`, Tauri `get_initial_snapshot`, `GET /api/v1/flow` 가 단일 `global_money_flow` 객체를 제공한다.
   - 필수 스키마: `regime_headline`(1문장 국면·코스피 방향), `market_direction`(`RISK_ON` | `NEUTRAL` | `CAUTION` | `RISK_OFF`), `kst_phase`, `inflow_sectors`(`<= 4`, Green), `outflow_sectors`(`<= 4`, Red), `bull_signals` & `bear_signals`(`collection_status === "VERIFIED_LIVE"` 인 `C01`..`C10` 셀만 포함, `ERROR` 셀 배제), `top_picks`(`len <= 2`), `verified_cell_count` + `error_cell_count === 100`.

3. **100% 코스피 보통주 우량주 유니버스 정화 (`config/kospi_blue_chips.json`) & 추천 상한 `<= 2`**
   - 기존 31주식 + 10 ETF 체계에서 **비적격 14개 종목을 전면 퇴출**했다:
     - **ETF 10종**: `091160`, `471760`, `487240`, `449450`, `466920`, `305540`, `244580`, `466940`, `069500`, `305720`
     - **KOSDAQ 3종**: `247540`(에코프로비엠), `196170`(알테오젠), `035760`(CJ ENM)
     - **우선주 1종**: `005935`(삼성전자우)
   - `config/kospi_blue_chips.json` (`kospi_blue_chip_catalog.v1`, Naver `stockEndType=stock` & `stockExchangeType.nameEng=KOSPI` 검증 69종목, `042700` 한미반도체 포함)과 런타임 가드 `is_kospi_blue_chip_eligible`(`BlueChipReject`)를 `cockpit-core`에 도입해 랭커(`recommender.rs`, `sector_desk.rs`, `breaking.rs`, `openbot.rs`)와 `validate_manual_order`가 ETF·ETN·레버리지·인버스·SPAC·우선주·KOSDAQ을 원천 차단한다(기존 계좌의 유니버스 외 보유분 매도는 `sellable-quantity > 0` 및 `user_confirmed: true` 일 때만 경고와 함께 허용).
   - `MAX_RECOMMENDATIONS = 2` 를 모든 추천 DTO(`GET /api/picks`, `global_money_flow.top_picks`, `sector_desk.prime_value_volume_picks`, `lead_picks`)에 강제하며, E2E 기본 그림자 부트스트랩 검증 상한도 `1..=3` 에서 **`1..=2`** 로 조였다(`--live-all-error` 모드에서만 `0..=2` 허용).

4. **토스 실시간 계좌 요약 · 무재시작 핫연결 · 정규장 세션 분리**
   - **`GET /api/v1/account/summary` (`get_account_summary`)**: `connected`, `mode`(`LIVE` | `DISCONNECTED` | `DEGRADED`), `account_masked`, `cash_krw`, `total_eval_krw`, `total_pnl_krw`, `return_rate_pct`, `positions`, `error_message`, `market_phase`, `regular_session_open`, `as_of` 를 반환하며 시크릿(`client_id`, `client_secret`, `access_token`, 원문 `account_no`/`account_seq`)은 절대 노출하지 않는다.
   - **`POST /api/v1/toss/credentials` (`save_toss_credentials`)**: 빈 자격증명/`account_seq <= 0` 은 `.env` 를 수정하지 않고 `HTTP 400 invalid_credentials` 로 즉시 거부한다. 유효 입력은 gitignored `data_root/.env` 에 원자적 임시파일 교체로 저장한 뒤 `POST /oauth2/token` · `GET /api/v1/accounts` 검증을 거쳐 락 보호 아래 `Arc` 클라이언트를 무재시작 핫스왑한다.
   - **추천 잠금(`15:10` `LOCKED` / `15:35` `SCORED`)과 현금 정규장(`regular_session_open`: 평일 `09:00..15:30` KST) 분리**: `GET /api/toss/order-readiness` 가 `market_phase`, `regular_session_open`, `manual_hint_ko` 를 추가로 제공하며, 정규장 외 시간대에는 `session_acknowledged: true` 확인이 없으면 `409 regular_session_closed` 로 방어한다. 레거시 `ANY /api/orders*` `403 order_submission_disabled` 와 무인 자동매매 금지(`verify_zero_order_surface.mjs` 0건)는 그대로 유지한다.

5. **단일 코어 녹/적 과장 `FlowCanvas` FX (`[data-testid="convergence-orb"]`)**
   - `FlowCanvas.tsx` 가 외곽 테두리 분산 도킹을 폐기하고, `Zone 2` 중앙의 단일 특이점 `[data-testid="convergence-orb"]`(`122×122px` / `148×148px`) 중심으로 **Skyway 3차 베지어 곡선** 을 수렴시킨다.
   - 호재는 선명한 녹색 `#00E676`(`0, 230, 118`), 악재·지뢰는 선명한 적색 `#FF1744`(`255, 23, 68`), 선택·추적 스캐너(`TRACE FLOW`)는 `#2979FF`(`41, 121, 255`)만 사용하며 황색·주황색 계열은 금지한다.
   - 4겹 `lighter` 가산 필라멘트, 5~8개 테이퍼링 플라즈마 혜성 패킷, `dirty_cells` 버스트 시 동심 충격파 링(`ShockwaveRing`), 양반구 강착 광채를 구동하되, 2단계 정밀 가독성 마스크(`source-over` 보호 `clearRect` + `destination-out` 텍스트/오브 중앙 판독 스크림)로 Zone 1/3·코어 문자를 보호하고 `ERROR` 셀에서는 발사 빔·파티클을 0개로 차단한다.

6. **셀 단위 `ERROR` 진실 계약 (`C01-01..C10-10`) & E2E 18단계 갱신**
   - `GET /api/snapshot` 의 100개 셀과 `GET /api/cells/:cell_id/evidence` 의 `cell_state` 는 `collection_status`(`"VERIFIED_LIVE"` | `"ERROR"`), 7종 `error_reason_code`(`KEY_MISSING`, `CIRCUIT_OPEN`, `FETCH_FAILED`, `SYNTHETIC_ONLY`, `UNOFFICIAL_ONLY`, `NO_VERIFIED_RECORDS`, `STALE`), `verified_sources`(`ERROR` 시 `[]`), `last_verified_at`(`ERROR` 시 `null`)를 정직하게 보고한다.
   - `RadialWindow.tsx` 는 미수집/키미설정/실패 셀에서 기존 `"감시 대기"` / `"수급 대기"` 위장 문구를 제거하고 `-45deg` 적색 폴트 해치와 `ERROR` 배지 + 한국어 사유(`키 없음`/`회로 개방`/`수집 실패` 등)를 표시한다.
   - `scripts/verify_e2e_cockpit.mjs` 는 `--phase3` 호환성을 유지한 채 Step 1(100셀 truth + `global_money_flow`), Step 3(`1..=2` & 비적격 티커 0건), Step 15(Wave 10 수동 주문 브리핑 문구 수용), Step 17(`prime_value_volume_picks`/`lead_picks <= 2` & 블루칩 전용), Step 18(`order-readiness` 세션 필드 + `GET /api/v1/account/summary` + `POST /api/v1/toss/credentials` 400 미변조·무시크릿)을 검증하도록 갱신했다.

### 6.2 Wave 10 통합 게이트 실측 결과 (`main @ aaf9d9c`)

| 검증 항목 | 명령 / 대상 | 실측 결과 |
| :--- | :--- | :--- |
| **Rust 포맷·린트·워크스페이스 테스트** | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | 경고 0건, **439 passed, 0 failed, 1 ignored** (`cockpit-app` 42, `cockpit-collector` 57, `cockpit-core` 84, `cockpit-engine` 103, `cockpit-parsers` 89, `cockpit-toss` 64) |
| **프론트엔드 테스트·빌드** | `npm --prefix ui test && npm --prefix ui run build` | **11 files · 132/132 passed**, Vite **52 modules (796ms)** |
| **Tauri v2 셸 검증·빌드** | `src-tauri` `cargo fmt` / `clippy` / `test` / `build --release` | `fmt` / `clippy` OK, **17/17 passed** (`2` unit + `15` contract), release build **`radial-cockpit-tauri.exe` (`19,075,584` bytes)** |
| **Zero Unattended Guard** | `node scripts/verify_zero_order_surface.mjs` | **157 files (105 text / 52 JSON), 73,594 lines, 0 violations** |
| **라우트·실데이터 품질** | `node scripts/verify_routes.mjs --strict-100cells`, `node scripts/verify_data_quality.mjs` | **PASS** (`40/40` specs, `100/100` cells, `25/25` live OK, `READY_NO_KEY 19/19 100%`, Soft Error `0`) |
| **라이브 E2E 18단계 (Wave 10 게이트)** | `cockpit-server.exe` + `node scripts/verify_e2e_cockpit.mjs` | **PASS 18 / FAIL 0 / SKIP 0 (1794ms)** (KOSPI `2<=2` 추천, `global_money_flow`, 계좌요약 `200`, 빈자격증명 `400`, 수동 5중 게이트 통과) |
| **WebView2 이중 뷰포트 CDP** | `radial-cockpit-tauri.exe` (`1480×920` & `3462×1390`, `13/13` views + Toss 연결 모달) | **`totalOverflows=0`, `totalOverlaps=0`, `totalNoticeClipped=0`, `badCells=0`, `badWindowHealth=0`, `overPicked=0`, `forbiddenPicks=0`, `standbyHits=0`, `contradictoryHits=0`, `consoleErrors=[]`, `exceptions=[]`, 라이브 셀 `VERIFIED 73 / ERROR 27`, `호재 20 : 악재 11`** |

---

## 7. Wave 11 — 픽셀 가림(Occlusion) 0% · 100셀 진실 정규화 · 토스 계좌 자동 탐색 & 403 IP 진단

Wave 11은 실사용 스크린샷(`w11-ui-full.jpg` · `w11-ui-cells.jpg`)에서 식별된 3대 결함을 **3-Council(`W11A` · `W11B` · `W11C`)** 병렬 구현으로 완치하고, 객관적 픽셀 가림 `0` 검증 게이트 및 18단계 E2E·시크릿 불변식 검증을 추가한다.

### 7.1 3-Council 구현 분담 요약 (+ 통합 후속 수정 `e94cc78`)

| 작업 | 에이전트 | 핵심 해결 대상 & 구현 내용 |
| :--- | :--- | :--- |
| **W11A** | 영아 (`grok`) | **100셀 진실 정규화 & 토스 자동 탐색**: `cell_truth.rs` 블랙리스트에서 정상 실수집 6종(`c01_investing_kr_rss`, `c01_yahoo_macro`, `c03_yahoo_semi`, `c04_yahoo_commodities`, `c02_gdelt_v2_bulk`, `c03_trendforce`) 복권, `900s` 다중섹터 커버리지 & `PUBLIC_KRX` C10 시세 반영으로 정상 DB `C01..C09` 오탐 `ERROR` 35칸 제거, `cells_error_count` 서버/틱 동기화, `GET /api/v1/accounts` 무헤더(`account_scoped: false`) 자동 탐색 및 OAuth `403 toss_ip_not_allowed` vs `401 toss_auth_failed` 정밀 분류 |
| **W11B** | 영인 (`codex` / GPT 총괄 디자인) | **Zero-Occlusion 레이아웃 & 4상태 셀 표현**: `.radial-root` 5열 전용 도관 거터(`[data-flow-gutter]`)·수평 통로(`[data-flow-crossbar]`)·오브 입구(`[data-flow-aperture]`) 도입, 불투명 카드/창 `z-index: 2` 및 `FlowCanvas` 허용 통로 클립 + 정수 확장 `destination-out`(`alpha=1`) 완전 소거(기존 `0.76` 부분 스크림 및 4중 `lighter` 과노출 제거), 4상태 `deriveCellPresentation`(`live-active`/`live-quiet`/`error`/`unavailable`), 상단·창·SCC 오류 수 일원화(`cells_error_count`), `TossConnectModal` 선택적 계좌 순번 & `403` 허용 IP 안내 |
| **W11C** | 가을이 (`antigravity` / Gemini QA) | **이중 증명 픽셀 가림 `0` 감사 & E2E 게이트**: `scripts/verify_w11_pixel_occlusion.mjs`(Headless Edge/Chromium + 네이티브 WebView2 CDP + `--screenshots-dir`) 신규 작성, `scripts/verify_e2e_cockpit.mjs` 18단계 Wave 11 계약 확장(`cells_error_count` 일치, 정상 DB `C01..C09` `ERROR` 0건, `.env` 바이트 보존, `account_seq: 0/-1/"0"` `400` 및 생략 `dry_run` 비-`400`, `403 toss_ip_not_allowed` 진단 및 시크릿 0건), 본 섹션 7 통합 보고서 |
| **통합 수정** | `main @ e94cc78` | **추천 엔진 종목별 지뢰 격리 & `403` 계좌 상태 보존**: `recommender.rs`가 `TickerMineState::evaluate_entry`를 적용해 미태그 `C09-06/07` 공시가 우량주 전체(`picks`)를 차단하던 결함 제거, `service.rs` `boot`/`refresh_account_cache`가 `TOSS_ACCOUNT_SEQ` 미확정 상태에서 `toss_ip_not_allowed`(`403`) 진단을 `"토스 키가 없습니다."`로 덮어쓰지 않도록 교정 |

### 7.2 Wave 11 핵심 기술 불변식

1. **이중 증명 `occludedCanvasPixels === 0` (`scripts/verify_w11_pixel_occlusion.mjs`)**:
   - 두 대상 해상도(`1480×920` DPR `1`/`1.5`, `3462×1390` DPR `1`/`2`)에서 3개 연속 애니메이션 프레임(`+0`, `+6`, `+6` rAF)을 표본화한다.
   - 보호 표면(10개 `[data-window-id]`, `[data-testid="top-bar"]`, `[data-testid="zone1-strip"]`, `[data-testid="account-summary-strip"]`, `.scc-header`, `.scc-col`, `[data-testid^="scc-card-"]`, `.scc-item`, `[data-testid="convergence-orb-readout"]`, `[data-testid="zone3-picks"]`/`[data-testid="kospi-prime-picks"]`, `[data-testid="manual-order-window"]`, 활성 모달/오버레이)마다 **Proof A**(9포인트 `elementsFromPoint` 상 `canvas`보다 상위이면서 `alpha === 1.0`, 유효 `opacity === 1` 불투명 덮개) 또는 **Proof B**(DPR 스케일 백킹 버퍼 `ctx.getImageData` 전 픽셀 `maxAlpha === 0`) 중 최소 하나를 강제한다.
   - 동시에 `[data-flow-gutter]`, `[data-flow-crossbar]`, `[data-testid="convergence-orb"]`(읽기 영역 제외)에 `activeSkywayCanvasPixels > 0`을 확인하여 빈 캔버스로 거짓 통과하지 않도록 방지하며, 루트/허브/카드 `Zero-Scroll`, 형제 배지 겹침 `0`, `"ERROR ..."` / `"키..."` / `"비..."` 말줄임 잘림 `0`, **4자간 오류 개수 일관성**(`top-bar === window-health 합계 === scc-header === DOM error 셀`)을 검사한다.
2. **정상 DB `C01..C09` 오탐 `ERROR` 0건 & 3중 카운트 모순 제거 (`verify_e2e_cockpit.mjs` Step 1·7)**:
   - `VALID_CELL_ERROR_REASON_CODES`에 `WAITING_KEY`, `AUTH_REQUIRED`, `IP_NOT_ALLOWED`, `TOSS_IP_NOT_ALLOWED`를 포함하고, 정상 수집 DB(`live_items_ingested >= 1`, `connectors_summary.error_count === 0`, `dart_fail_closed === false`)에서는 `C01..C09` `ERROR` 셀 수가 `0`이어야 한다.
   - `connectors_summary.cells_error_count`(및 최상위 `cells_error_count`)와 `global_money_flow.error_cell_count`, 실제 `ERROR` 셀 수, `GET /api/health/summary` `cells_error_count`가 항상 동일해야 한다.
3. **토스 계좌 자동 탐색 · `403 toss_ip_not_allowed` 진단 · `.env` 무결성 (`verify_e2e_cockpit.mjs` Step 18)**:
   - Step 18 전후 `[".env", "data/.env"]` 바이너리 스냅샷 비교로 테스트 중 `.env` 파일이 1바이트도 변조되지 않음을 증명한다(Zero Secret Rule 준수).
   - `POST /api/v1/toss/credentials`는 빈 자격증명 및 명시적 `account_seq: 0`, `"0"`, `-1`을 `HTTP 400`으로 거부하는 반면, `account_seq`를 생략한 `dry_run: true` 프로브는 `400 invalid_credentials`로 막지 않고 백엔드 탐색/인증 결과(`connected: false`, 시크릿 0건)를 돌려준다.
   - `GET /api/toss/order-readiness` 및 `GET /api/v1/account/summary`는 키 미설정(`503 toss_keys_missing`), 허용 IP 미등록(`403 toss_ip_not_allowed`), 정상 활성(`enabled === true` 실주문/매수가능금액 안전 스킵)의 3가지 실전 상태를 모두 시크릿 노출(`client_secret`, `access_token`, `Bearer ...`, `tsck_...`, 원문 계좌번호) 없이 판별한다.

### 7.3 Wave 11 10대 통합 검증 게이트 매트릭스 (`main @ e94cc78` 통합 실측 결과)

| # | 검증 게이트 | 실행 명령 | Wave 11 통과 기준 | 실측 결과 |
| :---: | :--- | :--- | :--- | :--- |
| **1** | **Rust 포맷 & Clippy** | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings` | `0` diffs, `0` warnings (`exit 0`) | **PASS** — `0` diffs, 경고 `0`건 (`exit 0`) |
| **2** | **Rust 워크스페이스 테스트** | `cargo test --workspace` | 전 테스트 PASS (`>= 445 passed; 0 failed`), `cell_truth` 오탐 0건·계좌 자동탐색·`403 toss_ip_not_allowed` 포함 | **PASS** — **460 passed, 0 failed, 1 ignored** (`cockpit-app` 60, `cockpit-collector` 57, `cockpit-core` 85, `cockpit-engine` 104, `cockpit-parsers` 89 + 1 ignored, `cockpit-toss` 65) |
| **3** | **UI Vitest & 프로덕션 빌드** | `npm --prefix ui test && npm --prefix ui run build` | 전 테스트 파일 PASS (`0 failed`), `tsc && vite build` `exit 0` | **PASS** — **11 files · 148/148 passed**, Vite **54 modules (632ms)** |
| **4** | **Tauri v2 셸 게이트** | `cargo fmt/clippy/test/build --release --manifest-path src-tauri/Cargo.toml` | 경고 `0`, unit + IPC contract 전부 PASS, `radial-cockpit-tauri.exe` release 빌드 완료 | **PASS** — fmt/clippy OK, **17/17 passed** (`2` unit + `15` contract, 총 Rust+Tauri **477 passed, 0 failed, 1 ignored**), `radial-cockpit-tauri.exe` (`19,203,584`B), `cockpit-server.exe` (`12,621,312`B) |
| **5** | **Zero Unattended Auto-Trading** | `node scripts/verify_zero_order_surface.mjs` | **위반 `0`건** (`exit 0`); 수동 허용목록 & 레거시 `/api/orders*` `403` 유지 | **PASS** — **159 files (107 text / 52 JSON), 74,354 lines, 위반 0건** (`exit 0`) |
| **6** | **40커넥터 & 100셀 라우트 감사** | `node scripts/verify_routes.mjs --strict-100cells` | 스펙 `40/40`, `100/100` 셀 커버, 무키 라이브 프로브 `25/25` HTTP `200` | **PASS** — **`40/40` specs OK, `100/100` cells covered** (`exit 0`) |
| **7** | **실데이터 품질 감사** | `node scripts/verify_data_quality.mjs` | `READY_NO_KEY` `19/19 (100%)`, Soft Error `0`, UTF-8/파싱 오류 `0` | **PASS** — `40 = 25 live + 14 waiting_key + 1 local`, live **25/25 OK**, **`READY_NO_KEY 19/19 (100%)`**, Soft Error `0`, parse `0` |
| **8** | **라이브 18단계 E2E 하네스** | `node scripts/verify_e2e_cockpit.mjs` (라이브 `cockpit-server.exe`) | **PASS 18 / FAIL 0 / SKIP 0**: `C01..C09` 오탐 `0`, `cells_error_count` 일치, `.env` 바이트 무변조, `account_seq: 0/-1/"0"` `400`, 생략 `dry_run` 비-`400`, `403 toss_ip_not_allowed`·시크릿 `0`건 | **PASS 18 / FAIL 0 / SKIP 0 (505ms)** — `WARMED`: `PUBLIC_KRX`, `live=1340`, `picks=2`, `C01..C09 ERROR=0`, `cells_error_count=6`, `total_scored=2`, `toss_ip_not_allowed` 403/200 일치, `.env` 미변조, 시크릿 0건 |
| **9** | **이중 뷰포트 픽셀 가림 `0` 게이트 (HTTP + WebView2 CDP)** | `EXPECT_HEALTHY_DB=1 node scripts/verify_w11_pixel_occlusion.mjs` (`1480×920` & `3462×1390`, DPR `1/1.5/2`) | `occludedCanvasPixels === 0`, `maxProtectedAlpha === 0`, `activeSkywayCanvasPixels > 0`, `scrollOverflows === 0`, `badgeOverlaps === 0`, `truncatedCells === 0`, 4자간 오류 수 모순 `0` | **PASS (HTTP Edge 4/4 + WebView2 CDP `Edg/158.0.4370.45` 4/4)** — 8회 전수 **`occludedPx=0, maxAlpha=0, overflows=0, overlaps=0, truncated=0, C01..C09 ERROR=0`**; HTTP `V=94/E=5, skywayPx=13,393..56,298`; WebView2 `V=90/E=0, skywayPx=13,386..68,811` |
| **10** | **Git 위생 & 시크릿 안전** | `git status --short && git diff --check` | `.env`, `data/*.db*`, `ui/dist/`, `target/`, 시크릿 리터럴 추적/스테이징 `0`건 | **PASS** — `.env`·DB·빌드 산출물 미추적 (`0`건), `git diff --check` 클린 |

---

## 8. Wave 12 — 2× 광폭 외곽 레일 · 100셀 무말줄임(Zero-Truncation) · 무탭 단일 화면 상황실 · 토스 키 재확인 & C10 실시간 진실 동기화

Wave 12는 실사용 Tauri 스크린샷(`2242×1436`)에서 식별된 레일 협소(`343px`)·셀 제목 말줄임(`…`)·6탭 분할·C10 `검증 대기` 고착·토스 키 재입력 강제·검증 사이트 도메인 오매칭(`c07_`·`ECB`/`PCB`·`blockade`) 결함을 **3-Council(`W12A` · `W12B` · `W12C`)** 병렬 구현과 **3중 뷰포트 × 다중 DPR(HTTP 7종 + 네이티브 WebView2 CDP 7종 = 14회)** 게이트로 완치한다.

### 8.1 3-Council 구현 분담 요약 (W12A · W12B · W12C)

| 작업 | 에이전트 | 핵심 해결 대상 & 구현 내용 |
| :--- | :--- | :--- |
| **W12A** | 백엔드 (Rust + Tauri) | `GET /api/v1/account/summary?refresh=1` 캐시 우회 라이브 프로브, `account/summary` & `order-readiness` `keys_configured` 불리언 계약(시크릿 0건), `DirtyCellDto` `collection_status`/`collection_reason_code`/`collection_reason_ko`/`verified_sources`/`last_verified_at` 직렬화 및 `C10` 시세/수급 진실 변경 시 dirty 마킹, `src-tauri` `exe` 상위 경로 `find_dev_root_from`, `catalog.rs` ASCII 경계 매칭 + 비지뢰 폴백 및 도메인 스코핑(`c07_`/`ECB`/`PCB`/`blockade` 오매칭 차단·DB 정화) |
| **W12B** | 프론트엔드 (UI + Vitest) | 3중 뷰포트 대응 `~2×` 광폭 외곽 레일 & 컴팩트 허브, `100/100` `.cell-name` 무말줄임(Zero-Truncation), `HubModeSwitcher` 6탭 제거 및 7대 모듈 단일 화면 동시 가시화(Zero-Scroll), `keysConfigured` 기반 1-클릭 `[연결 재확인]`(키 입력폼 기본 숨김), WS `dirty_cells` C10 실시간 동기화, 정갈한 다크글래스/플라즈마 도관 FX 및 `ui/src/test/` Vitest 보강 |
| **W12C** | QA 하네스 & 보고서 | `scripts/verify_w11_pixel_occlusion.mjs` 3중 뷰포트(`1480×920`·`2242×1436`·`3462×1390`)·기하/무말줄임/무탭 7모듈/PNG IHDR/채도 Flow FX 게이트, `scripts/verify_e2e_cockpit.mjs` `keys_configured`·`?refresh=1`·`ts[cs]k_` 시크릿 스캐너·WS `dirty_cells` 진실 동기화·`C10` 라이브 전환·검증 사이트 도메인 정확성 게이트, 본 섹션 8 통합 보고서 |

### 8.2 Wave 12 핵심 기술 불변식 & 3중 뷰포트 실측 좌표표

| 뷰포트 (`width × height`) | DPR 범위 | Wave 11 레일 / 허브 폭 | Wave 12 목표·실측 레일 / 허브 폭 | `.cell-name` 말줄임 (`100/100`) | 스크롤 / 가림 픽셀 |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **`1480 × 920`** (표준 데스크톱) | `1.0`, `1.5` | `343px` / `750px` | 좌/우 각 **`466px`** / 허브 **`516px`** (셀 최소 `89×68px`) | `0`건 (`100/100` 완전 표시) | `0` / `0 px` |
| **`2242 × 1436`** (실사용 Tauri 창) | `1.0`, `1.25`, `1.5` | `343px` / `1,516px` | 좌/우 각 **`706px`** (**`2.06×`**) / 허브 **`769px`** (셀 최소 `135×111px`) | `0`건 (`100/100` 완전 표시) | `0` / `0 px` |
| **`3462 × 1390`** (울트라와이드) | `1.0`, `2.0` | `554px` / `2,310px` | 좌/우 각 **`1,091px`** (**`1.97×`**) / 허브 **`1,209px`** (셀 최소 `211×107px`) | `0`건 (`100/100` 완전 표시) | `0` / `0 px` |

1. **100셀 무말줄임(Zero-Truncation) 이중 판정**: `el.scrollWidth/Height`, 부모/글자 `Range` `DOMRect` 포함 검사, 형제 배지 비겹침에 더해 오프스크린 비클램프 측정 프로브로 `-webkit-line-clamp`·`text-overflow: ellipsis` 숨김 절단까지 `0`건 검증.
2. **무탭(Tabless) 7대 모듈 단일 화면 완결성**: `.hub-tabs`/`hub-mode-switcher` DOM 0건, 계좌 요약 · 1H 정세/수급 · 전진 채점 & 커넥터 헬스 · 수렴 코어 & 속보 · KOSPI 대형주 후보 · 토스 수동 주문 · 보유/감시 대응책 7모듈 동시 뷰포트 내 렌더링 + Zero-Scroll + 채도 있는 에메랄드/크림슨 플라즈마 도관 유지.
3. **토스 키 재확인 & 시크릿 무노출 계약**: `keys_configured` 불리언 일관성 계약, `?refresh=1` 캐시 우회(`Cache-Control: no-store` 및 `as_of` 갱신) 실증, `ts[cs]k_` 패턴 `0`건, `.env` 바이트 무변조, `ANY /api/orders*` HTTP `403` 및 `verify_zero_order_surface.mjs` 위반 `0`건 유지.
4. **`C10` WS `dirty_cells` 실시간 진실 동기화 & 도메인 정확성**: `DirtyCellDto` 의 `collection_status`·`collection_reason_code`·`collection_reason_ko`·`verified_sources`·`last_verified_at` 직렬화로 부트 `검증 대기` 고착 제거 및 `C01..C06`/`C08..C10` 내 `c07_`·`ECB`/`PCB`·`blockade` 오매칭 `0`건 검증.

### 8.3 Wave 12 10대 통합 검증 게이트 매트릭스 (`main` 통합 완료)

| # | 검증 게이트 | 실행 명령 | Wave 12 통과 기준 | 실측 결과 |
| :---: | :--- | :--- | :--- | :--- |
| **1** | **Rust 포맷 & Clippy** | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings` | `0` diffs, `0` warnings (`exit 0`) | **PASS** — `fmt` diff 0건, `clippy --workspace --all-targets -- -D warnings` 경고 0건 |
| **2** | **Rust 워크스페이스 테스트** | `cargo test --workspace` | 전 테스트 PASS (`0 failed`), `?refresh=1`·`keys_configured`·`DirtyCellDto` 진실·도메인 경계 매칭 포함 | **PASS** — **470 passed, 0 failed, 1 ignored doc-test** (`app 68`, `collector 57`, `core 87`, `engine 104`, `parsers 89`, `toss 65`), `cockpit-server.exe` (`12,657,664`B) |
| **3** | **UI Vitest & 프로덕션 빌드** | `npm --prefix ui test && npm --prefix ui run build` | 전 파일 PASS (`0 failed`), 무탭·`keysConfigured`·`C10` 동기화 포함, `tsc && vite build` `exit 0` | **PASS** — **11 files / 159 passed**, `tsc && vite build` **1.14s** (`54` modules) |
| **4** | **Tauri v2 셸 게이트** | `cargo fmt/clippy/test/build --release --manifest-path src-tauri/Cargo.toml` | 경고 `0`, 22 IPC(`19` 읽기 + `3` 수동) 계약 PASS, `find_dev_root_from` 포함, release 빌드 완료 | **PASS** — fmt/clippy OK, **18 passed, 0 failed** (`3` lib + `15` contract, 총 Rust+Tauri **488 passed, 0 failed, 1 ignored**), `radial-cockpit-tauri.exe` (`19,245,568`B) |
| **5** | **Zero Unattended Guard** | `node scripts/verify_zero_order_surface.mjs` | 위반 `0`건 (`exit 0`), `ManualOrderWindow.tsx` 타이머 `0`건 | **PASS** — **159 files (107 text / 52 JSON), 76,247 lines, 위반 0건** (`exit 0`) |
| **6** | **40커넥터 & 100셀 라우트 감사** | `node scripts/verify_routes.mjs --strict-100cells` | 스펙 `40/40`, `100/100` 셀 커버, 무키 라이브 HTTP `200` | **PASS** — **100/100 cells covered** (`exit 0`) |
| **7** | **실데이터 품질 감사** | `node scripts/verify_data_quality.mjs` | `READY_NO_KEY` `19/19 (100%)`, Soft Error `0`, 파싱 오류 `0` | **PASS** — `40 = 25 live + 14 waiting_key + 1 local`, **25/25 OK**, **`READY_NO_KEY 19/19 (100%)`**, Soft Error `0`, parse `0` |
| **8** | **라이브 18단계 E2E 하네스** | `node scripts/verify_e2e_cockpit.mjs` | **PASS 18 / FAIL 0 / SKIP 0**, `keys_configured`·`?refresh=1`·WS `dirty_cells` 진실·`C10` 라이브 전환·도메인 정확성(`c07_`/`ECB`/`PCB`/`blockade` `0`건)·시크릿 `0`·`.env` 무변조 | **PASS 18 / FAIL 0 / SKIP 0 (661ms)** — `PUBLIC_KRX`, `C10-01=VERIFIED_LIVE`, `V=94/E=6`, `keys_configured=true`, `?refresh=1` OK, 도메인 오매칭 `0`건, 시크릿 `0`건, `.env` 미변조 |
| **9** | **3중 뷰포트 × 다중 DPR 픽셀·기하·무말줄임 게이트** | `EXPECT_HEALTHY_DB=1 node scripts/verify_w11_pixel_occlusion.mjs --screenshots-dir ...` (`HTTP 7회 + WebView2 CDP 7회 = 14회`) | 14회 전수 `occludedPx=0`, `maxAlpha=0`, 2× 레일/허브 폭 준수, `.cell-name` 잘림 `0/100`, 무탭 7모듈 동시 가시, `overflow=0`, `overlap=0`, 4자간 오류 수 일치, PNG IHDR·채도 Flow FX 검증 통과 | **PASS (HTTP Edge 7/7 + Native WebView2 CDP `Edg/158.0.4370.45` 7/7 = 14/14)** — 전수 **`titleTrunc=0, tabs=0, missingMod=0, occludedPx=0, maxAlpha=0, overflows=0, overlaps=0, truncated=0`**, `V=94, active=77, E=5`, `skywayPx=11,905..59,090` (`em/cr > 0`) |
| **10** | **Git 위생 & 시크릿 안전** | `git status --short && git diff --check` | `.env`·DB·빌드 산출물 미추적 (`0`건), `git diff --check` 클린 | **PASS** — `.env`·DB·빌드 산출물 미추적 (`0`건), `git diff --check` 클린 |
