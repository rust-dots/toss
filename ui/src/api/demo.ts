/**
 * 백엔드 미연결 시 사용하는 내장 데모 시나리오 (읽기 전용).
 * 실제 데이터가 아니며, UI 레이아웃·상호작용 검증용으로만 쓴다.
 */

import type { ShadowScenario } from "../data/cells";
import { CELL_CATALOG, WINDOWS } from "../data/cells";
import type {
  CellView,
  ConnectorHealthResponse,
  ConnectorsSummary,
  EvidenceHeadline,
  HoldingPlaybook,
  HourlySituationResponse,
  HourlySituationSnapshot,
  MarketRegime,
  PicksResponse,
  PromisingSectorDeskReport,
  SectorStockDeskItem,
  ScorecardResponse,
  SnapshotResponse,
  TickMessage,
  TraceResponse,
  WatchlistResponse,
} from "../api/types";

const DEMO_CONNECTOR_SUMMARY: ConnectorsSummary = {
  total: 38, ok: 24, degraded: 7, waiting_key: 7, error_count: 7,
};

function demoSectorStock(ticker: string, name: string, sector: string, entry: number, tick: number, prime: boolean): SectorStockDeskItem {
  const stop = entry - 10 * tick;
  const target = entry + 22 * tick;
  const budget = (amount: number) => {
    const shares = Math.floor(amount / entry);
    return {
      budget_krw: amount, max_shares: shares, invested_krw: shares * entry,
      max_loss_krw: shares * (entry - stop), expected_target_profit_krw: shares * (target - entry),
      budget_loss_pct: shares * (entry - stop) / amount * 100,
    };
  };
  return {
    ticker, name_ko: name, kind: "EQUITY", is_etf: false, is_held: ticker === "005930",
    primary_sector_window: sector, membership: "PRIMARY", is_primary_member: true,
    highlight_tier: prime ? "PRIME_VALUE_VOLUME" : "SECTOR_LEADER",
    last_price: entry + tick, change_pct: 1.4, volume: 240_000, avg_volume_20d: 100_000,
    volume_ratio_20d: 2.4, sma_20: entry * 1.024, sma20_gap_pct: -2.2,
    fifty_two_week_high: Math.round(entry * 1.35), fifty_two_week_low: Math.round(entry * 0.66),
    fifty_two_week_discount_pct: 25.8, swing_low_20d: stop, swing_low_60d: stop - 3 * tick,
    range_pos_20d: 0.35, atr_14_pct: 0.02, volume_score: 0.8, undervaluation_score: 0.7,
    value_volume_score: 0.75, bullish_heat: 0.58, lit_bullish_cells: [`${sector}-01`],
    alerting_risk_cells: [], mine_block_reason_ko: null, highlight_reason_ko: "데모 거래량과 가격 위치",
    downside_shield: {
      safe_entry_price_krw: entry, support_price_krw: stop, stop_loss_price_krw: stop,
      target_price_krw: target, secondary_target_price_krw: entry + 32 * tick,
      max_loss_per_share_krw: entry - stop, reward_per_share_krw: target - entry,
      max_loss_pct: (entry - stop) / entry * 100, upside_pct: (target - entry) / entry * 100,
      secondary_upside_pct: 32 * tick / entry * 100, risk_reward_ratio: 2.2, tick_size_krw: tick,
      is_etf: false, is_chase_capped: false, entry_blocked: false,
      suggested_qty_for_100k_risk: Math.floor(100_000 / (entry - stop)),
      sample_100k: budget(100_000), sample_500k: budget(500_000), sample_1m: budget(1_000_000),
      shield_strategy_ko: "데모 지지선과 목표가로 계산한 손절 시나리오",
    },
  };
}

const demoSectorStocks = [
  demoSectorStock("005930", "삼성전자", "C03", 71_500, 100, true),
  demoSectorStock("000660", "SK하이닉스", "C03", 192_000, 100, false),
  demoSectorStock("267260", "HD현대일렉트릭", "C04", 246_000, 500, false),
  demoSectorStock("005380", "현대차", "C05", 224_000, 500, false),
  demoSectorStock("105560", "KB금융", "C08", 81_000, 100, false),
];

