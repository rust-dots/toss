-- =====================================================================
-- Radial Intelligence Trading Cockpit - SQLite WAL Schema v1.1 (READ-ONLY RECOMMENDATION COCKPIT)
-- 설계서 v2.0 §5.6 (6테이블) + connector_health
-- [소유자 확정 2026-11-27] 자동매매 및 앱 내 주문 실행은 일체 하지 않는다.
--   실제 주문은 사용자가 직접 수행하며, 앱은 추천 종목 제시(근거·참고 가격대·
--   보유/관심 종목 리스크 감시)까지만 한다. 따라서 v1.0의 shadow_orders /
--   rotate_state_machine(주문 실행 상태 머신)은 제거하고, 읽기 전용 추천
--   스키마(recommended_picks / user_watchlist_holdings)로 대체했다.
-- 단일 쓰기 액터: crates/cockpit-core (Rust) 단독 쓰기.
--   OpenBot(DeepSeek) 은 SQLite 에 직접 쓰지 않고 data/openbot/*.json
--   원자적 드롭(JSON 브리지)만 수행한다. (§5.6-2)
-- =====================================================================

PRAGMA journal_mode = WAL;          -- 단일 쓰기 + 다중 읽기 동시성
PRAGMA busy_timeout = 5000;         -- 장 시작 시간대 SQLITE_BUSY 방지 (§5.6-2)
PRAGMA synchronous  = NORMAL;       -- WAL 기준 권장값
PRAGMA foreign_keys = ON;

-- ---------------------------------------------------------------------
-- 1. raw_items : 수집 원본 아이템 (중복제거 SimHash/Jaccard 1차 원장)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS raw_items (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    site_id         TEXT    NOT NULL,                 -- connectors/*.spec.json 의 site_id
    category        TEXT    NOT NULL CHECK (category IN
                        ('C01','C02','C03','C04','C05','C06','C07','C08','C09','C10')),
    cell_id         TEXT    CHECK (cell_id IS NULL OR cell_id GLOB 'C[0-1][0-9]-[0-1][0-9]'),
    url             TEXT    NOT NULL,
    title           TEXT,
    content_hash    TEXT    NOT NULL,                 -- 64-bit SimHash hex
    jaccard_key     TEXT,                             -- 토큰 shingle 키(클러스터링 보조)
    etld1_domain    TEXT    NOT NULL,                 -- eTLD+1 정규화 도메인
    syndicator      TEXT,                             -- '[연합뉴스]'/'(뉴시스)' 등 전재 접두어
    published_at    TEXT,                             -- 원문 발행시각 RFC3339
    collected_at    TEXT    NOT NULL,                 -- 수집시각 RFC3339 (UTC)
    trust_weight    REAL    NOT NULL DEFAULT 0.5 CHECK (trust_weight BETWEEN 0 AND 1),
    polarity        REAL    NOT NULL DEFAULT 0.0 CHECK (polarity BETWEEN -1.0 AND 1.0),
    is_syn_reject   INTEGER NOT NULL DEFAULT 0,       -- 통신사 전재 클러스터 중복 차단 플래그
    cluster_id      TEXT                              -- SyndicationDedup 클러스터 식별자
);

CREATE INDEX IF NOT EXISTS idx_raw_items_window_ttl
    ON raw_items (category, collected_at DESC);
CREATE INDEX IF NOT EXISTS idx_raw_items_cell_ttl
    ON raw_items (cell_id, collected_at DESC);
CREATE INDEX IF NOT EXISTS idx_raw_items_dedup
    ON raw_items (content_hash);
CREATE INDEX IF NOT EXISTS idx_raw_items_cluster
    ON raw_items (cluster_id, collected_at);
CREATE INDEX IF NOT EXISTS idx_raw_items_site
    ON raw_items (site_id, collected_at DESC);

-- ---------------------------------------------------------------------
-- 2. cell_state : 100셀 히트맵 현재 상태 (attention_score / polarity / w_pin)
--    attention_score = clamp( (0.4*min(U/5,1) + 0.3*min(K/3,1)
--                              + 0.3*min(V5m/3,1)) * w_pin , 0, 1 )   (§3.1)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS cell_state (
    cell_id         TEXT    PRIMARY KEY CHECK (cell_id GLOB 'C[0-1][0-9]-[0-1][0-9]'),
    window_id       TEXT    NOT NULL CHECK (window_id IN
                        ('C01','C02','C03','C04','C05','C06','C07','C08','C09','C10')),
    row_idx         INTEGER NOT NULL CHECK (row_idx BETWEEN 0 AND 1),
    col_idx         INTEGER NOT NULL CHECK (col_idx BETWEEN 0 AND 4),
    attention_score REAL    NOT NULL DEFAULT 0.0 CHECK (attention_score BETWEEN 0 AND 1),
    polarity        REAL    NOT NULL DEFAULT 0.0 CHECK (polarity BETWEEN -1.0 AND 1.0),
    w_pin           REAL    NOT NULL DEFAULT 1.0 CHECK (w_pin IN (0.0, 1.0, 2.0)),
    u_independent   INTEGER NOT NULL DEFAULT 0,       -- 30분 롤링 TTL 독립 출처 수
    k_windows       INTEGER NOT NULL DEFAULT 0,       -- 15분 내 공명 대분류 수
    v5m_join        INTEGER NOT NULL DEFAULT 0,       -- 최근 5분 신규 합류 출처 수
    dirty           INTEGER NOT NULL DEFAULT 0,       -- 4Hz dirty-cell diff 전송 플래그 (§5.6-5)
    is_mine         INTEGER NOT NULL DEFAULT 0,       -- 지뢰/차단 셀 (C09-06, C09-07)
    focus_tickers   TEXT,                             -- 보유/관심 감시 종목 목록(JSON)
    updated_at      TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cell_state_dirty
    ON cell_state (dirty, updated_at);
CREATE INDEX IF NOT EXISTS idx_cell_state_window
    ON cell_state (window_id, attention_score DESC);

-- ---------------------------------------------------------------------
-- 3. openbot_briefings : OpenBot(DeepSeek) 새벽 리서치 브리핑
--    (JSON 브리지: data/openbot/briefing_YYYYMMDD.json 에서 Rust 코어가 흡수)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS openbot_briefings (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    briefing_date   TEXT    NOT NULL,                 -- YYYYMMDD (KST)
    json_path       TEXT    NOT NULL,                 -- data/openbot/briefing_YYYYMMDD.json
    ingested_at     TEXT    NOT NULL,                 -- Rust 코어 흡수 시각
    status          TEXT    NOT NULL CHECK (status IN
                        ('PENDING','PARSED','APPLIED','REJECTED','STALE')),
    candidate_tickers TEXT  NOT NULL,                 -- 후보 종목 배열(JSON)
    rejected_tickers TEXT,                            -- 지뢰 필터 탈락 종목(JSON)
    reject_reasons  TEXT,                             -- 유증/CB/적자/시총 미달 사유(JSON)
    payload_sha256  TEXT    NOT NULL                  -- 원본 JSON 무결성
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_openbot_briefings_payload
    ON openbot_briefings (payload_sha256);
CREATE INDEX IF NOT EXISTS idx_openbot_briefings_date
    ON openbot_briefings (briefing_date DESC, status);

-- ---------------------------------------------------------------------
-- 4. jev_decisions : Jev 판정 (BUY / SELL / HOLD / NEUTRAL / ROTATE / RISK_OFF)
--    [읽기 전용] Jev 판정은 '추천'이며 어떤 주문도 생성/전송하지 않는다.
--    가격 필드(limit/take/stop)는 사용자 참고 가이드일 뿐 주문 파라미터가 아니다.
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS jev_decisions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    ts              TEXT    NOT NULL,                 -- 판정 시각 RFC3339 (KST)
    phase           TEXT    NOT NULL CHECK (phase IN ('SHADOW','LIVE')),
    action          TEXT    NOT NULL CHECK (action IN
                        ('BUY','SELL','HOLD','NEUTRAL','ROTATE','RISK_OFF')),
    ticker          TEXT    CHECK (ticker IS NULL OR length(ticker) = 6),
    target_cell     TEXT    CHECK (target_cell IS NULL OR
                        target_cell GLOB 'C[0-1][0-9]-[0-1][0-9]'),
    trigger_cells   TEXT,                             -- 공명 트리거 셀 목록(JSON)
    confidence      REAL    CHECK (confidence IS NULL OR confidence BETWEEN 0 AND 1),
    reason_ko       TEXT,                             -- 한국어 근거 (사용자 표출용)
    entry_price_guide  REAL,                          -- 참고 진입가 가이드 (주문 파라미터 아님)
    take_profit_guide  REAL,                          -- 참고 목표가 가이드
    stop_loss_guide    REAL,                          -- 참고 손절가 가이드
    dart_fresh      INTEGER NOT NULL DEFAULT 1,       -- DART 60초 게이트 통과(1=신선)
    gate_ok         INTEGER NOT NULL DEFAULT 0,       -- 수렴 게이트(U,K) 통과
    scored_at       TEXT,                             -- 15:35 전진 채점 기록 시각
    scored_result   TEXT                              -- 전진 채점 결과(JSON)
);

CREATE INDEX IF NOT EXISTS idx_jev_decisions_ts
    ON jev_decisions (ts DESC);
CREATE INDEX IF NOT EXISTS idx_jev_decisions_ticker_day
    ON jev_decisions (ticker, ts DESC);
CREATE INDEX IF NOT EXISTS idx_jev_decisions_action_day
    ON jev_decisions (action, ts DESC);

-- ---------------------------------------------------------------------
-- 5. recommended_picks : 오늘의 추천 종목 (#1~#3) — 읽기 전용 추천 조종석 핵심 테이블
--    근거 셀(trace_cells), 참고 가격대 가이드, Jev 판정, 당일 전진 채점(Forward Scoring)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS recommended_picks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    pick_date       TEXT    NOT NULL,                 -- YYYYMMDD (KST, 당일 완결 단위)
    rank_no         INTEGER NOT NULL CHECK (rank_no BETWEEN 1 AND 3),  -- TODAY'S PICKS #1~#3
    ticker          TEXT    NOT NULL CHECK (length(ticker) = 6),
    name_ko         TEXT    NOT NULL,
    jev_action      TEXT    NOT NULL CHECK (jev_action IN
                        ('BUY','SELL','HOLD','NEUTRAL','ROTATE','RISK_OFF')),
    jev_id          INTEGER REFERENCES jev_decisions (id),  -- 판정 출처
    trace_cells     TEXT    NOT NULL,                 -- 근거 셀 목록(JSON, cell_id 배열)
    catalyst_summary_ko TEXT NOT NULL,               -- 한국어 근거 요약 (중앙 창 표출용)
    entry_price_guide  REAL,                          -- 참고 진입가 (사용자 직접 주문용 가이드)
    take_profit_guide  REAL,                          -- 참고 목표가
    stop_loss_guide    REAL,                          -- 참고 손절가
    confidence      REAL    CHECK (confidence IS NULL OR confidence BETWEEN 0 AND 1),
    dart_fresh      INTEGER NOT NULL DEFAULT 1,       -- 생성 시점 DART 60초 게이트 스냅샷
    gate_ok         INTEGER NOT NULL DEFAULT 0,       -- 수렴 게이트(U,K) 통과 스냅샷
    mine_cells_clear INTEGER NOT NULL DEFAULT 1,      -- 지뢰 셀(C09-06/C09-07) 무점등 확인
    status          TEXT    NOT NULL DEFAULT 'PROPOSED' CHECK (status IN
                        ('PROPOSED','ACTIVE','LOCKED','EXPIRED','SCORED')),
                        -- LOCKED: 15:10 신규 제안 잠금 이후, EXPIRED: 15:20 당일 완결
    forward_score   REAL    CHECK (forward_score IS NULL OR forward_score BETWEEN 0 AND 1),
    scored_at       TEXT,                             -- 15:35 전진 채점 시각
    scored_result   TEXT,                             -- 전진 채점 결과(JSON: 적중/미적중·수익률)
    created_at      TEXT    NOT NULL,
    updated_at      TEXT    NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_recommended_picks_day_rank
    ON recommended_picks (pick_date, rank_no);
CREATE INDEX IF NOT EXISTS idx_recommended_picks_day_status
    ON recommended_picks (pick_date, status);
CREATE INDEX IF NOT EXISTS idx_recommended_picks_ticker
    ON recommended_picks (ticker, pick_date DESC);

-- ---------------------------------------------------------------------
-- 6. user_watchlist_holdings : 사용자가 직접 수동 등록한 보유/관심 종목
--    (취약 위험 셀 감시 및 교체 추천 경보용 — 앱이 종목을 임의 등록하지 않는다)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS user_watchlist_holdings (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    ticker          TEXT    NOT NULL CHECK (length(ticker) = 6),
    name_ko         TEXT    NOT NULL,
    kind            TEXT    NOT NULL CHECK (kind IN ('HOLDING','WATCH')),
    quantity        INTEGER CHECK (quantity IS NULL OR quantity > 0),      -- 보유 수량(선택)
    avg_price       REAL    CHECK (avg_price IS NULL OR avg_price > 0),    -- 평단(선택)
    risk_cells      TEXT    NOT NULL,                 -- 감시 대상 취약 위험 셀(JSON, cell_id 배열)
    risk_cells_snapshot_date TEXT NOT NULL,           -- ticker_cell_map 기준일(스냅샷 추적)
    alert_level     TEXT    NOT NULL DEFAULT 'NONE' CHECK (alert_level IN
                        ('NONE','WATCH','WARN','ALERT')),  -- 위험 셀 점등 수준
    last_alert_at   TEXT,
    last_alert_cell TEXT,                             -- 마지막 경보 트리거 셀
    replace_hint_jev_id INTEGER REFERENCES jev_decisions (id),  -- 교체 추천 판정 참조
    active          INTEGER NOT NULL DEFAULT 1,
    notes           TEXT,                             -- 사용자 메모
    registered_at   TEXT    NOT NULL,                 -- 사용자 수동 등록 시각
    updated_at      TEXT    NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_watchlist_ticker_kind
    ON user_watchlist_holdings (ticker, kind);
CREATE INDEX IF NOT EXISTS idx_watchlist_active_alert
    ON user_watchlist_holdings (active, alert_level, updated_at DESC);

-- ---------------------------------------------------------------------
-- 7. cell_pins : 사용자 Pin(2.0x)/Mute(0.0x) 제어 (§4 ④)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS cell_pins (
    cell_id         TEXT    PRIMARY KEY CHECK (cell_id GLOB 'C[0-1][0-9]-[0-1][0-9]'),
    weight          REAL    NOT NULL CHECK (weight IN (0.0, 1.0, 2.0)),
    updated_at      TEXT    NOT NULL,
    updated_by      TEXT    NOT NULL DEFAULT 'user'   -- 'user' | 'engine'
);

-- ---------------------------------------------------------------------
-- 8. connector_health : 소스별 헬스 + Token Bucket + DART Fail-Closed 게이트
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS connector_health (
    site_id             TEXT    PRIMARY KEY,          -- connectors/*.spec.json site_id
    category            TEXT    CHECK (category IS NULL OR category IN
                            ('C01','C02','C03','C04','C05','C06','C07','C08','C09','C10')),
    last_success_at     TEXT,                         -- 마지막 정상 수신 시각
    last_failure_at     TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    circuit_state       TEXT    NOT NULL DEFAULT 'CLOSED' CHECK
                            (circuit_state IN ('CLOSED','OPEN','HALF_OPEN')),
    tokens_available    REAL    NOT NULL DEFAULT 1.0, -- Token Bucket 잔량(0~capacity)
    bucket_per_min      REAL    NOT NULL DEFAULT 1.0, -- spec token_bucket_per_min
    last_refill_at      TEXT,
    -- Open DART 60초 Fail-Closed 신선도 게이트 (§5.6-3):
    -- now - dart_last_ok_at > 60s 이면 신규 BUY 추천 생성 중단
    dart_last_ok_at     TEXT,
    dart_fail_closed    INTEGER NOT NULL DEFAULT 0,
    updated_at          TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_connector_health_circuit
    ON connector_health (circuit_state, updated_at);

-- ---------------------------------------------------------------------
-- 무결성 보조: cell_pins <-> cell_state 가중치 동기화 트리거
-- ---------------------------------------------------------------------
CREATE TRIGGER IF NOT EXISTS trg_cell_pins_sync
AFTER UPDATE ON cell_pins
BEGIN
    UPDATE cell_state
       SET w_pin = NEW.weight,
           dirty = 1,
           updated_at = NEW.updated_at
     WHERE cell_id = NEW.cell_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_cell_pins_insert_sync
AFTER INSERT ON cell_pins
BEGIN
    UPDATE cell_state
       SET w_pin = NEW.weight,
           dirty = 1,
           updated_at = NEW.updated_at
     WHERE cell_id = NEW.cell_id;
END;
