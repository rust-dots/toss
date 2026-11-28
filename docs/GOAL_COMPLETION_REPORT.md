# Radial Intelligence Trading Cockpit — Phase 1~5 최종 완료 보고서

> **원칙 준수**: **100% 읽기 전용(Zero Order Surface)**. 앱 내 주문 실행·조건주문·주문 수정/취소 기능은 구조적으로 배제되었으며(`ANY /api/orders*` → HTTP `403 order_submission_disabled`), 실제 매매 주문은 사용자가 토스증권 앱/WTS에서 직접 수행한다.

---

## 1. 최종 통합 결과 요약 (`main` 브랜치)

`C:\Users\권을\Documents\toss` (`radial_intelligence_trading_design.md` v2.0 기반)에서 **8-에이전트 협동(가을이 총괄 + 수민·성영·종환·엄마·아부지·영인·영아)** 으로 Phase 1~3 코어·UI·Tauri v2 구축 및 Phase 4~5 **정보의 질·1시간 정세 변화·보유종목 대응책(Playbook)·실데이터 라이브 수집 통합**까지 완료해 `main`에 머지 및 검증했다.

### 최근 Wave 5 핵심 통합 커밋 (`main`)
| 커밋 | 내용 |
| :--- | :--- |
| `c1dba51` / `38e17dc` | **Wave 5A UI 정렬**: `ui/src/api/client.ts`·`HubTabs.tsx`·`apiClient.test.ts` — Pick 품질 메타 5종(`quality_score`, `quality_grade`, `independent_sources_u`, `cross_window_k`, `official_source_backed`), `BULLISH`/`BEARISH`/`MIXED` → `UP`/`DOWN`/`FLAT`, `PlaybookAction` 매핑, `{ ok, situation }`/`{ ok, latest }` 정규화 |
| `71bca42` / `a30a70f` | **Wave 5A App 통합**: `crates/cockpit-app` — 실데이터 품질/중복제거/C01~C09 셀 점등, 1시간 정세 변화 백그라운드 루프, 보유종목 대응책·셀 원천 근거 HTTP 라우트 통합 |
| `6f39caf` / `9464603` | **Wave 5B Tauri 통합**: `src-tauri/src/lib.rs`, `src-tauri/tests/contract.rs` — `CockpitService::boot_with_file_db` 우선 부팅(실패 시 in-memory 폴백), 4개 라이브 백그라운드 루프 + 4Hz `cockpit:tick` 포워더, 읽기 전용 IPC 커맨드 15개 |
| `2d62cdb` / `f0da0ec` | **Wave 5 Live Fix**: 부팅 토큰 버킷(`spec.token_bucket_per_min`) 시드, `apply_shadow_snapshots` `C01..C09` 소등 덮어쓰기 차단(`row() == 10` 가드), `buffer_unordered(12)` 스트리밍 수집(HTTP 7s/사이트 10s 타임아웃) + WS 공개 REST 폴백(`probe_override_url`), 회귀 테스트 `shadow_tick_preserves_live_c01_c09_cells` 추가 |
| `ee4cdb0` / `7d72d61` | **Wave 5 UTF-8 패닉 수정**: `crates/cockpit-parsers/src/{rss.rs, html_feeds.rs}` — `is_soft_error_xml`/`is_soft_error_page`의 바이트 슬라이싱을 `is_char_boundary`로 내림 보정(`c09_mk_rss` 한국어 XML 패닉 차단 + 경계 회귀 테스트 2건) |
| `fbda377` / `b4c8125` | **Wave 5 UI 흐름선 폴리싱**: `ui/src/App.tsx` — 대기(`!traceMode`) 방사형 흐름선을 `attention_score` 상위 8개(`MAX_IDLE_ARCS = 8`)로 제한(`TRACE FLOW` 모드에서는 전 원인 셀 점등 유지) |

---

## 2. 아키텍처 및 주요 기능 현황

