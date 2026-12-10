use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const POLICY_SEARCH: &str = "trade-search-request-limit";
pub const POLICY_FETCH: &str = "trade-fetch-request-limit";
pub const POLICY_EXCHANGE: &str = "trade-exchange-request-limit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitZone {
    Green,
    Yellow,
    Red,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateLimitSnapshot {
    pub ratio: f64,
    pub blocked_remaining_secs: Option<u64>,
}

impl RateLimitZone {
    pub fn from_ratio(ratio: f64) -> Self {
        let pct = (ratio.clamp(0.0, 1.0) * 100.0).round();
        if pct < 34.0 {
            Self::Green
        } else if pct < 67.0 {
            Self::Yellow
        } else {
            Self::Red
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateLimitBlocked {
    pub wait_secs: u64,
    pub usage_ratio: f64,
}

#[derive(Debug, Clone)]
struct Bucket {
    max_hits: u32,
    period: Duration,
    hits: VecDeque<Instant>,
    server_hits: u32,
    server_updated_at: Option<Instant>,
}

impl Bucket {
    fn new(max_hits: u32, period_secs: u64) -> Self {
        Self {
            max_hits: max_hits.max(1),
            period: Duration::from_secs(period_secs.max(1)),
            hits: VecDeque::new(),
            server_hits: 0,
            server_updated_at: None,
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&oldest) = self.hits.front() {
            if now.duration_since(oldest) >= self.period {
                self.hits.pop_front();
            } else {
                break;
            }
        }
        if let Some(updated_at) = self.server_updated_at
            && now.duration_since(updated_at) >= self.period
        {
            self.server_hits = 0;
            self.server_updated_at = None;
        }
    }

    fn effective_hits(&self) -> u32 {
        (self.hits.len() as u32).max(self.server_hits)
    }

    fn safe_ceiling(&self) -> u32 {
        // Reserve generous headroom so client usage blocks well before GGG's 100% lockout.
        if self.max_hits >= 10 {
            let scaled = ((self.max_hits as f64) * 0.85).floor() as u32;
            scaled.min(self.max_hits - 2).max(1)
        } else if self.max_hits > 1 {
            self.max_hits - 1
        } else {
            1
        }
    }

    fn wait_until_available(&self, now: Instant) -> u64 {
        if let Some(&oldest) = self.hits.front() {
            let elapsed = now.duration_since(oldest);
            if elapsed < self.period {
                return (self.period - elapsed).as_secs().max(1);
            }
        }
        if let Some(updated_at) = self.server_updated_at {
            let elapsed = now.duration_since(updated_at);
            if elapsed < self.period {
                return (self.period - elapsed).as_secs().max(1);
            }
        }
        1
    }

    fn ratio(&self) -> f64 {
        let raw = self.effective_hits() as f64 / self.max_hits as f64;
        raw.clamp(0.0, 1.0)
    }
}

struct LimiterState {
    policies: HashMap<String, Vec<Bucket>>,
    blocked_until: Option<Instant>,
}

pub struct RateLimiter {
    inner: Mutex<LimiterState>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        let mut policies = HashMap::new();
        // Conservative defaults per GGG endpoint policy until server headers arrive.
        policies.insert(
            POLICY_SEARCH.to_string(),
            vec![Bucket::new(5, 10), Bucket::new(15, 60), Bucket::new(30, 300)],
        );
        policies.insert(
            POLICY_FETCH.to_string(),
            vec![Bucket::new(6, 4), Bucket::new(12, 12)],
        );
        policies.insert(
            POLICY_EXCHANGE.to_string(),
            vec![Bucket::new(3, 10), Bucket::new(10, 60), Bucket::new(20, 300)],
        );

        Self {
            inner: Mutex::new(LimiterState {
                policies,
                blocked_until: None,
            }),
        }
    }

    pub fn check_available(&self, policy: &str) -> Result<(), RateLimitBlocked> {
        self.check_available_at(Instant::now(), policy)
    }

    pub fn try_acquire(&self, policy: &str) -> Result<f64, RateLimitBlocked> {
        self.try_acquire_at(Instant::now(), policy)
    }

    fn check_available_at(&self, now: Instant, policy: &str) -> Result<(), RateLimitBlocked> {
        let mut state = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        prune_all(&mut state, now);

        if let Some(until) = state.blocked_until {
            if now < until {
                let wait_secs = (until - now).as_secs().max(1);
                return Err(RateLimitBlocked {
                    wait_secs,
                    usage_ratio: 1.0,
                });
            }
            state.blocked_until = None;
        }

        let mut max_wait = 0u64;
        if let Some(buckets) = state.policies.get(policy) {
            for bucket in buckets {
                if bucket.effective_hits() >= bucket.safe_ceiling() {
                    max_wait = max_wait.max(bucket.wait_until_available(now));
                }
            }
        }

        if max_wait > 0 {
            return Err(RateLimitBlocked {
                wait_secs: max_wait,
                usage_ratio: current_max_ratio(&state),
            });
        }

        Ok(())
    }

    fn try_acquire_at(&self, now: Instant, policy: &str) -> Result<f64, RateLimitBlocked> {
        let mut state = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        prune_all(&mut state, now);

        if let Some(until) = state.blocked_until {
            if now < until {
                let wait_secs = (until - now).as_secs().max(1);
                return Err(RateLimitBlocked {
                    wait_secs,
                    usage_ratio: 1.0,
                });
            }
            state.blocked_until = None;
        }

        let mut max_wait = 0u64;
        if let Some(buckets) = state.policies.get(policy) {
            for bucket in buckets {
                if bucket.effective_hits() >= bucket.safe_ceiling() {
                    max_wait = max_wait.max(bucket.wait_until_available(now));
                }
            }
        }

        if max_wait > 0 {
            return Err(RateLimitBlocked {
                wait_secs: max_wait,
                usage_ratio: current_max_ratio(&state),
            });
        }

        if let Some(buckets) = state.policies.get_mut(policy) {
            for bucket in buckets {
                bucket.hits.push_back(now);
            }
        }

        Ok(current_max_ratio(&state))
    }

    pub fn update_policy_from_headers(
        &self,
        policy: &str,
        rule_headers: &[(&str, &str)],
        retry_after_secs: Option<u64>,
    ) {
        self.update_policy_from_headers_at(Instant::now(), policy, rule_headers, retry_after_secs);
    }

    fn update_policy_from_headers_at(
        &self,
        now: Instant,
        policy: &str,
        rule_headers: &[(&str, &str)],
        retry_after_secs: Option<u64>,
    ) {
        let mut state = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        if let Some(secs) = retry_after_secs.filter(|&s| s > 0) {
            let until = now + Duration::from_secs(secs);
            state.blocked_until = Some(
                state
                    .blocked_until
                    .map_or(until, |existing| existing.max(until)),
            );
        }

        let mut parsed_pairs = Vec::new();
        for &(limit_hdr, state_hdr) in rule_headers {
            let limits = parse_rate_limit_tuples(limit_hdr);
            let states = parse_rate_limit_tuples(state_hdr);
            for (idx, limit_tuple) in limits.into_iter().enumerate() {
                parsed_pairs.push((limit_tuple, states.get(idx).copied()));
            }
        }

        if parsed_pairs.is_empty() {
            return;
        }

        let existing_buckets = state.policies.get(policy).cloned().unwrap_or_default();
        let mut next_buckets = Vec::with_capacity(parsed_pairs.len());

        for ((max_hits, period_secs, _penalty), state_tuple) in parsed_pairs {
            let mut bucket = existing_buckets
                .iter()
                .find(|b| b.period.as_secs() == period_secs && b.max_hits == max_hits)
                .cloned()
                .unwrap_or_else(|| Bucket::new(max_hits, period_secs));
            bucket.prune(now);

            if let Some((server_hits, _, penalty_active)) = state_tuple {
                bucket.server_hits = server_hits;
                bucket.server_updated_at = Some(now);
                if penalty_active > 0 {
                    let until = now + Duration::from_secs(penalty_active);
                    state.blocked_until = Some(
                        state
                            .blocked_until
                            .map_or(until, |existing| existing.max(until)),
                    );
                }
            }
            next_buckets.push(bucket);
        }

        state.policies.insert(policy.to_string(), next_buckets);
    }

    pub fn snapshot(&self) -> RateLimitSnapshot {
        self.snapshot_at(Instant::now())
    }

    fn snapshot_at(&self, now: Instant) -> RateLimitSnapshot {
        let mut state = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        prune_all(&mut state, now);
        if let Some(until) = state.blocked_until {
            if now < until {
                let remaining = (until - now).as_secs().max(1);
                return RateLimitSnapshot {
                    ratio: 1.0,
                    blocked_remaining_secs: Some(remaining),
                };
            }
            state.blocked_until = None;
        }
        RateLimitSnapshot {
            ratio: current_max_ratio(&state),
            blocked_remaining_secs: None,
        }
    }
}

fn prune_all(state: &mut LimiterState, now: Instant) {
    for buckets in state.policies.values_mut() {
        for bucket in buckets {
            bucket.prune(now);
        }
    }
}

fn current_max_ratio(state: &LimiterState) -> f64 {
    state
        .policies
        .values()
        .flatten()
        .map(Bucket::ratio)
        .fold(0.0f64, f64::max)
        .clamp(0.0, 1.0)
}

pub fn parse_rate_limit_tuples(header: &str) -> Vec<(u32, u64, u64)> {
    header
        .split(',')
        .filter_map(|part| {
            let mut nums = part.trim().split(':');
            let hits = nums.next()?.trim().parse::<u32>().ok()?;
            let period = nums.next()?.trim().parse::<u64>().ok()?;
            let penalty = nums.next()?.trim().parse::<u64>().ok()?;
            Some((hits, period, penalty))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_thresholds_match_gruvbox_spec() {
        assert_eq!(RateLimitZone::from_ratio(0.0), RateLimitZone::Green);
        assert_eq!(RateLimitZone::from_ratio(0.33), RateLimitZone::Green);
        assert_eq!(RateLimitZone::from_ratio(0.34), RateLimitZone::Yellow);
        assert_eq!(RateLimitZone::from_ratio(0.66), RateLimitZone::Yellow);
        assert_eq!(RateLimitZone::from_ratio(0.67), RateLimitZone::Red);
        assert_eq!(RateLimitZone::from_ratio(0.99), RateLimitZone::Red);
        assert_eq!(RateLimitZone::from_ratio(1.50), RateLimitZone::Red);
    }

    #[test]
    fn never_reaches_100_percent_and_blocks_before_limit() {
        let limiter = RateLimiter::new();
        let start = Instant::now();

        for _ in 0..4 {
            let res = limiter.try_acquire_at(start, POLICY_SEARCH);
            assert!(res.is_ok());
            if let Ok(ratio) = res {
                assert!(ratio < 1.0);
            }
        }

        let blocked = limiter.try_acquire_at(start, POLICY_SEARCH);
        assert!(blocked.is_err());
        assert!(limiter.snapshot_at(start).ratio < 1.0);

        let later = start + Duration::from_secs(11);
        assert!(limiter.try_acquire_at(later, POLICY_SEARCH).is_ok());
    }

    #[test]
    fn snapshot_reports_100_percent_and_countdown_when_locked_out() {
        let limiter = RateLimiter::new();
        let start = Instant::now();

        limiter.update_policy_from_headers_at(start, POLICY_SEARCH, &[], Some(120));
        let snap = limiter.snapshot_at(start);
        assert_eq!(snap.ratio, 1.0);
        assert_eq!(snap.blocked_remaining_secs, Some(120));
    }

    #[test]
    fn fetch_headers_do_not_overwrite_search_buckets() {
        let limiter = RateLimiter::new();
        let start = Instant::now();

        limiter.update_policy_from_headers_at(
            start,
            POLICY_SEARCH,
            &[("5:10:60,15:60:120,30:300:600", "2:10:0,14:60:0,29:300:0")],
            None,
        );
        limiter.update_policy_from_headers_at(
            start,
            POLICY_FETCH,
            &[("12:4:60,16:12:60", "1:4:0,1:12:0")],
            None,
        );

        // Search is at 29/30 (96.6%), so search must be blocked and bar must show high usage.
        assert!(limiter.try_acquire_at(start, POLICY_SEARCH).is_err());
        assert!(limiter.snapshot_at(start).ratio > 0.90);
    }

    #[test]
    fn parses_ggg_rate_limit_headers() {
        let parsed = parse_rate_limit_tuples("5:10:60,15:60:120");
        assert_eq!(parsed, vec![(5, 10, 60), (15, 60, 120)]);
    }
}
