# RUNBOOK & QA — 라디얼 인텔리전스 트레이딩 코크핏

> Phase 3 QA 초안은 영아가 2026-11-27에 작성했다. Wave 8 검증 절차는 §5.1에 있다.
> 시세 수집과 추천은 읽기 전용이다. Wave 8은 주문 창에서 사용자가 직접 확인한 수동 제출과 취소를 토스 OpenAPI에 허용한다. 무인·예약·조건 주문은 금지한다.

---

## 1. 사전 요구 사항

| 항목 | 요구 버전/내용 |
| :--- | :--- |
| Node.js | 22 이상 (내장 `fetch`, 전역 `WebSocket` 사용 — 0-의존성 스크립트) |
| Rust 툴체인 | `rustup` 안정 채널 (에디션 2021, `rust-version = 1.75`) |
| OS | Windows 10/11 (WSL2 또는 네이티브 모두 가능 — 경로에 한글이 있으면 환경변수 사용 권장) |
| 포트 | `8787` (코크핏 서버 기본). 사용 중이면 `COCKPIT_BIND_ADDR`를 설정한다. |

---

## 2. 0-키 Shadow/라이브 무키 20종 기동

API 키가 하나도 없어도 **20개 커넥터(READY_NO_KEY)** 는 즉시 동작한다.

### 2.1 무키 20종 목록 (Phase 1 Shadow 구성)

| 창 | site_id | 소스 |
| :--- | :--- | :--- |
| C01 | `c01_binance_ws` | 바이낸스 실시간 WS (BTC 등) |
| C01 | `c01_fred_csv` | FRED 금리 CSV 직통 |
| C01 | `c01_investing_kr_rss` | Investing.com 한국어 RSS |
| C01 | `c01_upbit_ws` | 업비트 실시간 WS (KRW 마켓) |
| C02 | `c02_aljazeera_rss` | Al Jazeera RSS |
| C02 | `c02_bbc_world_rss` | BBC World RSS |
| C02 | `c02_gdelt_v2_bulk` | GDELT v2 대량 지정학 이벤트 |
| C02 | `c02_korea_gov_press` | 대한민국 정책브리핑 RSS |
| C02 | `c02_ustr_rss` | USTR 보도자료 RSS |
| C02 | `c02_whitehouse_rss` | 백악관 RSS |
| C03 | `c03_sec_edgar` | SEC EDGAR (NVDA 등 공시) |
| C05 | `c05_sse_scfi` | 상하이운항교환 SCFI 지수 |
| C07 | `c07_clinicaltrials_v2` | ClinicalTrials.gov v2 |
| C07 | `c07_openfda` | openFDA |
| C09 | `c09_edaily_rss` | 이데일리 RSS |
| C09 | `c09_einfomax_rss` | 인포맥스 RSS |
| C09 | `c09_hankyung_rss` | 한국경제 RSS |
| C09 | `c09_krx_kind_today` | KRX KIND 당일 공시 |
| C09 | `c09_mk_rss` | 매일경제 RSS |
| C10 | `c10_shadow_feed` | **ShadowFeed — 토스 스키마 호환 합성 이벤트 (Phase 1 핵심)** |

나머지 20개는 무료 키(`READY_WITH_FREE_KEY`, 12종)·토스 키(`READY_WITH_TOSS_KEY`, 2종)·
조건부(`CONDITIONAL`, 6종)로, 키를 넣을수록 창이 채워진다.

### 2.2 기동 순서 (키 없음)

```powershell
# 1) 저장소 루트에서
cd <repo-root>

# 2) (선택) .env 생성 — 없으면 무키 20종만 자동 기동
Copy-Item .env.example .env   # 값은 비워 둬도 됨 (커밋 금지 — .gitignore 처리됨)

# 3) Rust 서버 빌드 + 실행 (§3 참조)
cargo run --release -p cockpit-app --bin cockpit-server
# → http://127.0.0.1:8787 에서 코크핏 기동, ShadowFeed 가 C10 창을 채운다
```

- Shadow 모드에서는 `c10_shadow_feed` 가 토스 공식 스키마와 동일한 필드명의 합성
  체결/호가 이벤트를 만들어 100셀 히트맵을 검증한다.
- DART 공시가 없어도 `dart_fail_closed` 게이트가 새 BUY 추천만 막을 뿐, 나머지
  감시·추천 표시는 동작한다 (§5.6-3).