export function demoSectorDesk(sector = "C03"): PromisingSectorDeskReport {
  const top = "C03";
  const ranked = WINDOWS.filter((window) => window.windowId !== "C10")
    .sort((a, b) => Number(b.windowId === top) - Number(a.windowId === top));
  return {
    generated_at: new Date().toISOString(), kst_phase: "ACTIVE", regime: "NEUTRAL",
    dart_fresh: false, entry_allowed: false, entry_block_reason_ko: "데모 시세 · 참고용",
    top_sector_id: top, active_sector_id: sector,
    sectors: ranked.map(({ windowId, titleKo }, i) => {
      const stocks = demoSectorStocks.filter((stock) => stock.primary_sector_window === windowId);
      return {
        sector_id: windowId, sector_name_ko: titleKo, rank: i + 1, prospect_score: 86 - i * 8,
        is_top_sector: windowId === top, is_active_sector: stocks.length > 0,
        heat_component: (86 - i * 8) / 100, source_u_component: 0, shift_1h_component: 0,
        value_volume_component: 0, risk_penalty_multiplier: 1, independent_sources_u: 0,
        delta_score_1h: 0, bias_1h: "MIXED", lit_bullish_cells: [], alerting_risk_cells: [],
        prime_value_volume_count: stocks.filter((stock) => stock.highlight_tier === "PRIME_VALUE_VOLUME").length,
        primary_constituent_count: stocks.length, catalyst_linked_count: 0, constituent_count: stocks.length,
        thesis_ko: windowId === top ? "반도체 수요 강세와 거래량 확대 · 데모 데이터" : "섹터 비교용 데모 데이터",
      };
    }),
    active_sector_stocks: demoSectorStocks.filter((stock) => stock.primary_sector_window === sector),
    prime_value_volume_picks: demoSectorStocks.filter((stock) => stock.highlight_tier === "PRIME_VALUE_VOLUME"),
    sell_desk_alerts: [{
      ticker: "005930", name_ko: "삼성전자", action: "DEFEND_WATCH", urgency: "HIGH",
      pnl_pct: -1.4, stop_loss_ref: 70_500, take_profit_1_ref: 73_700, alert_level: "WARN",
      reason_ko: "보유 종목 손절 참고가 검토 · 데모",
    }],
    read_only_notice_ko: "데모 데이터 · 읽기 전용 참고 정보",
  };
}

/** 시나리오별 활성 셀 프로파일. */
const SCENARIO_ACTIVE: Record<ShadowScenario, Record<string, { u: number; k: number; v5m: number; polarity: number }>> = {
  hourly_regime_shift: {
    "C03-02": { u: 3, k: 2, v5m: 2, polarity: 0.55 },
    "C10-06": { u: 3, k: 2, v5m: 2, polarity: 0.5 },
    "C01-08": { u: 2, k: 1, v5m: 1, polarity: -0.35 },
  },
  macro_shock: {
    "C01-08": { u: 4, k: 3, v5m: 3, polarity: -0.75 },
    "C01-03": { u: 3, k: 2, v5m: 2, polarity: -0.6 },
    "C02-08": { u: 2, k: 1, v5m: 1, polarity: -0.5 },
    "C04-09": { u: 2, k: 1, v5m: 1, polarity: 0.5 },
  },
  normal: {
    "C03-02": { u: 3, k: 2, v5m: 2, polarity: 0.6 },
    "C09-02": { u: 2, k: 2, v5m: 1, polarity: 0.5 },
    "C10-06": { u: 4, k: 3, v5m: 3, polarity: 0.7 },
    "C02-04": { u: 2, k: 1, v5m: 1, polarity: -0.5 },
    "C01-08": { u: 1, k: 1, v5m: 0, polarity: -0.4 },
  },
  semiconductor_surge: {
    "C03-01": { u: 5, k: 4, v5m: 4, polarity: 0.8 },
    "C03-02": { u: 4, k: 3, v5m: 3, polarity: 0.75 },
    "C03-04": { u: 3, k: 3, v5m: 2, polarity: 0.7 },
    "C09-02": { u: 3, k: 3, v5m: 2, polarity: 0.6 },
    "C10-06": { u: 4, k: 2, v5m: 3, polarity: 0.65 },
    "C10-07": { u: 3, k: 2, v5m: 2, polarity: 0.5 },
  },
  geopolitical_risk_off: {
    "C02-01": { u: 4, k: 3, v5m: 3, polarity: -0.7 },
    "C02-04": { u: 3, k: 2, v5m: 2, polarity: -0.6 },
    "C02-08": { u: 3, k: 2, v5m: 2, polarity: -0.65 },
    "C01-08": { u: 3, k: 2, v5m: 2, polarity: -0.6 },
    "C04-09": { u: 2, k: 1, v5m: 1, polarity: 0.4 },
  },
  mine_dilution_alert: {
    "C09-06": { u: 2, k: 2, v5m: 2, polarity: -0.9 },
    "C09-08": { u: 2, k: 1, v5m: 1, polarity: -0.5 },
  },
  eod_score: {
    "C10-10": { u: 2, k: 1, v5m: 1, polarity: -0.4 },
  },
};

