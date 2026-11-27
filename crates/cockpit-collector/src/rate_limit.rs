//! Per-source token-bucket rate limiters.
//!
//! Each connector spec declares `token_bucket_per_min`; the limiter refills
//! tokens proportionally over time and refuses (`Throttled`) or delays
//! requests beyond the budget, protecting DART-style daily quotas and
//! avoiding 429s on public feeds.

use std::collections::HashMap;
use std::time::Duration;

/// Decision returned by a token-bucket check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitDecision {
    /// A token was consumed; the request may proceed.
    Allowed,
    /// No token available; retry after the given delay.
    Throttled(Duration),
}

/// Configuration for one token bucket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenBucketConfig {
    /// Maximum burst size (= bucket capacity).
    pub capacity: f64,
    /// Steady-state refill rate (tokens per second).
    pub refill_per_sec: f64,
    /// Initial token count (defaults to capacity).
    pub initial_tokens: f64,
}

impl TokenBucketConfig {
    /// Builds a config from a `token_bucket_per_min` spec value.
    ///
    /// Capacity equals the per-minute budget (burst = one minute's worth),
    /// clamped to at least 1 so a 0-value spec does not deadlock; use
    /// [`TokenBucketConfig::disabled`] semantics via capacity for that.
    pub fn per_minute(per_min: f64) -> Self {
        let per_min = if per_min.is_finite() && per_min > 0.0 {
            per_min
        } else {
            1.0
        };
        Self {
            capacity: per_min,
            refill_per_sec: per_min / 60.0,
            initial_tokens: per_min,
        }
    }
}

/// A single token bucket.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    config: TokenBucketConfig,
    tokens: f64,
    last_refill_ms: u64,
}

impl TokenBucket {
    /// Creates a bucket from a config, starting at `initial_tokens`.
    pub fn new(config: TokenBucketConfig) -> Self {
        let tokens = config.initial_tokens.min(config.capacity);
        Self {
            config,
            tokens,
            last_refill_ms: 0,
        }
    }

    /// Remaining tokens (for tests/monitoring).
    pub fn tokens(&self) -> f64 {
        self.tokens
    }

    /// Refills proportionally for the elapsed time since the last call.
    pub fn refill(&mut self, now_ms: u64) {
        let elapsed_ms = now_ms.saturating_sub(self.last_refill_ms) as f64;
        self.tokens = (self.tokens + elapsed_ms / 1000.0 * self.config.refill_per_sec)
            .min(self.config.capacity);
        self.last_refill_ms = now_ms;
    }

    /// Tries to consume one token at `now_ms`.
    pub fn try_acquire(&mut self, now_ms: u64) -> RateLimitDecision {
        self.refill(now_ms);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            RateLimitDecision::Allowed
        } else {
            // Time until one token refills.
            let need_ms = (1.0 - self.tokens).max(0.0) / self.config.refill_per_sec * 1000.0;
            RateLimitDecision::Throttled(Duration::from_millis(need_ms.ceil() as u64))
        }
    }
}

/// Per-source (site_id) rate limiter holding one bucket per source.
#[derive(Debug, Default)]
pub struct RateLimiter {
    buckets: HashMap<String, TokenBucket>,
    default_per_min: f64,
}

impl RateLimiter {
    /// Creates a limiter with a default per-minute budget for unknown sources.
    pub fn new(default_per_min: f64) -> Self {
        Self {
            buckets: HashMap::new(),
            default_per_min,
        }
    }

    /// Registers (or resets) the bucket for a source.
    pub fn register(&mut self, site_id: impl Into<String>, per_min: f64) {
        self.buckets.insert(
            site_id.into(),
            TokenBucket::new(TokenBucketConfig::per_minute(per_min)),
        );
    }

    /// Whether a bucket exists for a source.
    pub fn has_bucket(&self, site_id: &str) -> bool {
        self.buckets.contains_key(site_id)
    }

    /// Read-only remaining-token probe for a source (`None` when the source
    /// has no registered bucket). Does not consume tokens or mutate state.
    ///
    /// Note: tokens refill continuously, so the value is a snapshot at the
    /// last `try_acquire`/`register` point (no clock interpolation here).
    pub fn remaining_tokens(&self, site_id: &str) -> Option<f64> {
        self.buckets.get(site_id).map(|b| b.tokens())
    }