---

## 3. Rust 서버 & Tauri v2 데스크톱 빌드/실행

### 3.1 워크스페이스 구성

```
Cargo.toml (workspace)
├─ crates/cockpit-core        # 100셀 히트맵·중복 제거·Jev·SQLite WAL (단일 기록자)
└─ crates/cockpit-collector   # 커넥터 로더·토큰버킷·페처
```

### 3.2 헤드리스 서버 (브라우저 UI)

```powershell
# 디버그 빌드 (빠른 반복)
cargo run -p cockpit-app --bin cockpit-server

# 릴리스 빌드 (성능)
cargo run --release -p cockpit-app --bin cockpit-server
```

- 기본 바인딩: `127.0.0.1:8787` (REST API + `/ws` + 정적 UI 서빙)
- 포트 변경: `$env:COCKPIT_BIND_ADDR = "127.0.0.1:8800"`을 설정한 뒤 실행
- 데이터베이스: `data/cockpit.db` (WAL) — `.gitignore` 처리됨

### 3.3 Tauri v2 데스크톱 앱

저장소 루트에서 UI를 빌드한 뒤 독립 Tauri 워크스페이스를 빌드한다.
기본 `custom-protocol` 기능이 `ui/dist`를 실행 파일에 내장한다.

```powershell
npm --prefix ui ci
npm --prefix ui run build
cargo build --manifest-path src-tauri/Cargo.toml
```

Windows에서는 `src-tauri/target/debug/radial-cockpit-tauri.exe`를 빈 폴더로 복사해 실행할 수 있다.
WebView2 Runtime이 필요하며 UI와 수집기는 데스크톱 프로세스에서 동작한다.
`COCKPIT_ROOT` 또는 현재 작업 폴더의 상위 경로에 `config/cell_catalog.json`과 `connectors/`가 있으면 해당 개발 루트를 사용한다.
독립 실행에서는 `%LOCALAPPDATA%\com.andong.radialcockpit\data\cockpit.db`에 데이터를 저장한다.
앱 로컬 데이터 폴더를 사용할 수 없으면 `%TEMP%\com.andong.radialcockpit`를 사용한다.
첫 실행에 필요한 커넥터 스펙 40개는 설치 리소스 또는 실행 파일 내장본으로 준비된다.

```powershell
# Tauri CLI (1회)
cargo install tauri-cli --version "^2"

# 데스크톱 개발 실행 (별도 터미널에서 npm --prefix ui run dev 실행 중)
cargo run --manifest-path src-tauri/Cargo.toml --no-default-features

# Windows 배포용 번들 빌드 (UI 빌드 훅 자동 실행)
cargo tauri build
# 결과: src-tauri/target/release/bundle/msi/*.msi, .../nsis/*.exe
```

> Tauri v2 IPC 계약(`cockpit:tick` 4Hz dirty-cell diff, `get_recommended_picks`,
> `trace_ticker`, `set_cell_pin`, `set_focus_holding`, `upsert_watchlist_holding`)은
> `docs/reports/abuji_data_contracts.md` §6 참조. Wave 8 수동 주문 검증 기준은 §5.1에 있다.

### 3.4 프런트엔드 개발 서버 (핫리로드, 데스크톱 없이)

```powershell
cd ui
npm install
npm run dev      # Vite 개발 서버 — API 는 http://127.0.0.1:8787 로 프록시
```

---

## 4. `.env` 키 단계적 추가 가이드

`.env` 는 커밋하지 않는다 (`.gitignore` 에 `.env`/`.env.*` 등록 완료, `.env.example` 만
저장소에 있음). **한 번에 하나씩** 추가하고, 추가할 때마다 `node scripts/verify_routes.mjs`
로 프로브 결과를 확인한다.

### 단계 0 — 키 없음 (위 표의 무키 20종)

아무것도 설정하지 않는다. `c10_shadow_feed` 가 시장 데이터를 대신한다.

### 단계 1 — 무료 공식 키 (P1, 즉시 발급)