function seededRandom(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 0x100000000;
  };
}

function attention(u: number, k: number, v5m: number, wPin: number): number {
  return Math.max(
    0,
    Math.min(1, (0.4 * Math.min(u / 5, 1) + 0.3 * Math.min(k / 3, 1) + 0.3 * Math.min(v5m / 3, 1)) * wPin),
  );
}

function buildCells(scenario: ShadowScenario, pins: Map<string, number>): CellView[] {
  const activeMap = SCENARIO_ACTIVE[scenario] ?? {};
  const rnd = seededRandom(20261127);
  return CELL_CATALOG.map((c) => {
    const act = activeMap[c.cellId];
    const wPin = pins.get(c.cellId) ?? 1.0;
    if (!act) {
      return {
        cell_id: c.cellId,
        u: 0, k: 0, v5m: 0,
        polarity: c.polarityHint * 0.2,
        attention_score: attention(0, 0, 0, wPin),
        w_pin: wPin,
        active: false,
      };
    }
    const u = act.u + (rnd() < 0.2 ? 1 : 0);
    return {
      cell_id: c.cellId,
      u, k: act.k, v5m: act.v5m,
      polarity: act.polarity,
      attention_score: attention(u, act.k, act.v5m, wPin),
      w_pin: wPin,
      active: true,
    };
  });
}