1. **6개 Rust 워크스페이스 크레이트 (`crates/*`)**
   - **`cockpit-core`**: 100셀(C01~C10 × 10셀)·41종목 매핑(`catalog.rs`), SQLite WAL 영속 저장소(`db.rs`), 신디케이션 중복제거(`dedup.rs`), DART 60초 Fail-Closed 게이트 + 한영 부정/취소 렉시콘(`gate.rs`), 10×10 히트맵(`heatmap.rs`), 정보 품질·원천 근거·1H 정세 스냅샷 저장.
   - **`cockpit-collector`**: 40개 커넥터 스펙(`connectors/*.spec.json`), 토큰 버킷(`rate_limit.rs`), HTTP/CSV/JSON/XML/RSS 페처(`fetcher.rs`), 3-strike 서킷 브레이커(`health.rs`), 스케줄러·KRX KIND POST·Upbit/Binance REST 폴백·GDELT ZIP(`runtime.rs`).
   - **`cockpit-parsers`**: 멀티프로토콜 파서(`fred`, `gdelt`, `krx_kind`, `html_feeds`, `json_feeds`, `rss`, `quality.rs`), UTF-8 문자 경계 안전 슬라이싱.
   - **`cockpit-engine`**: `openbot`(원자적 SHA-256 브리지 + 폴백), `timeline`(KST 장전/장중/15:10 락/15:35 EOD 채점), `jev`(6-action 판정 + DART Fail-Closed), `recommender`(Top-3 픽 + 품질 메타 5종), `situation.rs`(1H 정세 레짐 `RISK_ON`/`NEUTRAL`/`CAUTION`/`RISK_OFF`·셀 변화량·섹터 모멘텀·한국어 요약), `playbook.rs`(보유종목 대응책 `HOLD`/`TRIM_PROFIT`/`DEFEND_WATCH`/`CUT_LOSS_ALERT`/`ROTATE_CANDIDATE`, 손절·1/2차 익절 참고가, 무효화 트리거, 3단계 행동 가이드, 교체 후보, `read_only_notice_ko`), `watchlist`, `scoring`.
   - **`cockpit-toss`**: OAuth2 단일토큰 락(`token.rs`), 70% 소프트 레이트리밋(`rate_limit.rs`), 읽기 전용 REST(`rest.rs`: `assert_read_only_path`, `fetch_multi_quotes_readonly`), 시세·호가 전용 WS(`ws.rs`: `trade:kr`/`orderbook:kr` 허용, `personal:*` 거부), ShadowFeed 6시나리오(`shadow.rs`: `hourly_regime_shift`, `macro_shock` 포함), C10 셀 평가(`cells.rs`).
   - **`cockpit-app`**: `CockpitService` (`service.rs`), 4개 백그라운드 루프(`background.rs`), Axum REST + 4Hz `/ws` + `ANY /api/orders*` 403 구조적 차단(`server.rs`), `cockpit-server.exe` 바이너리(`18,715,648` 바이트).
2. **프론트엔드 UI & Tauri v2 데스크톱 셸 (`ui/`, `src-tauri/`)**
   - **`ui/`**: 10×10 프로스트 글래스 방사형 히트맵 + 중앙 허브 4탭(`추천 & 감시`, `정세 변화 1H`, `전진 채점`, `커넥터 헬스`) + 단일 `FlowCanvas` + Pick 정보 품질 배지 + `[1H 정세 체크]` 버튼 + 수동 `[매수 기록]` 폼(읽기 전용 보유등록) + 보유종목 대응책 아코디언 + 선택 셀 원천 근거 스트립.
   - **`src-tauri/`**: 독립 Tauri v2 데스크톱 앱 (`radial-cockpit-tauri.exe`, `25,584,640` 바이트), 영속 파일 DB + 4개 백그라운드 루프 + 읽기 전용 IPC 커맨드 15개.

---

## 3. 최종 검증 게이트 결과 (`main` 최종 머지 후 일괄 통과)

