/**
 * 백엔드 미연결 시 사용하는 내장 데모 시나리오 (읽기 전용).
 * 실제 데이터가 아니며, UI 레이아웃·상호작용 검증용으로만 쓴다.
 */

import type { ShadowScenario } from "../data/cells";
import { CELL_CATALOG } from "../data/cells";
import type {
  CellView,
  ConnectorHealthResponse,
  PicksResponse,
  ScorecardResponse,
  SnapshotResponse,
  TickMessage,
  TraceResponse,
  WatchlistResponse,
} from "../api/types";

/** 시나리오별 활성 셀 프로파일. */
const SCENARIO_ACTIVE: Record<ShadowScenario, Record<string, { u: number; k: number; v5m: number; polarity: number }>> = {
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
    connectors_summary: { total: 38, ok: 24, degraded: 7, waiting_key: 7 },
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