function demoPicks(scenario: ShadowScenario): PicksResponse["picks"] {
  const common = {
    ref_entry: null as number | null,
    ref_target: null,
    ref_stop: null,
    score: 0.8,
  };
  switch (scenario) {
    case "semiconductor_surge":
      return [
        { rank: 1, ticker: "005930", name_ko: "삼성전자", jev_verdict: "BUY", cause_cells: ["C03-01", "C03-02", "C10-06"], risk_cells: ["C02-03"], ref_entry: 71500, ref_target: 78000, ref_stop: 68200, score: 0.92 },
        { rank: 2, ticker: "000660", name_ko: "SK하이닉스", jev_verdict: "BUY", cause_cells: ["C03-02", "C10-07"], risk_cells: ["C01-03"], ref_entry: 198500, ref_target: 216000, ref_stop: 189000, score: 0.87 },
        { rank: 3, ticker: "373220", name_ko: "LG에너지솔루션", jev_verdict: "HOLD", cause_cells: ["C03-04"], risk_cells: ["C02-08"], ref_entry: 396000, ref_target: 428000, ref_stop: 372000, score: 0.71 },
      ];
    case "geopolitical_risk_off":
      return [
        { rank: 1, ticker: "000150", name_ko: "제일기획", jev_verdict: "RISK_OFF", cause_cells: ["C02-01"], risk_cells: ["C02-01", "C01-08"], ...common },
        { rank: 2, ticker: "051910", name_ko: "LG화학", jev_verdict: "HOLD", cause_cells: ["C02-08"], risk_cells: ["C02-08"], ...common, score: 0.62 },
        { rank: 3, ticker: "105560", name_ko: "KB금융", jev_verdict: "HOLD", cause_cells: ["C08-04"], risk_cells: ["C08-07"], ...common, score: 0.58 },
      ];
    case "mine_dilution_alert":
      return [
        { rank: 1, ticker: "012510", name_ko: "덕산테코피아", jev_verdict: "RISK_OFF", cause_cells: ["C09-06"], risk_cells: ["C09-06", "C09-08"], ...common, score: 0.4 },
        { rank: 2, ticker: "005930", name_ko: "삼성전자", jev_verdict: "HOLD", cause_cells: ["C03-01"], risk_cells: ["C09-06"], ...common, score: 0.6 },
        { rank: 3, ticker: "105560", name_ko: "KB금융", jev_verdict: "HOLD", cause_cells: ["C08-04"], risk_cells: [], ...common, score: 0.55 },
      ];
    case "eod_score":
      return [
        { rank: 1, ticker: "005930", name_ko: "삼성전자", jev_verdict: "ROTATE", cause_cells: ["C10-07"], risk_cells: ["C10-10"], ref_entry: 71500, ref_target: 78000, ref_stop: 68200, score: 0.66 },
        { rank: 2, ticker: "000660", name_ko: "SK하이닉스", jev_verdict: "HOLD", cause_cells: ["C03-02"], risk_cells: [], ...common },
        { rank: 3, ticker: "042700", name_ko: "HD현대일렉트릭", jev_verdict: "HOLD", cause_cells: ["C04-01"], risk_cells: [], ...common, score: 0.61 },
      ];
    default:
      return [
        { rank: 1, ticker: "042700", name_ko: "HD현대일렉트릭", jev_verdict: "BUY", cause_cells: ["C04-01", "C10-06"], risk_cells: ["C02-04"], ref_entry: 214000, ref_target: 236000, ref_stop: 203000, score: 0.83 },
        { rank: 2, ticker: "005930", name_ko: "삼성전자", jev_verdict: "ROTATE", cause_cells: ["C03-02", "C09-02"], risk_cells: ["C01-03"], ref_entry: 71500, ref_target: 78000, ref_stop: 68200, score: 0.78 },
        { rank: 3, ticker: "068270", name_ko: "셀트리온", jev_verdict: "HOLD", cause_cells: ["C07-05"], risk_cells: ["C09-08"], ref_entry: 178000, ref_target: 192000, ref_stop: 169000, score: 0.7 },
      ];
  }
}

function demoTrace(scenario: ShadowScenario, ticker: string): TraceResponse {
  const picks = demoPicks(scenario);
  const pick = picks.find((p) => p.ticker === ticker) ?? picks[0];
  return {
    ok: true,
    ticker: pick.ticker,
    name_ko: pick.name_ko,
    cause_cells: pick.cause_cells,
    risk_cells: pick.risk_cells,
    flows: pick.cause_cells.map((fromCell) => ({
      from_cell: fromCell,
      weight: 3 + (fromCell.charCodeAt(fromCell.length - 1) % 3),
      speed_ms: 400 + (fromCell.charCodeAt(fromCell.length - 2) % 5) * 80,
      polarity: 0.5,
    })),
  };
}

