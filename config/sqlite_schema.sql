-- =====================================================================
-- Radial Intelligence Trading Cockpit - SQLite WAL Schema v1.0
-- 설계서 v2.0 §5.6 (6테이블) + connector_health / rotate_state_machine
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
    focus_tickers   TEXT,                             -- set_focus_holding 경계 감시 종목 목록(JSON)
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
    limit_price     REAL,                             -- 지정가
    take_profit     REAL,                             -- 목표가
    stop_loss       REAL,                             -- 손절가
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
-- 5. shadow_orders : Phase 1 Shadow 주문 시뮬레이션 (토스 공식 모의투자 불가 대응)
--    멱등 키 idempotency_key = clientOrderId 규약 (토스 422 idempotency-key-conflict)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS shadow_orders (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    idempotency_key     TEXT    NOT NULL,
    ts                  TEXT    NOT NULL,
    phase               TEXT    NOT NULL CHECK (phase IN ('SHADOW','LIVE')),
    ticker              TEXT    NOT NULL CHECK (length(ticker) = 6),
    side                TEXT    NOT NULL CHECK (side IN ('BUY','SELL')),
    order_kind          TEXT    NOT NULL DEFAULT 'LIMIT' CHECK (order_kind IN
                            ('LIMIT','MARKET')),
    limit_price         REAL    NOT NULL,
    quantity            INTEGER NOT NULL CHECK (quantity > 0),
    oco_take_profit     REAL,                     -- OCO 상단(익절)
    oco_stop_loss       REAL,                     -- OCO 하단(손절)
    status              TEXT    NOT NULL DEFAULT 'PLACED' CHECK (status IN
                            ('PLACED','PARTIAL','FILLED','CANCELLED','REJECTED',
                             'ROTATE_STEP1','ROTATE_STEP2','ROTATE_STEP3','ROLLBACK')),
    filled_quantity     INTEGER NOT NULL DEFAULT 0,
    filled_price_avg    REAL,
    source_jev_id       INTEGER REFERENCES jev_decisions (id),
    user_approved       INTEGER NOT NULL DEFAULT 0, -- 1 = 사용자 승인 주문(설계서 비자동매매 원칙)
    created_at          TEXT    NOT NULL,
    updated_at          TEXT    NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_shadow_orders_idem
    ON shadow_orders (idempotency_key);
CREATE INDEX IF NOT EXISTS idx_shadow_orders_status
    ON shadow_orders (status, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_shadow_orders_ticker_day
    ON shadow_orders (ticker, created_at DESC);

-- ---------------------------------------------------------------------
-- 6. cell_pins : 사용자 Pin(2.0x)/Mute(0.0x) 제어 (§4 ④)
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS cell_pins (
    cell_id         TEXT    PRIMARY KEY CHECK (cell_id GLOB 'C[0-1][0-9]-[0-1][0-9]'),
    weight          REAL    NOT NULL CHECK (weight IN (0.0, 1.0, 2.0)),
    updated_at      TEXT    NOT NULL,
    updated_by      TEXT    NOT NULL DEFAULT 'user'   -- 'user' | 'engine'
);

-- ---------------------------------------------------------------------
-- 7. connector_health : 소스별 헬스 + Token Bucket + DART Fail-Closed 게이트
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
    -- now - dart_last_ok_at > 60s 이면 신규 BUY 지정 중단
    dart_last_ok_at     TEXT,
    dart_fail_closed    INTEGER NOT NULL DEFAULT 0,
    updated_at          TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_connector_health_circuit
    ON connector_health (circuit_state, updated_at);

-- ---------------------------------------------------------------------
-- 8. rotate_state_machine : 1-CLICK ROTATE 영속 상태 머신 (§5.6-4)
--    OCO취소 -> 매도체결WS확인 -> 신규매수 -> OCO재등록, 부분체결 복구 지원
-- ---------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS rotate_state_machine (
    rotate_id           TEXT    PRIMARY KEY,          -- 멱등 rotate 식별자 (UUID)
    from_ticker         TEXT    NOT NULL CHECK (length(from_ticker) = 6),
    to_ticker           TEXT    NOT NULL CHECK (length(to_ticker) = 6),
    from_quantity       INTEGER NOT NULL CHECK (from_quantity > 0),
    state               TEXT    NOT NULL CHECK (state IN
                            ('INIT','OCO_CANCELLED','SELL_PLACED','SELL_FILLED',
                             'BUY_PLACED','BUY_PARTIAL','BUY_FILLED','OCO_REREGISTERED',
                             'COMPLETED','ROLLING_BACK','FAILED')),
    step                INTEGER NOT NULL DEFAULT 0 CHECK (step BETWEEN 0 AND 4),
    sell_order_key      TEXT,                         -- shadow_orders.idempotency_key 참조
    buy_order_key       TEXT,
    sell_filled_qty     INTEGER NOT NULL DEFAULT 0,
    buy_filled_qty      INTEGER NOT NULL DEFAULT 0,
    started_at          TEXT    NOT NULL,
    updated_at          TEXT    NOT NULL,
    deadline_at         TEXT,                         -- 15:20 EOD 강제 롤백 시한
    last_event_ref      TEXT,                         -- 토스 WS event 원문 참조(재동기화용)
    error_detail        TEXT
);

CREATE INDEX IF NOT EXISTS idx_rotate_state
    ON rotate_state_machine (state, updated_at);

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
