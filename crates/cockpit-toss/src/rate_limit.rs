//! Read-only REST rate limiting: 70% soft limits per group + 429 backoff.
//!
//! The spec (`config/toss_rate_limits.json`) publishes per-group TPS. This
//! limiter throttles at 70% of each group's TPS (soft limit, pre-emptive
//! throttle before the hard ceiling) and applies `Retry-After`-aware
//! exponential backoff (`1s -> 2s -> 4s`) on `429 Too Many Requests`.
//!
//! Only read-only groups are modeled; order groups (`ORDER`,
//! `ORDER_HISTORY`, `ORDER_INFO`, `CONDITIONAL_ORDER`,
//! `CONDITIONAL_ORDER_HISTORY`, `TRANSACTION`) are intentionally absent.

use std::collections::HashMap;
use std::time::Duration;

/// READ-ONLY rate-limit groups with their spec TPS and 70% soft limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateGroup {
    /// `POST /oauth2/token` (5 TPS -> 3.5).
    Auth,
    /// `/api/v1/prices`, `/orderbook`, `/trades`, `/price-limits` (15 -> 10.5).
    MarketData,
    /// `/api/v1/candles` (20 -> 14).
    MarketDataChart,
    /// `/api/v1/stocks`, `/stocks/{symbol}/warnings` (5 -> 3.5).
    Stock,
    /// investor-trading / program-trades / short-selling trends (10 -> 7).
    StockTradingTrend,
    /// exchange-rate, market-calendar (3 -> 2.1).
    MarketInfo,
    /// `/api/v1/rankings*` (5 -> 3.5).
    Ranking,
    /// `/api/v1/market-indicators/*` (10 -> 7).
    MarketIndicator,
    /// `/api/v1/sectors` (5 -> 3.5).
    Sector,
    /// `/api/v1/sectors/rankings` (5 -> 3.5).
    SectorRanking,
    /// `/api/v1/accounts` (1 -> 0.7).
    Account,
    /// `/api/v1/holdings` (5 -> 3.5).
    Asset,
}

impl RateGroup {
    /// All read-only groups.
    pub const ALL: &'static [RateGroup] = &[
        Self::Auth,
        Self::MarketData,
        Self::MarketDataChart,
        Self::Stock,
        Self::StockTradingTrend,
        Self::MarketInfo,
        Self::Ranking,
        Self::MarketIndicator,
        Self::Sector,
        Self::SectorRanking,
        Self::Account,
        Self::Asset,
    ];

    /// Spec-published TPS for the group.
    pub fn spec_tps(self) -> f64 {
        match self {
            Self::Auth => 5.0,
            Self::MarketData => 15.0,
            Self::MarketDataChart => 20.0,
            Self::Stock => 5.0,
            Self::StockTradingTrend => 10.0,
            Self::MarketInfo => 3.0,
            Self::Ranking => 5.0,
            Self::MarketIndicator => 10.0,
            Self::Sector => 5.0,
            Self::SectorRanking => 5.0,
            Self::Account => 1.0,
            Self::Asset => 5.0,
        }
    }

    /// 70% soft limit of the spec TPS.
    pub fn soft_limit_tps(self) -> f64 {
        self.spec_tps() * 0.7
    }
}

/// A millisecond-anchored sliding-window soft limiter per group.
///
/// `acquire(group, now_ms)` admits a call only if fewer than the soft-limit
/// budget was used inside the trailing 1-second window; otherwise it returns
/// the delay until admission.
#[derive(Debug, Default)]
pub struct TossRateLimiter {
    /// admitted (now_ms) per group, kept sparse per second bucket.
    windows: HashMap<RateGroup, Vec<u128>>,
}

impl TossRateLimiter {
    /// Creates an empty limiter (all groups start with no usage).
    pub fn new() -> Self {
        Self::default()
    }

    /// Admits a call for `group` at `now_ms` (milliseconds).
    ///
    /// Returns `Ok(())` when allowed, or `Err(delay)` to sleep before the
    /// next attempt (the trailing window has room again).
    pub fn acquire(&mut self, group: RateGroup, now_ms: u128) -> Result<(), Duration> {
        let window = self.windows.entry(group).or_default();
        let horizon = now_ms.saturating_sub(1_000);
        window.retain(|&t| t > horizon);

        let budget = group.soft_limit_tps();
        // Whole-number capacity inside one second (at least 1 so that a
        // 0.7 TPS group still admits a burst of 1).
        let capacity = budget.floor().max(1.0) as usize;
        if window.len() < capacity {
            window.push(now_ms);
            return Ok(());
        }
        // Oldest admitted entry inside the window must age out first.
        let oldest = window.first().copied().unwrap_or(now_ms);
        let wait = oldest + 1_000 - now_ms;
        Err(Duration::from_millis(wait.max(1) as u64))
    }