function demoConnectors(): ConnectorHealthResponse {
  const defs: Array<[string, string, string, string, string, boolean]> = [
    ["c01_fred_api", "C01", "api.stlouisfed.org", "rest_json", "T0_OFFICIAL_REST", true],
    ["c01_fred_csv", "C01", "fred.stlouisfed.org", "csv", "T1_OFFICIAL_FEED", true],
    ["c01_investing_kr_rss", "C01", "kr.investing.com", "rss", "T1_OFFICIAL_FEED", true],
    ["c01_koreaexim_fx", "C01", "oapi.koreaexim.go.kr", "rest_json", "T0_OFFICIAL_REST", false],
    ["c01_upbit_ws", "C01", "api.upbit.com", "ws_json", "T0_OFFICIAL_WS", true],
    ["c01_yahoo_macro", "C01", "query1.finance.yahoo.com", "rest_json", "T2_REA_PUBLIC_XHR", true],
    ["c02_aljazeera_rss", "C02", "www.aljazeera.com", "rss", "T1_OFFICIAL_FEED", true],
    ["c02_bbc_world_rss", "C02", "feeds.bbci.co.uk", "rss", "T1_OFFICIAL_FEED", true],
    ["c02_gdelt_v2_bulk", "C02", "data.gdeltproject.org", "csv", "T1_OFFICIAL_FEED", true],
    ["c02_google_news_geo_rss", "C02", "news.google.com", "rss", "T3_FALLBACK", true],
    ["c02_korea_gov_press", "C02", "www.korea.kr", "html_xhr", "T2_REA_PUBLIC_XHR", true],
    ["c02_naver_news_gov", "C02", "openapi.naver.com", "rest_json", "T0_OFFICIAL_REST", false],
    ["c02_ustr_rss", "C02", "ustr.gov", "rss", "T1_OFFICIAL_FEED", true],
    ["c02_whitehouse_rss", "C02", "www.whitehouse.gov", "rss", "T1_OFFICIAL_FEED", true],
    ["c03_sec_edgar", "C03", "data.sec.gov", "rest_json", "T0_OFFICIAL_REST", true],
    ["c03_trendforce", "C03", "www.trendforce.com", "html_table", "T2_REA_PUBLIC_XHR", false],
    ["c03_yahoo_semi", "C03", "query1.finance.yahoo.com", "rest_json", "T2_REA_PUBLIC_XHR", true],
    ["c04_eia_api", "C04", "api.eia.gov", "rest_json", "T0_OFFICIAL_REST", false],
    ["c04_yahoo_commodities", "C04", "query1.finance.yahoo.com", "rest_json", "T2_REA_PUBLIC_XHR", true],
    ["c05_customs_10d", "C05", "apis.data.go.kr", "rest_xml", "T0_OFFICIAL_REST", false],
    ["c05_customs_hs_monthly", "C05", "apis.data.go.kr", "rest_xml", "T0_OFFICIAL_REST", false],
    ["c05_sse_scfi", "C05", "en.sse.net.cn", "rest_json", "T2_REA_PUBLIC_XHR", true],
    ["c06_battery_materials", "C06", "apis.data.go.kr", "rest_xml", "T3_FALLBACK", false],
    ["c07_clinicaltrials_v2", "C07", "clinicaltrials.gov", "rest_json", "T0_OFFICIAL_REST", true],
    ["c07_openfda", "C07", "api.fda.gov", "rest_json", "T0_OFFICIAL_REST", true],
    ["c08_fsc_stock_price", "C08", "api.odcloud.kr", "rest_json", "T0_OFFICIAL_REST", false],
    ["c08_kr_policy_press", "C08", "fsc.go.kr", "html_table", "T2_REA_PUBLIC_XHR", true],
    ["c08_opendart_financials", "C08", "opendart.fss.or.kr", "rest_json", "T0_OFFICIAL_REST", false],
    ["c09_edaily_rss", "C09", "rss.edaily.co.kr", "rss", "T1_OFFICIAL_FEED", true],
    ["c09_einfomax_rss", "C09", "news.einfomax.co.kr", "rss", "T1_OFFICIAL_FEED", true],
    ["c09_hankyung_rss", "C09", "www.hankyung.com", "rss", "T1_OFFICIAL_FEED", true],
    ["c09_krx_kind_today", "C09", "kind.krx.co.kr", "html_xhr", "T2_REA_PUBLIC_XHR", true],
    ["c09_mk_rss", "C09", "www.mk.co.kr", "rss", "T1_OFFICIAL_FEED", true],
    ["c09_naver_news_api", "C09", "openapi.naver.com", "rest_json", "T0_OFFICIAL_REST", false],
    ["c09_opendart_list", "C09", "opendart.fss.or.kr", "rest_json", "T0_OFFICIAL_REST", false],
    ["c10_shadow_feed", "C10", "local://shadow-feed", "shadow_local", "T3_FALLBACK", true],
    ["c10_toss_openapi_rest", "C10", "openapi.tossinvest.com", "rest_json", "T0_OFFICIAL_REST", false],
    ["c10_toss_openapi_ws", "C10", "openapi-ws.tossinvest.com", "ws_json", "T0_OFFICIAL_WS", false],
  ];
  const connectors = defs.map(([siteId, category, domain, protocol, tier, envOk], i) => {
    const states: ConnectorHealthResponse["connectors"][number]["circuit_state"][] = ["CLOSED", "CLOSED", "CLOSED", "HALF_OPEN", "OPEN"];
    return {
      site_id: siteId,
      category,
      domain,
      protocol,
      tier: tier.replace(/\s/g, ""),
      circuit_state: states[i % states.length],
      latency_ms: envOk ? 40 + ((i * 37) % 260) : null,
      token_bucket: { capacity: 60, remaining: 20 + ((i * 13) % 40), refill_per_min: 6 },
      env_keys_ok: envOk,
      missing_env_keys: envOk ? [] : ["DART_API_KEY"],
    };
  });
  return { ok: true, dart_last_ok_at: null, dart_fail_closed: true, connectors };
}

