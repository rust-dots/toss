//! Keyless shadow market feed for Phase 1 (no API keys required).
//!
//! [`ShadowFeed`] synthesizes realistic KR-market price/orderbook/trade/
//! candle/flow snapshots for the 41 tickers of `config/ticker_cell_map.json`
//! (31 equities + 10 sector ETFs) under the resource id
//! `local://shadow-feed/c10`, with scenario modulation for deterministic
//! C10 signal testing.
//!
//! This replaces live REST/WS data when `TOSS_CLIENT_ID` is unset; the
//! [`crate::cells::C10CellEvaluator`] consumes the same snapshot shape.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::rest::{
    TossCandle, TossInvestorTradingPage, TossInvestorTradingRecord, TossOrderbook,
    TossOrderbookEntry, TossProgramTradeRecord, TossProgramTradesPage, TossRankingItem,
    TossRankingPage, TossShortSellingPage, TossShortSellingRecord, TossTrade, TossVolumeTriple,
};

/// Resource id of the shadow feed (DB `source` column value).
pub const SHADOW_FEED_SOURCE_ID: &str = "local://shadow-feed/c10";

/// Market scenario modulating the synthesized data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowScenario {
    /// Calm baseline market.
    Normal,
    /// Semiconductor names surge on volume.
    SemiconductorSurge,
    /// Geopolitical risk-off: broad sell pressure.
    GeopoliticalRiskOff,
    /// A dilution "mine" alert on one ticker (bearish shock).
    MineDilutionAlert,
    /// Intra-hour regime shift: strong names rally toward the
    /// `TRIM_PROFIT` (partial profit-taking) advisory while weakening
    /// names lose the bid toward `DEFEND_WATCH` / `ROTATE_CANDIDATE`.
    HourlyRegimeShift,
    /// Macro shock: broad ask-side dominance plus a volatility spike
    /// drags index/large caps toward `CUT_LOSS_ALERT` / `RISK_OFF`.
    MacroShock,
}

impl ShadowScenario {
    /// Parses a scenario name (`"normal"`, ...).
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "normal" => Some(Self::Normal),
            "semiconductor_surge" => Some(Self::SemiconductorSurge),
            "geopolitical_risk_off" => Some(Self::GeopoliticalRiskOff),
            "mine_dilution_alert" => Some(Self::MineDilutionAlert),
            "hourly_regime_shift" => Some(Self::HourlyRegimeShift),
            "macro_shock" => Some(Self::MacroShock),
            _ => None,
        }
    }
}

/// Strong names in [`ShadowScenario::HourlyRegimeShift`]: semiconductor /
/// defense / financials subset that rallies toward a `TRIM_PROFIT`
/// (partial profit-taking) advisory.
const REGIME_SHIFT_STRONG: &[&str] = &[
    "005930", // 삼성전자
    "000660", // SK하이닉스
    "042700", // 한미반도체
    "000990", // DB하이텍
    "091160", // KODEX 반도체
    "471760", // TIGER AI반도체핵심공정
    "012450", // 한화에어로스페이스
    "064350", // 현대로템
    "449450", // PLUS K방산
    "105560", // KB금융
    "138040", // 메리츠금융지주
    "466940", // TIGER 은행고배당플러스TOP10
];

/// Weakening names in [`ShadowScenario::HourlyRegimeShift`]: secondary
/// battery / shipping subset that loses the bid toward `DEFEND_WATCH` /
/// `ROTATE_CANDIDATE`.
const REGIME_SHIFT_WEAK: &[&str] = &[
    "247540", // 에코프로비엠
    "373220", // LG에너지솔루션
    "305540", // TIGER 2차전지테마
    "305720", // KODEX 2차전지산업
    "009540", // HD한국조선해양
    "329180", // HD현대중공업
    "466920", // SOL 조선TOP3플러스
];

/// Returns `true` when `symbol` is a regime-shift strong (rally) name.
fn is_regime_shift_strong(symbol: &str) -> bool {
    REGIME_SHIFT_STRONG.contains(&symbol)
}

/// Returns `true` when `symbol` is a regime-shift weak (weakening) name.
fn is_regime_shift_weak(symbol: &str) -> bool {
    REGIME_SHIFT_WEAK.contains(&symbol)
}

/// Returns `true` when `symbol` is a macro-shock large cap (index proxy).
fn is_macro_shock_large_cap(symbol: &str) -> bool {
    matches!(
        symbol,
        "005930" // 삼성전자
            | "000660" // SK하이닉스
            | "207940" // 삼성바이오로직스
            | "005380" // 현대차
            | "105560" // KB금융
            | "005490" // POSCO홀딩스
            | "035420" // NAVER
            | "069500" // KODEX 200
    )
}

/// One synthetic ticker with baseline characteristics.
#[derive(Debug, Clone)]
struct TickerSpec {
    symbol: &'static str,
    #[allow(dead_code)] // name documents the mapped ticker list
    name: &'static str,
    base_price: u64,
    base_volume: u64,
    semiconductor: bool,
}