| 키 | 발급처 | 열리는 창 |
| :--- | :--- | :--- |
| `FRED_API_KEY` | fred.stlouisfed.org/docs/api/api_key.html | C01 거시 (JSON API 루트 추가) |
| `ECOS_API_KEY` | ecos.bok.or.kr | C01-06 한국 금리 |
| `EXIM_API_KEY` | koreaexim.go.kr | C01-03 환율 공식 |
| `EIA_API_KEY` | eia.gov/opendata/register.php | C04 원유·천연가스 |
| `DATA_GO_KR_API_KEY` | data.go.kr | C05 관세 10일·C08 주식정보 |
| `NAVER_CLIENT_ID`/`NAVER_CLIENT_SECRET` | developers.naver.com | C09 뉴스 API 보강 |
| `OPENFDA_API_KEY` | open.fda.gov | C07 (분당 한도 상향) |
| `KRX_API_KEY` | openapi.krx.co.kr | C08 EOD 기초통계 |

### 단계 2 — Open DART (P0급, 무료)

```
DART_API_KEY=발급키     # opendart.fss.or.kr — 1일 10,000건 한도
```

- 60초 Fail-Closed 게이트가 켜진다: 공시 갱신이 60초를 넘으면 신규 BUY/ROTATE 추천 생성이
  자동 중단된다 (`connector_health.dart_fail_closed`).
- 지뢰 차단(C09-06 유증·CB·BW, C09-07 관리종목)이 실데이터로 동작하기 시작한다.

### 단계 3 — 토스증권 Open API (P0, 실계정 연동)

```
TOSS_CLIENT_ID=
TOSS_CLIENT_SECRET=
TOSS_ACCOUNT_SEQ=
```

발급: 토스증권 앱 → 개발자 센터(developers.tossinvest.com) → API 키 발급.

> **필수: 발급 즉시 WTS 설정 > Open API > 허용 IP 관리에 서버 공인 IP 등록.**
> 미등록 IP 요청은 403(`ip-not-allowed`/`edge-blocked`)으로 거부된다. 사무실/클라우드에서
> 돌릴 경우 고정 IP(EIP)를 권장한다.

토스 키가 들어오면 `c10_toss_openapi_rest`(실시간 시세·호가·체결)와
`c10_toss_openapi_ws`(realtime-trade + realtime-orderbook 2채널)가 ShadowFeed를 대체한다.
시세 커넥터의 REST·WS는 읽기 전용으로 유지한다. Wave 8 주문 창은 별도 `TossOrderClient`를 사용한다.

### 단계 4 — OpenBot(DeepSeek, 선택)

```
DEEPSEEK_API_KEY=
```

설정하면 `node scripts/openbot_runner.mjs` 가 아침 브리핑(05:30~07:30)을 LLM 요약과 함께
생성한다. 미설정/실패 시 카탈로그 기반 결정적 폴백 브리핑이 생성된다 (동작 보장).

### 검증

```powershell
# 키 추가 후: 라우트 헬스 프로브 (40개 전체)
node scripts/verify_routes.mjs --skip-live   # 스키마만
node scripts/verify_routes.mjs               # 라이브 프로브 포함
```

---

## 5. 전체 QA 검증 명령어 일람

### 5.1 Gate 4. Zero Unattended Auto-Trading Verification

```powershell
node --check scripts/verify_zero_order_surface.mjs
node scripts/verify_zero_order_surface.mjs
```

스캔 파일 수와 `위반 0건`, 종료 코드 `0`을 확인한다. 위반 시 첫 파일과 줄을 출력하고 `1`로 종료한다. 구조화된 리포트가 필요하면 `--json <report-path>`를 추가한다.

- 수집기·파서·엔진, `background.rs`, `openbot_runner.mjs`는 주석까지 검사한다. 수동 주문 타입·경로·커맨드는 허용 목록에 둔다.
- 조건 주문, 정정 경로, 실시간 주문 토픽, 무인 주문 함수는 활성 코드와 JSON 전역에서 검사한다. 기존 거부 검사와 공식 스펙 참조는 해당 표현이나 필드에서만 허용한다.
- `/api/orders`와 하위 경로의 계약은 `HTTP 403 {"ok":false,"error":"order_submission_disabled"}`다. 수동 제출·취소는 `/api/toss/manual-orders` 아래의 Wave 8 경로를 사용한다.
- `ManualOrderWindow.tsx`가 있으면 `useEffect`, `setInterval`, `setTimeout`이 없는지 확인한다. 화면에 "사람이 확인한 뒤에만 토스 OpenAPI로 전송됩니다. 자동 주문은 없습니다."가 표시되고, `user_confirmed: true`가 클릭 핸들러 안에 있는지 확인한다.