    /// Convenience wrapper using the real clock.
    pub fn acquire_now(&mut self, group: RateGroup) -> Result<(), Duration> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        self.acquire(group, now)
    }

    /// Number of admissions currently inside the trailing window.
    pub fn usage(&mut self, group: RateGroup, now_ms: u128) -> usize {
        let window = self.windows.entry(group).or_default();
        let horizon = now_ms.saturating_sub(1_000);
        window.retain(|&t| t > horizon);
        window.len()
    }
}

/// Backoff planner for `429 Too Many Requests`.
///
/// Honors a server `Retry-After` header when present; otherwise applies the
/// exponential ladder `1s -> 2s -> 4s` (capped at 4s thereafter).
#[derive(Debug, Clone, Default)]
pub struct Backoff429 {
    attempt: u32,
}

impl Backoff429 {
    /// Maximum automatic retries before surfacing [`crate::error::TossError::RateLimited`].
    pub const MAX_RETRIES: u32 = 3;

    /// Attempts consumed so far.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Next delay: server advice wins, else the 1s/2s/4s ladder.
    pub fn next_delay(&mut self, retry_after: Option<u64>) -> Duration {
        let d = match retry_after {
            Some(secs) => Duration::from_secs(secs.max(1)),
            None => Duration::from_secs(1 << self.attempt.min(2)),
        };
        self.attempt = self.attempt.saturating_add(1);
        d
    }

    /// Whether another retry is allowed after `MAX_RETRIES` attempts.
    pub fn can_retry(&self) -> bool {
        self.attempt < Self::MAX_RETRIES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_limits_are_70_percent() {
        assert!((RateGroup::Auth.soft_limit_tps() - 3.5).abs() < 1e-9);
        assert!((RateGroup::MarketData.soft_limit_tps() - 10.5).abs() < 1e-9);
        assert!((RateGroup::MarketDataChart.soft_limit_tps() - 14.0).abs() < 1e-9);
        assert!((RateGroup::Stock.soft_limit_tps() - 3.5).abs() < 1e-9);
        assert!((RateGroup::StockTradingTrend.soft_limit_tps() - 7.0).abs() < 1e-9);
        assert!((RateGroup::MarketInfo.soft_limit_tps() - 2.1).abs() < 1e-9);
        assert!((RateGroup::Ranking.soft_limit_tps() - 3.5).abs() < 1e-9);
        assert!((RateGroup::MarketIndicator.soft_limit_tps() - 7.0).abs() < 1e-9);
        assert!((RateGroup::Sector.soft_limit_tps() - 3.5).abs() < 1e-9);
        assert!((RateGroup::SectorRanking.soft_limit_tps() - 3.5).abs() < 1e-9);
        assert!((RateGroup::Account.soft_limit_tps() - 0.7).abs() < 1e-9);
        assert!((RateGroup::Asset.soft_limit_tps() - 3.5).abs() < 1e-9);
    }

    #[test]
    fn soft_limit_admits_burst_then_throttles() {
        let mut rl = TossRateLimiter::new();
        // STOCK 3.5 TPS -> floor capacity 3 per rolling second.
        for i in 0..3 {
            assert!(rl.acquire(RateGroup::Stock, 1_000 + i).is_ok(), "call {i}");
        }
        let d = rl
            .acquire(RateGroup::Stock, 1_003)
            .expect_err("4th call must throttle");
        assert!(d.as_millis() >= 900 && d.as_millis() <= 1_100);
        // After the window rolls past the first admission, a slot opens.
        assert!(rl.acquire(RateGroup::Stock, 2_100).is_ok());
    }

    #[test]
    fn account_group_admits_one_per_second() {
        let mut rl = TossRateLimiter::new();
        assert!(rl.acquire(RateGroup::Account, 5_000).is_ok());
        assert!(rl.acquire(RateGroup::Account, 5_100).is_err());
        assert!(rl.acquire(RateGroup::Account, 6_050).is_ok());
    }

    #[test]
    fn backoff_honors_retry_after() {
        let mut b = Backoff429::default();
        assert_eq!(b.next_delay(Some(7)), Duration::from_secs(7));
    }

    #[test]
    fn backoff_ladder_is_1s_2s_4s() {
        let mut b = Backoff429::default();
        assert_eq!(b.next_delay(None), Duration::from_secs(1));
        assert_eq!(b.next_delay(None), Duration::from_secs(2));
        assert_eq!(b.next_delay(None), Duration::from_secs(4));
        // Capped at 4s beyond the ladder.
        assert_eq!(b.next_delay(None), Duration::from_secs(4));
    }

    #[test]
    fn backoff_retry_budget() {
        let mut b = Backoff429::default();
        assert!(b.can_retry());
        b.next_delay(None);
        assert!(b.can_retry());
        b.next_delay(None);
        assert!(b.can_retry());
        b.next_delay(None);
        assert!(!b.can_retry());
    }
}
