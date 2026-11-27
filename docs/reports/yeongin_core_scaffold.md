# [영인] Phase 1 선행 — Rust 코어 워크스페이스 스캐폴드 보고

- 브랜치: `kwonyoungin11/yeongin-rust-scaffold`
- 작업일: 2026-11-27
- 담당: 영인 (Rust 코어·수집기 엔진)

## 1. 결과 요약

`cargo test --workspace` **60/60 통과** (cockpit-core 37 + cockpit-collector 23),
`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
모두 통과. 외부 API 키 없이 오프라인 유닛 테스트로만 동작을 검증했다.

- 초기 스캐폴드 보고: 커밋 `8248337`
- 읽기 전용 경계 반영(`recommended_picks` 전환): 커밋 `259abfa`

## 2. 워크스페이스 구조

```
Cargo.toml                    # workspace: cockpit-core + cockpit-collector (edition 2021, resolver 2)
Cargo.lock                    # 커밋 (앱 워크스페이스)
crates/cockpit-core/
  Cargo.toml                  # serde, serde_json, thiserror, chrono, rusqlite(bundled), sha2, url
  src/lib.rs                  # 모듈 exports
  src/cell.rs                 # CellId (C01-01..C10-10) 파서/검증/flat-index, Row/Col 신규타입
  src/heatmap.rs              # 100셀 Heatmap, attention_score, CellColor, PinWeight
  src/dedup.rs                # SyndicationDedup: eTLD+1, 통신사 전재 제거, SimHash/Jaccard, 30분 TTL
  src/gate.rs                 # FreshnessGate(Open DART 60초 fail-closed) + LexiconFilter(한국어 부정 렉시콘)
  src/db.rs                   # Db: SQLite WAL 단일 쓰기, 6테이블(raw_items, cell_state, openbot_briefings,
                              #     jev_decisions, recommended_picks, cell_pins) 초기화 + CRUD
crates/cockpit-collector/
  Cargo.toml                  # + tokio, reqwest(rustls)
  src/lib.rs
  src/spec.rs                 # connectors/*.spec.json 경로 기반 로더/검증 (route_schema.json 계약)
  src/rate_limit.rs           # 소스별 Token Bucket (token_bucket_per_min)
  src/fetcher.rs              # RawItem 정규화(sha256 id), CSV/JSON/RSS/Atom 파서, 비동기 fetcher