#### 수동 Toss 주문의 5개 검증 계층

테스트 자격 증명과 모의 Toss 응답으로 제출·취소 경로를 검증한다. 각 실패 사례에서 모의 서버가 주문 POST를 받지 않았는지 확인한다.

1. **사람 확인.** 확인 버튼을 눌러 `ManualOrderConfirmation`을 만든다. 불리언 `user_confirmed: true`, `confirmed_at_ms`, `client_order_id`를 검사한다. 확인 시각은 서버 기준 과거 30초부터 미래 5초까지 유효하다. 누락·만료 사례가 403인지 확인한다.
2. **DART 지뢰.** 해당 종목에 `C09-06` 또는 `C09-07`이 적용되면 BUY가 `409 mine_shield_buy_blocked`인지 확인한다. 지뢰 입력을 읽을 수 없으면 BUY는 503이다. 같은 종목의 SELL은 이 지뢰 검사를 통과한다.
3. **호가 단위와 수량.** KRX 호가 단위, 종목·수량·가격을 검증한다. 지정가 BUY의 매수 가능 금액과 SELL의 매도 가능 수량을 확인한다. 1억 원 이상은 별도 고액 확인을 받고, 30억 원 초과는 거부한다.
4. **하방 리스크.** `DownsideShieldPlan`에서 `max_loss_pct <= 3.0%`와 `risk_reward_ratio >= 1.80`을 확인한다. 기존 `HoldingPlaybook.stop_loss_ref` 또는 추천 손절 기준을 사용한다. 손절 기준 도달 또는 기준 누락에 대한 확인은 클릭마다 받는다. 확인으로 계획의 상한이나 하한을 우회할 수 없다.
5. **자격 증명.** `GET /api/toss/order-readiness`는 `TOSS_CLIENT_ID`, `TOSS_CLIENT_SECRET`, `TOSS_ACCOUNT_SEQ`를 확인한다. 계좌 번호는 양의 64비트 정수여야 한다. 누락 시 `toss_keys_missing`과 누락 변수 이름을 반환한다. 준비 조회는 Toss에 요청하지 않는다. 자격 증명 확인을 마친 뒤 Toss 사전 조회와 제출을 진행한다.

#### 토스 주문 요청 한도

| 버킷 | 대상 | 하드 한도 | 70% 소프트 한도, 최근 1초 |
| :--- | :--- | :--- | :--- |
| `Order` | 수동 제출·취소 | 10 TPS | 7회 |
| `OrderInfo` | 매수 가능 금액·매도 가능 수량 조회 | 6 TPS | 4회 |
| `OrderInfo`, 09:00 이상 09:10 미만 KST | 동일 조회 | 3 TPS | 2회 |

`Order`의 장초 한도는 10 TPS다. 주문과 시세 수집의 버킷을 독립적으로 검증한다. Toss가 429를 반환하면 `Retry-After`를 확인한다.

#### WebView2 CDP 감사

1. PowerShell에서 `$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"`를 설정하고 Tauri 실행 파일을 테스트 데이터로 기동한다. `http://127.0.0.1:9222/json/list`에서 앱 페이지의 CDP 대상에 연결한다.
2. CDP의 `Emulation.setDeviceMetricsOverride`로 `1480x920`과 `3462x1390`을 차례로 지정한다. 각 화면에서 추천 카드의 참고 가이드, 주문 창의 확인 버튼·고액 확인·하방 안내·고지 문구가 잘림 없이 보이는지 확인한다. 키 누락 시에는 준비 상태와 제출 비활성 상태를 확인한다.
3. 두 화면에서 각각 `Page.captureScreenshot`을 저장한다. 콘솔 오류와 `Network` 이벤트를 확인한다. 화면 진입·대기·카드 이동만으로 주문 POST가 발생하지 않아야 한다. 모의 환경에서 확인 버튼을 한 번 누르면 제출 요청 1건을 확인한다.

### 5.2 OpenBot 브리핑 브리지

```powershell
node --check scripts/openbot_runner.mjs
node scripts/openbot_runner.mjs --dry-run    # 임시 디렉터리 생성·검증 후 자동 정리
node scripts/openbot_runner.mjs --date 20261127 --output-dir data/openbot
```

원자적 쓰기(temp + fsync + rename)와 `payload_sha256` 재검증을 수행한다 (§4.2–4.3).