function demoScorecard(): ScorecardResponse {
  return {
    ok: true,
    summary: {
      total_scored: 12,
      hits: { buy: 5, rotate: 2, risk_off: 1 },
      misses: { buy: 2, rotate: 1, risk_off: 1 },
      hit_rate_pct: 66.7,
      avg_return_pct: 1.42,
      cumulative_return_pct: 8.9,
    },
    daily_records: [
      { date: "20261126", picks_count: 3, hits: 2, misses: 1, hit_rate_pct: 66.7, avg_return_pct: 1.1, cumulative_return_pct: 3.2 },
      { date: "20261125", picks_count: 3, hits: 2, misses: 1, hit_rate_pct: 66.7, avg_return_pct: 2.0, cumulative_return_pct: 5.4 },
      { date: "20261124", picks_count: 3, hits: 4, misses: 0, hit_rate_pct: 100.0, avg_return_pct: 2.4, cumulative_return_pct: 8.9 },
    ],
  };
}

function demoWatchlist(): WatchlistResponse {
  return {
    ok: true,
    holdings: [
      {
        id: "demo-1", ticker: "005930", name_ko: "삼성전자", is_focus: true, active: true,
        risk_cells: ["C01-03", "C02-04"], alert_level: "WATCH",
        alert_message_ko: "환율 셀 주의 (원달러 1,400원 근접)",
      },
      {
        id: "demo-2", ticker: "042700", name_ko: "HD현대일렉트릭", is_focus: false, active: true,
        risk_cells: ["C02-04"], alert_level: "NONE", alert_message_ko: null,
      },
    ],
  };
}

export function demoSnapshot(scenario: ShadowScenario, pins: Map<string, number>): SnapshotResponse {
  const cells = buildCells(scenario, pins);
  return {
    ok: true,
    ts_ms: Date.now(),
    phase: "ACTIVE",
    kst_phase: "ACTIVE",
    dart_fresh_sec: 42,
    dart_fail_closed: false,
    cells,
    picks: demoPicks(scenario),
    holdings: demoWatchlist().holdings,
    market_data_mode: "SHADOW",
    connectors_summary: DEMO_CONNECTOR_SUMMARY,
  };
}

export function demoTick(seq: number, scenario: ShadowScenario, phase = "ACTIVE"): TickMessage {
  const active = SCENARIO_ACTIVE[scenario] ?? {};
  return {
    type: "cockpit:tick",
    tick_seq: seq,
    ts_ms: Date.now(),
    kst_phase: phase,
    dart_fail_closed: scenario === "mine_dilution_alert",
    market_data_mode: "SHADOW",
    connectors_summary: DEMO_CONNECTOR_SUMMARY,
    dirty_cells: Object.keys(active).slice(0, 3),
    watchlist_alert:
      scenario === "mine_dilution_alert"
        ? { ticker: "012510", level: "ALERT", message_ko: "유상증자 공시 감지 — 지뢰 셀 C09-06 발화" }
        : null,
    picks_ref: `demo:${scenario}:${seq}`,
  };
}

export const demoTraceFallback = demoTrace;
export const demoConnectorsFallback = demoConnectors;
export const demoScorecardFallback = demoScorecard;
export const demoWatchlistFallback = demoWatchlist;
export const demoPicksFallback = demoPicks;

// ── Wave 4 데모 폴백 (종합상황실) ──────────────────────────────────────