/// The 41 `config/ticker_cell_map.json` targets.
const TICKERS: &[TickerSpec] = &[
    TickerSpec {
        symbol: "005930",
        name: "삼성전자",
        base_price: 72_000,
        base_volume: 12_000_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "000660",
        name: "SK하이닉스",
        base_price: 178_000,
        base_volume: 3_000_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "042700",
        name: "한미반도체",
        base_price: 120_000,
        base_volume: 700_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "267260",
        name: "HD현대일렉트릭",
        base_price: 380_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "034020",
        name: "두산에너빌리티",
        base_price: 90_000,
        base_volume: 900_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "009540",
        name: "HD한국조선해양",
        base_price: 105_000,
        base_volume: 600_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "005380",
        name: "현대차",
        base_price: 250_000,
        base_volume: 400_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "012450",
        name: "한화에어로스페이스",
        base_price: 450_000,
        base_volume: 250_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "064350",
        name: "현대로템",
        base_price: 90_000,
        base_volume: 800_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "247540",
        name: "에코프로비엠",
        base_price: 80_000,
        base_volume: 1_200_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "373220",
        name: "LG에너지솔루션",
        base_price: 400_000,
        base_volume: 200_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "196170",
        name: "알테오젠",
        base_price: 300_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "207940",
        name: "삼성바이오로직스",
        base_price: 900_000,
        base_volume: 100_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "090430",
        name: "아모레퍼시픽",
        base_price: 120_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "003230",
        name: "삼양식품",
        base_price: 800_000,
        base_volume: 80_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "105560",
        name: "KB금융",
        base_price: 75_000,
        base_volume: 700_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "138040",
        name: "메리츠금융지주",
        base_price: 120_000,
        base_volume: 600_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "035420",
        name: "NAVER",
        base_price: 200_000,
        base_volume: 500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "035720",
        name: "카카오",
        base_price: 40_000,
        base_volume: 2_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "005490",
        name: "POSCO홀딩스",
        base_price: 300_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "003670",
        name: "포스코퓨처엠",
        base_price: 150_000,
        base_volume: 500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "010120",
        name: "LS ELECTRIC",
        base_price: 100_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "005935",
        name: "삼성전자우",
        base_price: 60_000,
        base_volume: 500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "000990",
        name: "DB하이텍",
        base_price: 60_000,
        base_volume: 900_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "298040",
        name: "효성중공업",
        base_price: 60_000,
        base_volume: 800_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "006260",
        name: "LS",
        base_price: 90_000,
        base_volume: 400_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "001440",
        name: "대한전선",
        base_price: 40_000,
        base_volume: 1_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "009830",
        name: "한화솔루션",
        base_price: 60_000,
        base_volume: 900_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "017670",
        name: "SK텔레콤",
        base_price: 60_000,
        base_volume: 500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "329180",
        name: "HD현대중공업",
        base_price: 100_000,
        base_volume: 400_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "035760",
        name: "CJ ENM",
        base_price: 70_000,
        base_volume: 300_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "091160",
        name: "KODEX 반도체",
        base_price: 40_000,
        base_volume: 3_000_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "471760",
        name: "TIGER AI반도체핵심공정",
        base_price: 20_000,
        base_volume: 2_000_000,
        semiconductor: true,
    },
    TickerSpec {
        symbol: "487240",
        name: "KODEX AI전력핵심설비",
        base_price: 15_000,
        base_volume: 2_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "449450",
        name: "PLUS K방산",
        base_price: 10_000,
        base_volume: 2_500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "466920",
        name: "SOL 조선TOP3플러스",
        base_price: 12_000,
        base_volume: 2_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "305540",
        name: "TIGER 2차전지테마",
        base_price: 10_000,
        base_volume: 2_500_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "244580",
        name: "KODEX 바이오",
        base_price: 10_000,
        base_volume: 2_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "466940",
        name: "TIGER 은행고배당플러스TOP10",
        base_price: 11_000,
        base_volume: 1_800_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "069500",
        name: "KODEX 200",
        base_price: 38_000,
        base_volume: 4_000_000,
        semiconductor: false,
    },
    TickerSpec {
        symbol: "305720",
        name: "KODEX 2차전지산업",
        base_price: 20_000,
        base_volume: 2_500_000,
        semiconductor: false,
    },
];