### 5.3 라이브 서버 E2E (서버 기동 후)

```powershell
# 서버 기동 (§3.2)
cargo run --release -p cockpit-app --bin cockpit-server

# 다른 터미널에서
node --check scripts/verify_e2e_cockpit.mjs
node scripts/verify_e2e_cockpit.mjs
```

기본 실행은 16단계다. 9단계에서 `POST /api/orders`가 403 `order_submission_disabled`를 반환하는지 확인한다. `--phase3` 옵션은 첫 10단계만 실행한다. 한 단계라도 실패하면 종료 코드는 `1`이다.

대상 서버를 바꿀 때:

```powershell
$env:COCKPIT_URL    = "http://127.0.0.1:8800"
$env:COCKPIT_WS_URL = "ws://127.0.0.1:8800/ws"
node scripts/verify_e2e_cockpit.mjs
```

### 5.4 라우트 헬스 (기존 하네스)

```powershell
node scripts/verify_routes.mjs --skip-live        # 오프라인: 스키마·스펙 일치
node scripts/verify_routes.mjs                    # + 라이브 프로브 (READY_NO_KEY 만)
node scripts/verify_routes.mjs --strict-100cells  # 100셀 커버 미달 시 실패
node scripts/audit_rea_evidence.mjs               # REA 캡처 증거 감사
```

### 5.5 Rust 단위/통합 테스트

```powershell
cargo test --workspace            # 전체 (중괄호 균형 테스트 블록 포함)
cargo test -p cockpit-core        # 100셀·dedup·게이트·DB
cargo test -p cockpit-collector   # 40 스펙 로드 + Zero Order Surface 부정 검증
cargo clippy --workspace -- -D warnings
cargo fmt --all -- --check
```

### 5.6 권장 QA 게이트 순서 (커밋 전 체크리스트)

```
1. node scripts/verify_zero_order_surface.mjs     # 무인 자동매매 위반 0건
2. cargo clippy --workspace -- -D warnings        # 린트
3. cargo test --workspace                         # 단위/통합
4. node scripts/verify_routes.mjs --skip-live     # 스키마
5. node scripts/openbot_runner.mjs --dry-run      # 브리핑 브리지
6. (서버 기동 후) node scripts/verify_e2e_cockpit.mjs   # E2E 16단계
```

---

## 6. 트러블슈팅

| 증상 | 원인/처치 |
| :--- | :--- |
| E2E 가 전 단계 `fetch failed` | 서버가 안 떠 있음. §3.2 로 기동하거나 `COCKPIT_URL` 확인 |
| 토스 API 403 `ip-not-allowed` | 허용 IP 미등록. §단계 3 참조 |
| 토스 API 401 `token-revoked` | 다른 곳에서 재발급해 토큰이 무효화됨. 단일 토큰 매니저 확인 |
| DART 관련 추천이 계속 멈춤 | 60초 Fail-Closed 게이트 동작 중. DART 키·네트워크 확인 |
| `cockpit:tick` 미수신 (E2E 2단계) | WS 경로 `/ws` 확인, 방화벽·프록시 확인 |
| `invalid_weight` 가 안 뜸 | weight 는 0.0/1.0/2.0 만 허용. 핀 UI·API 페이로드 확인 |
| 빌드 링크 실패 (Windows) | 실행 중인 exe 잠금. 서버 프로세스 종료 후 재빌드 |
| `data/openbot` 에 `.tmp` 잔여 | 비정상 종료. 잔여 `.tmp.<pid>` 파일은 안전하게 삭제 가능 |

---

## 7. 이 브랜치에서 추가된 QA 하네스 (Phase 3)

| 파일 | 역할 |
| :--- | :--- |
| `scripts/verify_zero_order_surface.mjs` | Wave 8 무인 자동매매 금지, 수동 주문 허용 목록, 레거시 403을 검사 |
| `scripts/openbot_runner.mjs` | OpenBot 원자적 JSON 브리지 (§4.2–4.3, dry-run 지원) |
| `scripts/verify_e2e_cockpit.mjs` | 라이브 서버 16단계 E2E 하네스 (WS dirty-diff 포함) |
| `docs/RUNBOOK_AND_QA.md` | 본 문서 |

모든 스크립트는 Node 22 내장 모듈만 사용하며 외부 의존성이 없다.