/** 데모 셀 원천 근거 헤드라인. */
export function demoCellEvidence(cellId: string): EvidenceHeadline[] {
  const entry = CELL_CATALOG.find((c) => c.cellId === cellId);
  const label = entry?.titleKo ?? cellId;
  const bull = (entry?.polarityHint ?? 0) >= 0;
  return [
    {
      site_id: "dart_fss",
      title: `[공시] ${label} 관련 주요사항 보고서 1건 접수`,
      url: `https://dart.fss.or.kr/dsab007/main.do?cell=${cellId}`,
      published_at: "2026-11-27T09:12:00+09:00",
      route_tier: "T0_OFFICIAL_REST",
      quality_score: 92,
      polarity: bull ? 0.6 : -0.6,
    },
    {
      site_id: "c09_edaily",
      title: `[뉴스] ${label} — 시장 주목도 상승, 관련주 반등 기대`,
      url: `https://www.edaily.co.kr/news/Read?cell=${cellId}`,
      published_at: "2026-11-27T09:41:00+09:00",
      route_tier: "T1_OFFICIAL_FEED",
      quality_score: 78,
      polarity: bull ? 0.4 : -0.4,
    },
    {
      site_id: "c03_yahoo_semi",
      title: `[Global] ${label}: overnight session signals mixed sentiment`,
      url: `https://finance.yahoo.com/news?cell=${cellId}`,
      published_at: "2026-11-26T21:55:00+09:00",
      route_tier: "T2_REA_PUBLIC_XHR",
      quality_score: 61,
      polarity: bull ? 0.2 : -0.2,
    },
  ];
}

/** 데모 1H 정세 스냅샷. */
export function demoHourlySituation(
  scenario: ShadowScenario = "normal",
): HourlySituationResponse {
  const regime: MarketRegime =
    scenario === "geopolitical_risk_off" || scenario === "macro_shock"
      ? "CAUTION"
      : scenario === "mine_dilution_alert"
        ? "NEUTRAL"
        : "RISK_ON";
  const snapshot: HourlySituationSnapshot = {
    checked_at: new Date().toISOString(),
    kst_hour_bucket: kstHourBucket(),
    regime,
    prev_regime: regime === "RISK_ON" ? "NEUTRAL" : "RISK_ON",
    regime_changed: true,
    lit_cells_count: 9,
    avg_quality_score: 74,
    newly_lit: [
      {
        cell_id: "C03-02",
        title_ko: "HBM·DRAM 가격",
        prev_score: 0.42,
        curr_score: 0.78,
        prev_polarity: 0.3,
        curr_polarity: 0.7,
        reason_ko: "메모리 현물가 상승 뉴스 다수 유입 (U3·K2)",
      },
      {
        cell_id: "C10-06",
        title_ko: "체결강도 120%+",
        prev_score: 0.35,
        curr_score: 0.71,
        prev_polarity: 0.2,
        curr_polarity: 0.6,
        reason_ko: "수급 셀 체결강도 임계 돌파",
      },
    ],
    cooled_cells: [
      {
        cell_id: "C01-08",
        title_ko: "VIX·신용스프레드",
        prev_score: 0.55,
        curr_score: 0.31,
        prev_polarity: -0.5,
        curr_polarity: -0.3,
        reason_ko: "변동성 지표 진정 — 경계 강도 완화",
      },
    ],
    polarity_flipped: [
      {
        cell_id: "C02-04",
        title_ko: "미 관세·USTR 제재",
        prev_score: 0.48,
        curr_score: 0.52,
        prev_polarity: -0.55,
        curr_polarity: 0.15,
        reason_ko: "관세 이슈 완화 보도로 극성 반전",
      },
    ],
    sector_shifts: [
      { category: "C03", avg_score: 0.64, delta_score: 0.18, bias: "UP" },
      { category: "C02", avg_score: 0.38, delta_score: -0.12, bias: "DOWN" },
      { category: "C08", avg_score: 0.3, delta_score: 0.02, bias: "FLAT" },
    ],
    holding_alerts_ko: [
      "삼성전자(005930): C01-03 환율 셀 주의 — WATCH 유지",
      "HD현대일렉트릭(042700): 변압기 셀 점등 유지 — 추세 정상",
    ],
    top_evidence: demoCellEvidence("C03-02"),
    summary_ko:
      "최근 1시간 반도체·수급 창에서 신규 점등이 확인됐다. 관세 창은 완화 흐름으로 극성이 반전했고, 전반 국면은 RISK_ON을 유지한다.",
  };
  return {
    ok: true,
    latest: snapshot,
    history: [
      { checked_at: new Date(Date.now() - 3600_000).toISOString(), kst_hour_bucket: minus1Hour(), regime: "NEUTRAL", regime_changed: false, lit_cells_count: 6, avg_quality_score: 69, summary_ko: "수급 창 중심 조용한 장중 국면." },
      { checked_at: snapshot.checked_at, kst_hour_bucket: snapshot.kst_hour_bucket, regime, regime_changed: true, lit_cells_count: snapshot.lit_cells_count, avg_quality_score: snapshot.avg_quality_score, summary_ko: snapshot.summary_ko },
    ],
  };
}