/// A full synthesized snapshot for one ticker at one tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowSnapshot {
    /// Ticker symbol.
    pub symbol: String,
    /// Scenario active when generated.
    pub scenario: ShadowScenario,
    /// Tick sequence (increments per `next_tick`).
    pub tick: u64,
    /// Last price (KRW).
    pub last_price: u64,
    /// Opening price of the synthetic session.
    pub open_price: u64,
    /// Session high.
    pub high_price: u64,
    /// Session low.
    pub low_price: u64,
    /// Previous close.
    pub prev_close: u64,
    /// Cumulative session volume.
    pub volume: u64,
    /// Cumulative session turnover (KRW).
    pub turnover: u64,
    /// Average 20-day volume baseline (for surge ratios).
    pub avg_volume_20d: u64,
    /// Cumulative session VWAP (KRW, integer-rounded).
    pub vwap: u64,
    /// Orderbook: bid volumes (best first).
    pub bid_volumes: Vec<u64>,
    /// Orderbook: ask volumes (best first).
    pub ask_volumes: Vec<u64>,
    /// Latest executions (newest first).
    pub trades: Vec<TossTrade>,
    /// Foreign net buy volume today (shares).
    pub foreigner_net_buy: i64,
    /// Institution net buy volume today (shares).
    pub institution_net_buy: i64,
    /// Yesterday's institution net buy volume (shares).
    pub institution_net_buy_prev1: i64,
    /// Day-2 institution net buy volume (shares).
    pub institution_net_buy_prev2: i64,
    /// Program net buy volume today (shares).
    pub program_net_buy: i64,
    /// Short-selling volume ratio today (percent string, e.g. "1.25").
    pub short_selling_volume_rate: String,
    /// Sector leader symbol (for C10-09 rotation logic).
    pub leader_symbol: Option<String>,
    /// Whether this ticker is currently the sector leader.
    pub is_leader: bool,
    /// Exchange warning flags (VI / caution) active today.
    pub warnings: Vec<String>,
}

impl ShadowSnapshot {
    /// Bid total.
    pub fn bid_total(&self) -> u64 {
        self.bid_volumes.iter().sum()
    }

    /// Ask total.
    pub fn ask_total(&self) -> u64 {
        self.ask_volumes.iter().sum()
    }

    /// Orderbook-imbalance proxy for 체결강도: `bid_total / ask_total * 100`.
    pub fn execution_strength_proxy(&self) -> f64 {
        let asks = self.ask_total().max(1) as f64;
        self.bid_total() as f64 / asks * 100.0
    }

    /// Volume surge ratio vs the 20-day average baseline.
    pub fn volume_ratio(&self) -> f64 {
        let base = self.avg_volume_20d.max(1) as f64;
        self.volume as f64 / base
    }
}

/// Synthetic market feed over the 41 mapped tickers.
pub struct ShadowFeed {
    tick: u64,
    scenario: ShadowScenario,
    state: HashMap<String, TickerState>,
    order: Vec<String>,
}

#[derive(Debug, Clone)]
struct TickerState {
    spec_index: usize,
    last_price: u64,
    open_price: u64,
    high_price: u64,
    low_price: u64,
    prev_close: u64,
    volume: u64,
    turnover: u64,
    vwap_num: u64,
    foreigner_net_buy: i64,
    institution_net_buy: i64,
    institution_net_buy_prev1: i64,
    institution_net_buy_prev2: i64,
    program_net_buy: i64,
    warnings: Vec<String>,
}

impl ShadowFeed {
    /// Creates the feed over all 41 tickers in `normal` scenario.
    pub fn new() -> Self {
        Self::with_scenario("normal").expect("normal is a valid scenario")
    }

    /// Creates the feed with an initial scenario (`"normal"`,
    /// `"semiconductor_surge"`, `"geopolitical_risk_off"`,
    /// `"mine_dilution_alert"`, `"hourly_regime_shift"`, `"macro_shock"`).
    pub fn with_scenario(scenario: &str) -> Option<Self> {
        let scenario = ShadowScenario::parse(scenario)?;
        let mut state = HashMap::new();
        let mut order = Vec::new();
        for (idx, spec) in TICKERS.iter().enumerate() {
            // Deterministic pseudo-random baseline from the symbol hash.
            let h = hash_str(spec.symbol);
            let open = spec.base_price * 100 / 100 + (h % 41) - 20;
            let prev_close = open + (h % 17) - 8;
            state.insert(
                spec.symbol.to_string(),
                TickerState {
                    spec_index: idx,
                    last_price: open,
                    open_price: open,
                    high_price: open.max(prev_close),
                    low_price: open.min(prev_close),
                    prev_close,
                    volume: 0,
                    turnover: 0,
                    vwap_num: 0,
                    foreigner_net_buy: (h % 200_001) as i64 - 100_000,
                    institution_net_buy: (h % 300_001) as i64 - 150_000,
                    institution_net_buy_prev1: (h % 250_001) as i64 - 125_000,
                    institution_net_buy_prev2: (h % 150_001) as i64 - 75_000,
                    program_net_buy: (h % 100_001) as i64 - 50_000,
                    warnings: Vec::new(),
                },
            );
            order.push(spec.symbol.to_string());
        }
        apply_scenario_warnings(&mut state, scenario);
        Some(Self {
            tick: 0,
            scenario,
            state,
            order,
        })
    }

    /// Active scenario.
    pub fn scenario(&self) -> ShadowScenario {
        self.scenario
    }

    /// Current monotonic tick sequence.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Tickers covered (41).
    pub fn symbols(&self) -> &[String] {
        &self.order
    }