| 검증 항목 | 명령 / 대상 | 최종 결과 |
| :--- | :--- | :--- |
| **Rust 포맷 & 린트** | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` | 경고 0건, 통과 (`exit 0`) |
| **Rust 워크스페이스 테스트** | `cargo test --workspace` | **357 passed; 0 failed** (`cockpit-app` api_contract 18 + boot_smoke 2, `cockpit-collector` lib 54 + load_real_specs 1, `cockpit-core` lib 74, `cockpit-engine` lib 79, `cockpit-parsers` lib 86, `cockpit-toss` lib 30 + mock_toss_e2e 13; + 1 ignored doc-test) |
| **프론트엔드 테스트 & 빌드** | `cd ui && npm test && npm run build` | **5 test files, 55 tests passed**, Vite 프로덕션 빌드 `470ms` 완료 |
| **Tauri v2 셸 검증 & 빌드** | `src-tauri` `cargo fmt` / `clippy` / `test` / `build` | **6 passed** (`lib` 2 + `contract` 4), `radial-cockpit-tauri.exe` (`25,584,640` bytes) 빌드 완료 |
| **Zero Order Surface 감사** | `node scripts/verify_zero_order_surface.mjs` | **127개 파일(텍스트 76 / JSON 51)** 스캔, **위반 0건** |
| **40커넥터 라우트 & 100셀 감사** | `node scripts/verify_routes.mjs --strict-100cells` | 스펙 `40/40` OK (위반 0, Toss 스펙 위반 0, 100셀 커버리지 **100%**); 프로브 `26`건 중 라이브 HTTP 200 **25/25 OK** (`c10_shadow_feed` 1건은 `LOCAL_ONLY`로 스크립트 집계상 `probes_local=1`/`probes_failed=1`, `exit_code=0`) — [ROUTE_HEALTH_REPORT.json](../rea-evidence/ROUTE_HEALTH_REPORT.json) |
| **실데이터 품질 감사** | `node scripts/verify_data_quality.mjs` | `total_specs=40`, `live_probed=25` **OK 25 / FAIL 0**, `READY_NO_KEY` **100% (19/19)**, `WAITING_KEY=14`, `LOCAL_ONLY=1`, Soft Error **0건**, 파싱 깨짐/네트워크 오류 **0건** (`PASS`) — [DATA_QUALITY_REPORT.json](../rea-evidence/DATA_QUALITY_REPORT.json) |
| **OpenBot 원자적 브리핑** | `node scripts/openbot_runner.mjs` | `data/openbot/briefing_20261128.json` (`schema_version 1.1.0`, 후보 5종·지뢰 차단 2종, SHA-256 재검증 OK, `.tmp` 잔여 0개) |
| **라이브 실수집 텔레메트리** | `cockpit-server.exe` (`http://127.0.0.1:8787`) 15s 기동 로그 | `collector round finished due=25 ok=24 err=1 ingested=401 elapsed_ms=10020` (패닉 0건), `live_items_ingested=401`, `quality_summary={"avg_score":54.85...,"grade_a":1,"grade_b":294,"total":401}`, `non_c10_lit=68` |
| **라이브 E2E 계약 검증** | `node scripts/verify_e2e_cockpit.mjs` (1~14단계) | **PASS 14 / FAIL 0 / SKIP 0** (총 `256ms`, `POST /api/orders` 403 차단, 1H 정세 `CAUTION`, `005930` `TRIM_PROFIT` 대응책, `C03-02` 원천 근거 4건, 품질 메타 계약 포함) |
| **Chrome CDP 라이브 UI 6화면 감사** | 실제 서버(`127.0.0.1:8787`) 연결 브라우저 렌더링 | 콘솔 에러 **0건**, 예외 **0건**, 금지 주문 UI **0건** (`forbiddenOrderUi: []`), `1480×920` 6화면 캡처 완료 (`ui_cockpit_live.png` 330 KB, `ui_cockpit_trace.png` 320 KB, `ui_holding_playbook.png` 304 KB, `ui_hourly_situation.png` 332 KB, `ui_connector_health.png` 312 KB, `ui_scorecard.png` 244 KB) |

---

## 4. 실행 및 실키(`.env`) 전환 가이드

자세한 운영/QA 절차는 [RUNBOOK_AND_QA.md](RUNBOOK_AND_QA.md) 및 [DATA_QUALITY_AND_PLAYBOOK_GUIDE.md](DATA_QUALITY_AND_PLAYBOOK_GUIDE.md)를 참고한다.

1. **로컬 웹/HTTP 조종석 서버 실행 (`127.0.0.1:8787`)**
   ```powershell
   cd C:\Users\권을\Documents\toss
   .\target\debug\cockpit-server.exe
   # 브라우저에서 http://127.0.0.1:8787 접속 (Ctrl+C로 종료)
   ```
2. **Tauri v2 데스크톱 앱 실행**
   ```powershell
   C:\Users\권을\Documents\toss\src-tauri\target\debug\radial-cockpit-tauri.exe
   ```
3. **실시간 API 키 전환 (`.env`, 현재 14개 키 기반 라우트는 `WAITING_KEY` 상태)**
   - [`.env.example`](../.env.example)을 루트 `.env`(Git 미추적)로 복사한 뒤 필요한 키를 채우고 서버/앱을 재기동하면 `WAITING_KEY` 라우트가 자동 활성화된다:
     - **P0 핵심**: `TOSS_CLIENT_ID`, `TOSS_CLIENT_SECRET`, `TOSS_ACCOUNT_SEQ` (읽기 전용 시세/잔고 조회 전용, 주문 권한 불필요), `DART_API_KEY`, `DEEPSEEK_API_KEY`, `TYPESAFE_API_KEY`
     - **P1 공식 데이터 확장**: `NAVER_CLIENT_ID`, `NAVER_CLIENT_SECRET`, `FRED_API_KEY`, `ECOS_API_KEY`, `EXIM_API_KEY`, `EIA_API_KEY`, `DATA_GO_KR_API_KEY`
     - **P2 백업/선택**: `OPENFDA_API_KEY`, `KRX_API_KEY`