function kstHourBucket(): string {
  const kst = new Date(Date.now() + 9 * 3600 * 1000);
  return `${String(kst.getUTCHours()).padStart(2, "0")}:00`;
}
function minus1Hour(): string {
  const kst = new Date(Date.now() + 9 * 3600 * 1000 - 3600_000);
  return `${String(kst.getUTCHours()).padStart(2, "0")}:00`;
}

/** 데모 보유종목 대응책. */
export function demoHoldingPlaybooks(): HoldingPlaybook[] {
  const notice = "토스 앱/WTS 매수 체결 수동 기록 · 주문 기능 없음";
  return [
    {
      holding_id: "demo-1",
      ticker: "005930",
      name_ko: "삼성전자",
      kind: "HOLDING",
      avg_entry_price: 71500,
      current_price_ref: 73400,
      quantity: 20,
      pnl_pct: 2.66,
      action: "HOLD_TREND",
      urgency: "LOW",
      stop_loss_ref: 68200,
      take_profit_1_ref: 78000,
      take_profit_2_ref: 82000,
      alert_level: "WATCH",
      risk_cells_alerting: ["C01-03"],
      bullish_cells_lit: ["C03-02", "C10-06"],
      hourly_situation_impact_ko:
        "1H 국면 RISK_ON 유지 — 반도체 창 점등 확대는 보유 리스크에 긍정적.",
      invalidation_triggers_ko: [
        "C01-03 원/달러 1,420원 상회 종가",
        "C09-06 유증·CB 공시 발광",
      ],
      action_steps_ko: [
        "추세 유지 — 추가 매수 판단은 토스 앱/WTS에서 직접",
        "1차 익절가 78,000원 도달 시 절반 익절 검토",
        "손절가 68,200원 이탈 시 전량 현금화 룰 준수",
      ],
      evidence_headlines: demoCellEvidence("C03-02").slice(0, 2),
      replace_candidate: null,
      read_only_notice_ko: notice,
    },
    {
      holding_id: "demo-2",
      ticker: "042700",
      name_ko: "HD현대일렉트릭",
      kind: "HOLDING",
      avg_entry_price: 214000,
      current_price_ref: 208500,
      quantity: 8,
      pnl_pct: -2.57,
      action: "RISK_CAUTION",
      urgency: "MEDIUM",
      stop_loss_ref: 203000,
      take_profit_1_ref: 236000,
      take_profit_2_ref: 248000,
      alert_level: "ALERT",
      risk_cells_alerting: ["C02-04"],
      bullish_cells_lit: ["C04-01"],
      hourly_situation_impact_ko:
        "관세 창 극성 반전 중 — 하루 안에 재확인 못 하면 경계 강도를 올린다.",
      invalidation_triggers_ko: [
        "미 관세 회의록 하드라인 보도 재등장",
        "C04-01 변압기 셀 소등",
      ],
      action_steps_ko: [
        "리스크 경계 — 신규 물량 확대 금지",
        "손절가 203,000원 라인 하단 이탈 시 즉시 대응",
        "다음 1H 체크에서 극성 재확인 후 판단",
      ],
      evidence_headlines: demoCellEvidence("C02-04").slice(0, 2),
      replace_candidate: {
        ticker: "000660",
        name_ko: "SK하이닉스",
        reason_ko: "HBM 셀 점등 강도가 더 높고 위험 셀 노출이 적음",
      },
      read_only_notice_ko: notice,
    },
  ];
}