    /// Switches the scenario mid-run (`tick_scenario`).
    pub fn tick_scenario(&mut self, scenario: &str) -> Result<(), String> {
        let parsed = ShadowScenario::parse(scenario)
            .ok_or_else(|| format!("unknown scenario: {scenario}"))?;
        self.scenario = parsed;
        apply_scenario_warnings(&mut self.state, parsed);
        Ok(())
    }

    /// Advances one tick and returns fresh snapshots for all tickers.
    pub fn next_tick(&mut self) -> Vec<ShadowSnapshot> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let mut out = Vec::with_capacity(self.order.len());
        for symbol in &self.order {
            out.push(self.snapshot_at(symbol, tick));
        }
        out
    }

    /// Snapshot for one ticker at the current tick (no state advance).
    pub fn snapshot(&self, symbol: &str) -> Option<ShadowSnapshot> {
        self.state
            .contains_key(symbol)
            .then(|| self.snapshot_at(symbol, self.tick))
    }

    /// Current reference price for **all** 41 tickers keyed by symbol.
    ///
    /// Reference price is the last traded price at the current tick without
    /// advancing the feed; callers use it for portfolio-wide reads
    /// (읽기 전용 다중 종목 현재가 참조).
    pub fn latest_prices_map(&self) -> HashMap<String, f64> {
        self.order
            .iter()
            .map(|symbol| {
                let price = self
                    .snapshot(symbol)
                    .map(|snap| snap.last_price as f64)
                    .unwrap_or(0.0);
                (symbol.clone(), price)
            })
            .collect()
    }

    // -- internals ----------------------------------------------------------

    fn snapshot_at(&self, symbol: &str, tick: u64) -> ShadowSnapshot {
        let st = &self.state[symbol];
        let spec = &TICKERS[st.spec_index];
        let h = hash_str(symbol) ^ tick.rotate_left(3);

        // Scenario-driven price drift.
        let drift: i64 = match self.scenario {
            ShadowScenario::Normal => (h % 21) as i64 - 10,
            ShadowScenario::SemiconductorSurge if spec.semiconductor => {
                // +0.5%..+1.5% per tick
                (spec.base_price as i64) * (5 + (h % 11) as i64) / 1000
            }
            ShadowScenario::SemiconductorSurge => (h % 11) as i64 - 5,
            ShadowScenario::GeopoliticalRiskOff => {
                // -0.7%..-0.2% per tick, all names
                -((spec.base_price as i64) * (2 + (h % 6) as i64) / 1000)
            }
            ShadowScenario::MineDilutionAlert if symbol == "003670" => {
                // Dilution shock: -5% per tick
                -((spec.base_price as i64) / 20)
            }
            ShadowScenario::MineDilutionAlert => (h % 11) as i64 - 5,
            ShadowScenario::HourlyRegimeShift if is_regime_shift_strong(symbol) => {
                // +5.0%..+6.6% standing level per tick (the feed's state is
                // tick-frozen, so drift is a per-tick level, not compounding):
                // a sustained rally that frames the TRIM_PROFIT advisory.
                (spec.base_price as i64) * (50 + (h % 17) as i64) / 1000
            }
            ShadowScenario::HourlyRegimeShift if is_regime_shift_weak(symbol) => {
                // -3.0%..-7.0% standing level: bid fade toward
                // DEFEND_WATCH / ROTATE_CANDIDATE.
                -((spec.base_price as i64) * (30 + (h % 41) as i64) / 1000)
            }
            ShadowScenario::HourlyRegimeShift => (h % 11) as i64 - 5,
            ShadowScenario::MacroShock if is_macro_shock_large_cap(symbol) => {
                // -3.5%..-4.5% standing level for index/large caps
                // (CUT_LOSS_ALERT / RISK_OFF framing).
                -((spec.base_price as i64) * (35 + (h % 11) as i64) / 1000)
            }
            ShadowScenario::MacroShock => {
                // -2.5%..-4.5% for the rest of the board.
                -((spec.base_price as i64) * (25 + (h % 21) as i64) / 1000)
            }
        };
        let last = (st.last_price as i64 + drift).max(1) as u64;

        // Volume: scenario amplification.
        let vol_mult: u64 = match self.scenario {
            ShadowScenario::Normal => 1 + (h % 3),
            ShadowScenario::SemiconductorSurge if spec.semiconductor => 4 + (h % 4),
            ShadowScenario::SemiconductorSurge => 1 + (h % 2),
            ShadowScenario::GeopoliticalRiskOff => 3 + (h % 3),
            ShadowScenario::MineDilutionAlert if symbol == "003670" => 6 + (h % 4),
            ShadowScenario::MineDilutionAlert => 1 + (h % 2),
            ShadowScenario::HourlyRegimeShift if is_regime_shift_strong(symbol) => 4 + (h % 3),
            ShadowScenario::HourlyRegimeShift if is_regime_shift_weak(symbol) => {
                // Volume flight: weak names bleed turnover despite the fall.
                1
            }
            ShadowScenario::HourlyRegimeShift => 1 + (h % 2),
            ShadowScenario::MacroShock => 3 + (h % 3),
        };
        // Per-tick flow: 10% of the daily baseline per tick, amplified by
        // the scenario so that 2-4 ticks of a surge clear the 3x cell.
        // Regime-shift weak names apply a volume-flight haircut: the fall
        // comes on evaporating turnover.
        let volume_flight_haircut: u64 =
            if self.scenario == ShadowScenario::HourlyRegimeShift && is_regime_shift_weak(symbol) {
                5
            } else {
                1
            };
        let tick_volume = spec.base_volume / 10 * vol_mult + (h % 1000);
        let tick_volume = (tick_volume / volume_flight_haircut).max(1);

        // Orderbook imbalance: bullish scenarios lean bid-heavy.
        let (bid_v, ask_v): (u64, u64) = match self.scenario {
            ShadowScenario::Normal => (100 + (h % 40), 100 + (h % 40)),
            ShadowScenario::SemiconductorSurge if spec.semiconductor => (180 + (h % 60), 90),
            ShadowScenario::GeopoliticalRiskOff => (80, 160 + (h % 60)),
            ShadowScenario::MineDilutionAlert if symbol == "003670" => (70, 200 + (h % 50)),
            ShadowScenario::HourlyRegimeShift if is_regime_shift_strong(symbol) => {
                (190 + (h % 50), 85)
            }
            ShadowScenario::HourlyRegimeShift if is_regime_shift_weak(symbol) => {
                (55, 210 + (h % 50))
            }
            ShadowScenario::MacroShock => (60, 230 + (h % 60)),
            _ => (110 + (h % 30), 100 + (h % 30)),
        };

        // Flows.
        let (foreigner, inst, prog): (i64, i64, i64) = match self.scenario {
            ShadowScenario::Normal => (
                st.foreigner_net_buy,
                st.institution_net_buy,
                st.program_net_buy,
            ),
            ShadowScenario::SemiconductorSurge if spec.semiconductor || symbol == "069500" => (
                st.foreigner_net_buy + 300_000,
                st.institution_net_buy + 120_000,
                st.program_net_buy + 80_000,
            ),
            ShadowScenario::SemiconductorSurge => (
                st.foreigner_net_buy,
                st.institution_net_buy,
                st.program_net_buy,
            ),
            ShadowScenario::GeopoliticalRiskOff => (
                st.foreigner_net_buy - 200_000,
                st.institution_net_buy - 100_000,
                st.program_net_buy - 60_000,
            ),
            ShadowScenario::MineDilutionAlert if symbol == "003670" => (
                st.foreigner_net_buy - 400_000,
                st.institution_net_buy - 200_000,
                st.program_net_buy - 150_000,
            ),
            ShadowScenario::MineDilutionAlert => (
                st.foreigner_net_buy,
                st.institution_net_buy,
                st.program_net_buy,
            ),
            ShadowScenario::HourlyRegimeShift if is_regime_shift_strong(symbol) => (
                st.foreigner_net_buy + 250_000,
                st.institution_net_buy + 100_000,
                st.program_net_buy + 60_000,
            ),
            ShadowScenario::HourlyRegimeShift if is_regime_shift_weak(symbol) => (
                st.foreigner_net_buy - 150_000,
                st.institution_net_buy - 80_000,
                st.program_net_buy - 40_000,
            ),
            ShadowScenario::HourlyRegimeShift => (
                st.foreigner_net_buy,
                st.institution_net_buy,
                st.program_net_buy,
            ),
            ShadowScenario::MacroShock => (
                st.foreigner_net_buy - 300_000,
                st.institution_net_buy - 150_000,
                st.program_net_buy - 90_000,
            ),
        };

        let mut snap = ShadowSnapshot {
            symbol: symbol.to_string(),
            scenario: self.scenario,
            tick,
            last_price: last,
            open_price: st.open_price,
            high_price: st.high_price.max(last),
            low_price: st.low_price.min(last),
            prev_close: st.prev_close,
            volume: st.volume + tick_volume,
            turnover: st.turnover + tick_volume * last,
            avg_volume_20d: spec.base_volume / 40,
            vwap: {
                let v = st.volume + tick_volume;
                if v == 0 {
                    last
                } else {
                    (st.vwap_num + tick_volume * last) / v
                }
            },
            bid_volumes: vec![bid_v, bid_v * 4 / 5, bid_v / 2, bid_v / 3, bid_v / 4],
            ask_volumes: vec![ask_v, ask_v * 4 / 5, ask_v / 2, ask_v / 3, ask_v / 4],
            trades: vec![TossTrade {
                price: last.to_string(),
                volume: (tick_volume / 10).max(1).to_string(),
                timestamp: format!("2026-11-27T09:30:{:02}.000+09:00", (tick % 60)),
                currency: "KRW".to_string(),
            }],
            foreigner_net_buy: foreigner,
            institution_net_buy: inst,
            institution_net_buy_prev1: st.institution_net_buy_prev1,
            institution_net_buy_prev2: st.institution_net_buy_prev2,
            program_net_buy: prog,
            short_selling_volume_rate: if symbol == "042700" {
                "9.87".to_string()
            } else {
                "1.25".to_string()
            },
            leader_symbol: Some("005930".to_string()),
            is_leader: symbol == "005930",
            warnings: st.warnings.clone(),
        };
        // Normalize VWAP against current cumulative values.
        if snap.volume > 0 {
            snap.vwap = (st.turnover + tick_volume * last) / snap.volume;
        }
        snap
    }

    /// REST-shape investor trading page for a ticker (evaluator input).
    pub fn investor_trading_page(&self, symbol: &str) -> Option<TossInvestorTradingPage> {
        let snap = self.snapshot(symbol)?;
        let triple = |net: i64| TossVolumeTriple {
            buy_volume: (net.max(0) as u64).to_string(),
            sell_volume: ((-net).max(0) as u64).to_string(),
            net_buy_volume: net.to_string(),
        };
        Some(TossInvestorTradingPage {
            next_until: None,
            records: vec![
                TossInvestorTradingRecord {
                    date: "2026-11-27".into(),
                    updated_at: None,
                    individual: TossVolumeTriple::default(),
                    foreigner: triple(snap.foreigner_net_buy),
                    institution: triple(snap.institution_net_buy),
                },
                TossInvestorTradingRecord {
                    date: "2026-11-26".into(),
                    updated_at: None,
                    individual: TossVolumeTriple::default(),
                    foreigner: TossVolumeTriple::default(),
                    institution: triple(snap.institution_net_buy_prev1),
                },
                TossInvestorTradingRecord {
                    date: "2026-11-25".into(),
                    updated_at: None,
                    individual: TossVolumeTriple::default(),
                    foreigner: TossVolumeTriple::default(),
                    institution: triple(snap.institution_net_buy_prev2),
                },
            ],
        })
    }

    /// REST-shape program trades page for a ticker (evaluator input).
    pub fn program_trades_page(&self, symbol: &str) -> Option<TossProgramTradesPage> {
        let snap = self.snapshot(symbol)?;
        let net = snap.program_net_buy;
        Some(TossProgramTradesPage {
            next_until: None,
            records: vec![TossProgramTradeRecord {
                date: "2026-11-27".into(),
                arbitrage: TossVolumeTriple {
                    buy_volume: (net.max(0) as u64).to_string(),
                    sell_volume: ((-net).max(0) as u64).to_string(),
                    net_buy_volume: net.to_string(),
                },
                non_arbitrage: TossVolumeTriple::default(),
            }],
        })
    }

    /// REST-shape short selling page for a ticker (evaluator input).
    pub fn short_selling_page(&self, symbol: &str) -> Option<TossShortSellingPage> {
        let snap = self.snapshot(symbol)?;
        Some(TossShortSellingPage {
            next_until: None,
            records: vec![TossShortSellingRecord {
                date: "2026-11-27".into(),
                short_selling_volume: "100000".into(),
                short_selling_amount: "7000000000".into(),
                short_selling_volume_rate: Some(snap.short_selling_volume_rate.clone()),
            }],
        })
    }

    /// REST-shape candle page for a ticker (evaluator input).
    pub fn candle_page(&self, symbol: &str, count: usize) -> Option<Vec<TossCandle>> {
        let snap = self.snapshot(symbol)?;
        let mut candles = Vec::with_capacity(count);
        for i in 0..count {
            let level = if snap.last_price > snap.vwap {
                snap.vwap - (i as u64) * 100
            } else {
                snap.last_price - (i as u64) * 100
            };
            candles.push(TossCandle {
                timestamp: format!("2026-11-27T09:{:02}:00+09:00", 30 - (i % 30)),
                open_price: level.to_string(),
                high_price: (level + 100).to_string(),
                low_price: (level.saturating_sub(100)).to_string(),
                close_price: level.to_string(),
                volume: "100000".to_string(),
                currency: "KRW".to_string(),
            });
        }
        Some(candles)
    }

    /// REST-shape ranking page (`MARKET_TRADING_AMOUNT`-like) for the feed.
    pub fn ranking_page(&self) -> TossRankingPage {
        let mut rows: Vec<(u64, String)> = self
            .state
            .values()
            .map(|st| {
                let spec = &TICKERS[st.spec_index];
                (spec.base_volume * spec.base_price, spec.symbol.to_string())
            })
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        TossRankingPage {
            ranked_at: Some("2026-11-27T09:30:00+09:00".into()),
            rankings: rows
                .into_iter()
                .enumerate()
                .map(|(i, (_, symbol))| TossRankingItem {
                    rank: i as i64 + 1,
                    symbol,
                    price: None,
                    trading_volume: None,
                    trading_amount: None,
                })
                .collect(),
        }
    }

    /// REST-shape orderbook for a ticker (evaluator input).
    pub fn orderbook(&self, symbol: &str) -> Option<TossOrderbook> {
        let snap = self.snapshot(symbol)?;
        let level = |v: u64, p: u64| TossOrderbookEntry {
            price: p.to_string(),
            volume: v.to_string(),
        };
        Some(TossOrderbook {
            timestamp: Some("2026-11-27T09:30:00+09:00".into()),
            currency: "KRW".into(),
            asks: snap
                .ask_volumes
                .iter()
                .enumerate()
                .map(|(i, v)| level(*v, snap.last_price + (i as u64 + 1) * 100))
                .collect(),
            bids: snap
                .bid_volumes
                .iter()
                .enumerate()
                .map(|(i, v)| level(*v, snap.last_price - (i as u64 + 1) * 100))
                .collect(),
        })
    }
}