docs/reports/yeongin_core_scaffold.md  # 본 보고서
```

## 3. 구현 모듈 상세

### cockpit-core

- **`cell.rs`** — `CellId` 신규 타입: `C01-01`~`C10-10` 파싱/표시/flat index 변환,
  `CellId::all()`로 100셀 보장. 잘못된 입력(`C00-01`, `C11-01`, `C03-00` 등) 전부 거부.
- **`heatmap.rs`** — attention 공식
  `clamp((0.4*min(U/5,1) + 0.3*min(K/3,1) + 0.3*min(V5m/3,1)) * w_pin, 0, 1)` 구현.
  색상 분류: `polarity >= +0.25` → Emerald, `<= -0.25` → Crimson,
  그 외 `score >= 0.30` → Amber, 미만 → DarkGlass. Pin 가중치 `0.0/1.0/2.0`
  (설정 시 [0,2] 클램프, mute 시 점수 0).
- **`dedup.rs`** — `SyndicationDedup`:
  - eTLD+1 정규화 (scheme/userinfo/port/path 제거, `www.` 제거, 다중부분 접미사
    `co.kr`, `co.uk`, `com.au` 등 처리)
  - 한국 통신사 전재 접두어 제거: `[연합뉴스]`, `(뉴시스)`, `[이데일리]`, `[뉴스1]`,
    `[단독]`, `[속보]` 등 반복 제거. 실제 헤드라인 태그(`[오늘의 배당]`)는 보존
  - 64-bit 토큰 SimHash(토큰별 FNV-1a 64) + 워드-바이그램 Jaccard `>= 0.75` 클러스터링
  - 30분 롤링 TTL 기준 클러스터별 독립 출처 수 `U` = 서로 다른 eTLD+1 도메인 수
  - 통신사 전재 3개 포털 + 동일 도메인 중복 → U 정확히 집계하는 테스트 통과
- **`gate.rs`** — `FreshnessGate`: `last_dart_ok_age_sec > 60`이면 신규 BUY 차단
  (경계 60초 이내는 허용, 기록 없음/시계 역행도 차단 = fail-closed).
  `LexiconFilter`: 지뢰 키워드(`유상증자`, `CB`, `관리종목`…)와 부정 마커
  (`부인`, `사실무근`, `계획이 없`…) 동시 출현 시 오탐 방지 차단.
  `"유상증자 루머 부인"` → 차단, `"제3자배정 유상증자 결정"` → 통과.
- **`db.rs`** — `Db::open` / `open_in_memory`: `journal_mode=WAL`,
  `busy_timeout=5000`, `synchronous=NORMAL`. 6테이블 생성
  (`raw_items`, `cell_state`, `openbot_briefings`, `jev_decisions`,
  `recommended_picks`, `cell_pins`) + 100셀 시드. RawItem/cell_state/cell_pin
  upsert·조회, 추천 종목 적재·날짜별 랭킹 조회, Jev/Briefing 적재.
  파일 DB에서 `PRAGMA journal_mode`가 실제로 `wal` 반환하는 것을 테스트로 확인.

### cockpit-collector

- **`spec.rs`** — `SpecLoader`: `<dir>/*.spec.json`을 **경로 기반**으로 스캔
  (다른 워커가 추가하는 커넥터를 코드 수정 없이 런타임에 흡수).
  `route_schema.json`의 필수 필드/enum(`rest_json`, `rss`, `csv`, `T0_OFFICIAL_REST`
  등 SCREAMING_SNAKE_CASE)/`default_cells` 패턴(`C01-01`~`C10-10`) 검증.
  잘못된 스펙은 파일 경로와 이유를 담아 `SpecError`로 거부.
- **`rate_limit.rs`** — `TokenBucket` + `RateLimiter`: 소스별 버킷,
  `token_bucket_per_min` → capacity=버스트 1분분, 초당 비례 리필.
  버스트 소진 시 `Throttled(재시도 대기시간)` 반환. 시계 역행 안전.
- **`fetcher.rs`** — `Fetcher`(reqwest + rustls, 30초 타임아웃, UA 명시):
  - CSV(FRED `fredgraph.csv`) → `SeriesPoint` 파싱 + 최신 관측치 synthetic entry
  - JSON(SSE SCFI `currentIndex`, openFDA, ClinicalTrials 골격) → `items_path`
    점 경로 탐색 + extractor 필드 매핑 (link 필수)
  - RSS/Atom 경량 파서(외부 XML 크레이트 없이 CDATA/엔티티/`rel="alternate"` 처리)
  - `RawItemBuilder`: `id = sha256(site_id|domain|title|url|published)[..16]`,
    도메인은 cockpit-core의 eTLD+1 정규화 재사용
  - 네트워크 테스트는 `.invalid` 호스트 등 오프라인 안전 케이스만 사용

## 4. 검증 결과 (실제 출력 요약)

```
$ cargo test --workspace
test result: ok. 23 passed; 0 failed; 0 ignored; 0 measured (cockpit-collector)
test result: ok. 37 passed; 0 failed; 0 ignored; 0 measured (cockpit-core)

$ cargo fmt --all -- --check          # 통과
$ cargo clippy --workspace --all-targets -- -D warnings   # 통과 (warning 0)
```

오프라인 확인: 테스트 전부 로컬 순수 함수 + 임시 파일/in-memory SQLite만 사용.
외부 API 키 불필요.

## 5. 독점 파일 경계 준수

수정한 파일은 임무 규정의 독점 목록(`Cargo.toml`, `crates/cockpit-core/**`,
`crates/cockpit-collector/**`, `docs/reports/yeongin_core_scaffold.md`)뿐이다.
`connectors/`, `config/`, `scripts/`, `specs/` 등 타 워커 영역은 건드리지 않았고,
커넥터는 경로 기반 로더로 런타임 흡수하도록만 설계했다.

## 6. 읽기 전용 트레이딩 경계 (소유자 지침 2026-11-27 반영)

소유자 확정 원칙에 따라 **앱 내 주문 실행은 일체 없다**. 코어는 읽기 전용
수집·중복제거·게이트·추천 스코어링만 담당하며, 실제 주문은 사용자가 직접 한다.

- 초기 스캐폴드의 `shadow_orders`(가주문) 테이블과 `ShadowOrder` 구조체,
  삽입/상태 갱신 메서드를 **삭제**했다 (커밋 `259abfa`).
- 같은 자리에 **`recommended_picks`** 테이블을 새로 두었다: 추천 종목·판정
  (`verdict`: BUY/WATCH/HOLD/AVOID — 조언일 뿐 주문이 아님)·근거 셀
  (`evidence_cells`)·참고가격 가이드(`reference_price_low/high`)·전진 채점
  이력(`score_history_json`)을 기록하고 날짜별 랭킹 조회를 제공한다.
- `jev_decisions` 역시 조언 판정 기록이지 발주가 아니다.
- `crates` 전체에서 `shadow_order`, `oco`, 주문 실행 관련 식별자가 남아
  있지 않음을 grep으로 확인했다. collector의 `Protocol::ShadowLocal`은
  `route_schema.json`의 공식 프로토콜 enum(로컬 읽기 전용 피드)이므로 유지했다.

## 7. 남은 것 (다음 단계 제안)

- `connectors/*.spec.json` 실제 명세 파일들이 타 워커 커밋 후 로더 통과하는지 통합 확인
- cockpit-core의 `Heatmap` ↔ `db.cell_state` 동기화 서비스 레이어 (Phase 1 후속)
- OpenBot 브리지(JSON 파일 감시 → `openbot_briefings` 적재)는 코어에 테이블만 준비됨