    /// Tries to consume one token for `site_id` at `now_ms`.
    ///
    /// Unknown sources get a bucket with the default budget.
    pub fn try_acquire(&mut self, site_id: &str, now_ms: u64) -> RateLimitDecision {
        if !self.buckets.contains_key(site_id) {
            self.register(site_id, self.default_per_min);
        }
        self.buckets
            .get_mut(site_id)
            .expect("bucket just registered")
            .try_acquire(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_minute_config_sets_capacity_and_refill() {
        let c = TokenBucketConfig::per_minute(60.0);
        assert_eq!(c.capacity, 60.0);
        assert!((c.refill_per_sec - 1.0).abs() < 1e-9);
        // Zero/negative falls back to 1/min.
        let c = TokenBucketConfig::per_minute(0.0);
        assert_eq!(c.capacity, 1.0);
    }

    #[test]
    fn burst_is_allowed_then_throttled() {
        // 1 per minute: exactly one token available.
        let mut b = TokenBucket::new(TokenBucketConfig::per_minute(1.0));
        assert_eq!(b.try_acquire(0), RateLimitDecision::Allowed);
        match b.try_acquire(0) {
            RateLimitDecision::Throttled(d) => {
                // Need a full minute for one token.
                assert!(d >= Duration::from_secs(59));
            }
            other => panic!("expected throttled, got {other:?}"),
        }
    }

    #[test]
    fn tokens_refill_over_time() {
        let mut b = TokenBucket::new(TokenBucketConfig::per_minute(60.0));
        // Burn the burst.
        for _ in 0..60 {
            assert_eq!(b.try_acquire(0), RateLimitDecision::Allowed);
        }
        // 1 token/sec refill: after 2s exactly 2 tokens are available.
        assert_eq!(b.try_acquire(2_000), RateLimitDecision::Allowed);
        assert_eq!(b.try_acquire(2_000), RateLimitDecision::Allowed);
        // Same instant again -> empty -> throttled, needs ~1s for one token.
        match b.try_acquire(2_000) {
            RateLimitDecision::Throttled(d) => assert!(d.as_millis() >= 900),
            other => panic!("expected throttled, got {other:?}"),
        }
        // After a long idle, the bucket refills (capped at capacity=60).
        assert_eq!(b.try_acquire(10 * 60 * 1_000), RateLimitDecision::Allowed);
        // Remaining tokens ~ capacity - 1 (this acquire consumed one).
        assert!((b.tokens() - 59.0).abs() < 1e-6);
    }

    #[test]
    fn rate_limiter_is_per_source() {
        let mut rl = RateLimiter::new(1.0);
        rl.register("fred", 2.0);
        assert_eq!(rl.try_acquire("fred", 0), RateLimitDecision::Allowed);
        assert_eq!(rl.try_acquire("fred", 0), RateLimitDecision::Allowed);
        assert!(matches!(
            rl.try_acquire("fred", 0),
            RateLimitDecision::Throttled(_)
        ));
        // Other sources have their own buckets.
        assert_eq!(rl.try_acquire("openfda", 0), RateLimitDecision::Allowed);
        assert!(rl.has_bucket("openfda"));
        assert!(rl.has_bucket("fred"));
        assert!(!rl.has_bucket("unknown"));
    }

    #[test]
    fn clock_going_backwards_does_not_panic_or_overfill() {
        let mut b = TokenBucket::new(TokenBucketConfig::per_minute(1.0));
        assert_eq!(b.try_acquire(5_000), RateLimitDecision::Allowed);
        // now < last_refill: saturating subtraction keeps it calm.
        assert!(matches!(
            b.try_acquire(1_000),
            RateLimitDecision::Throttled(_)
        ));
        assert!(b.tokens() < 1.0);
    }

    #[test]
    fn remaining_tokens_reports_snapshot_or_none() {
        let mut rl = RateLimiter::new(1.0);
        // Unregistered source -> None.
        assert_eq!(rl.remaining_tokens("ghost"), None);
        // Registered source starts at capacity.
        rl.register("fred", 10.0);
        let before = rl.remaining_tokens("fred").unwrap();
        assert!((before - 10.0).abs() < 1e-9, "{before}");
        // Consuming tokens drains the snapshot.
        assert_eq!(rl.try_acquire("fred", 0), RateLimitDecision::Allowed);
        assert_eq!(rl.try_acquire("fred", 0), RateLimitDecision::Allowed);
        let after = rl.remaining_tokens("fred").unwrap();
        assert!((after - 8.0).abs() < 1e-9, "{after}");
        // The probe never consumes: two reads agree.
        assert_eq!(rl.remaining_tokens("fred"), Some(after));
    }
}