impl Default for ShadowFeed {
    fn default() -> Self {
        Self::new()
    }
}

/// Applies clean scenario-specific exchange warnings across all ticker states.
fn apply_scenario_warnings(state: &mut HashMap<String, TickerState>, scenario: ShadowScenario) {
    for st in state.values_mut() {
        st.warnings.clear();
        match scenario {
            ShadowScenario::MineDilutionAlert if TICKERS[st.spec_index].symbol == "003670" => {
                st.warnings.push("DILUTION_MINE".to_string());
            }
            ShadowScenario::GeopoliticalRiskOff
            | ShadowScenario::MacroShock
            | ShadowScenario::HourlyRegimeShift => {
                // VI-style overheat flag visible to C10-10 downstream.
                st.warnings.push("VI".to_string());
            }
            _ => {}
        }
    }
}

/// Deterministic small hash (FNV-1a).
fn hash_str(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_41_tickers() {
        let feed = ShadowFeed::new();
        assert_eq!(feed.symbols().len(), 41);
        assert_eq!(feed.scenario(), ShadowScenario::Normal);
    }

    #[test]
    fn symbols_match_default_embedded_catalog() {
        use std::collections::BTreeSet;

        let feed = ShadowFeed::new();
        let catalog = cockpit_core::Catalog::default_embedded();
        let feed_symbols: BTreeSet<_> = feed.symbols().iter().cloned().collect();
        let catalog_symbols: BTreeSet<_> = catalog
            .all_tickers()
            .iter()
            .map(|meta| meta.ticker.clone())
            .collect();
        assert_eq!(feed_symbols, catalog_symbols);
        assert!(feed_symbols.contains("064350"));
        assert!(feed_symbols.contains("006260"));
        assert!(feed_symbols.contains("017670"));
        assert!(!feed_symbols.contains("051630"));
        assert!(!feed_symbols.contains("051900"));
        assert!(!feed_symbols.contains("032350"));
    }

    #[test]
    fn unknown_scenario_is_rejected() {
        assert!(ShadowFeed::with_scenario("lunar_eclipse").is_none());
        assert!(ShadowFeed::with_scenario("semiconductor_surge").is_some());
    }

    #[test]
    fn snapshots_are_deterministic_per_tick() {
        let mut a = ShadowFeed::new();
        let mut b = ShadowFeed::new();
        let sa = a.next_tick();
        let sb = b.next_tick();
        assert_eq!(sa, sb);
        assert_eq!(sa.len(), 41);
        assert_eq!(sa[0].symbol, "005930");
        assert_eq!(sa[0].tick, 1);
    }

    #[test]
    fn semiconductor_surge_lifts_bid_side_and_volume() {
        let mut normal = ShadowFeed::new();
        let n = normal.next_tick();
        let mut surge = ShadowFeed::with_scenario("semiconductor_surge").unwrap();
        let s = surge.next_tick();
        let n_samsung = n.iter().find(|x| x.symbol == "005930").unwrap();
        let s_samsung = s.iter().find(|x| x.symbol == "005930").unwrap();
        assert!(s_samsung.volume_ratio() > n_samsung.volume_ratio());
        assert!(s_samsung.execution_strength_proxy() > n_samsung.execution_strength_proxy());
    }

    #[test]
    fn tick_scenario_flags_dilution_mine() {
        let mut feed = ShadowFeed::new();
        feed.tick_scenario("mine_dilution_alert").unwrap();
        assert!(feed.tick_scenario("nonsense").is_err());
        let snaps = feed.next_tick();
        let mine = snaps.iter().find(|x| x.symbol == "003670").unwrap();
        assert!(mine.warnings.contains(&"DILUTION_MINE".to_string()));
    }

    #[test]
    fn hourly_regime_shift_differentiates_strong_and_weak() {
        let mut feed = ShadowFeed::with_scenario("hourly_regime_shift").unwrap();
        assert_eq!(feed.scenario(), ShadowScenario::HourlyRegimeShift);

        // Strong names: cumulative rally >= +4.5% with bid-heavy books.
        let mut strong = feed.next_tick();
        for _ in 0..5 {
            strong = feed.next_tick();
        }
        let samsung = strong.iter().find(|s| s.symbol == "005930").unwrap();
        let strong_gain = (samsung.last_price as f64 / samsung.prev_close as f64 - 1.0) * 100.0;
        assert!(
            strong_gain >= 4.5,
            "samsung should rally >= +4.5% (TRIM_PROFIT setup), got {strong_gain:.2}%"
        );
        assert!(
            samsung.execution_strength_proxy() >= 120.0,
            "strong names must lean bid-heavy"
        );
        assert!(samsung.volume_ratio() >= 1.0, "strong names keep volume");

        // Weak names: price fade with ask-heavy books and volume flight.
        let hynix_battery = strong.iter().find(|s| s.symbol == "305540").unwrap();
        let weak_loss =
            (hynix_battery.last_price as f64 / hynix_battery.prev_close as f64 - 1.0) * 100.0;
        assert!(
            weak_loss < 0.0,
            "weak names must fade (DEFEND_WATCH setup), got {weak_loss:.2}%"
        );
        assert!(
            hynix_battery.execution_strength_proxy() < 100.0,
            "weak names must lean ask-heavy"
        );
        assert!(
            hynix_battery.volume_ratio() < 1.0,
            "weak names bleed volume (volume flight)"
        );

        // The two camps must be clearly differentiated.
        assert!(
            samsung.last_price > samsung.prev_close,
            "strong up vs weak down is the scenario point"
        );
        assert!(hynix_battery.last_price < hynix_battery.prev_close);
    }

    #[test]
    fn macro_shock_drops_large_caps_into_cut_loss_zone() {
        let mut feed = ShadowFeed::with_scenario("macro_shock").unwrap();
        assert_eq!(feed.scenario(), ShadowScenario::MacroShock);

        // ~10 ticks compound the -0.25%..-0.45%/tick band into the
        // -3.5%..-4.5% target zone for large caps.
        let mut snaps = feed.next_tick();
        for _ in 0..9 {
            snaps = feed.next_tick();
        }
        let ev = crate::cells::C10CellEvaluator::new();

        // Every name trades ask-heavy; the book proxy confirms sell pressure.
        for snap in &snaps {
            assert!(
                snap.execution_strength_proxy() < 100.0,
                "macro shock must put every book ask-heavy, {} = {:.1}",
                snap.symbol,
                snap.execution_strength_proxy()
            );
        }

        // Large caps sit in the -3.5%..-4.5% window.
        let samsung = snaps.iter().find(|s| s.symbol == "005930").unwrap();
        let kospi = snaps.iter().find(|s| s.symbol == "069500").unwrap();
        for (name, snap) in [("삼성전자", samsung), ("KODEX 200", kospi)] {
            let loss = (snap.last_price as f64 / snap.prev_close as f64 - 1.0) * 100.0;
            assert!(
                (-4.6..=-3.5).contains(&loss),
                "{name} must sit in -3.5%..-4.5% (CUT_LOSS_ALERT/RISK_OFF setup), got {loss:.2}%"
            );
            let sig = ev.evaluate_shadow(snap);
            assert!(
                sig.c10_10_overheat_alert,
                "{name} must keep the risk cell lit (VI flag)"
            );
        }
    }

    #[test]
    fn latest_prices_map_covers_all_41_tickers() {
        let mut feed = ShadowFeed::new();
        feed.next_tick();
        let prices = feed.latest_prices_map();
        assert_eq!(prices.len(), 41);
        for symbol in feed.symbols() {
            let p = prices[symbol];
            assert!(p > 0.0, "{symbol} must carry a positive reference price");
        }
        // The map must track the tick state (not a stale snapshot).
        let samsung_direct = feed.snapshot("005930").unwrap().last_price as f64;
        assert_eq!(prices["005930"], samsung_direct);
    }

    #[test]
    fn reused_shadow_feed_increments_tick_and_resets_warnings_on_scenario_switch() {
        let mut feed = ShadowFeed::new();
        assert_eq!(feed.tick(), 0);

        let s1 = feed.next_tick();
        assert_eq!(feed.tick(), 1);
        assert_eq!(s1[0].tick, 1);

        feed.tick_scenario("macro_shock").unwrap();
        let s2 = feed.next_tick();
        assert_eq!(feed.tick(), 2);
        assert_eq!(s2[0].tick, 2);
        assert_eq!(s2[0].warnings, vec!["VI".to_string()]);

        // Re-entering or switching scenarios must not duplicate or leak stale warnings.
        feed.tick_scenario("macro_shock").unwrap();
        let s3 = feed.next_tick();
        assert_eq!(feed.tick(), 3);
        assert_eq!(s3[0].tick, 3);
        assert_eq!(s3[0].warnings, vec!["VI".to_string()]);

        feed.tick_scenario("normal").unwrap();
        let s4 = feed.next_tick();
        assert_eq!(feed.tick(), 4);
        assert_eq!(s4[0].tick, 4);
        assert!(
            s4.iter().all(|s| s.warnings.is_empty()),
            "switching back to normal must clear scenario warnings"
        );
    }
}
