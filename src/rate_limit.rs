use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::warn;

pub const POLICY_SEARCH: &str = "trade-search-request-limit";
pub const POLICY_FETCH: &str = "trade-fetch-request-limit";
pub const POLICY_EXCHANGE: &str = "trade-exchange-request-limit";
const POLICY_EDGE_GUARD: &str = "cloudflare-edge-guard";
const POLICY_ICON_PRELOAD: &str = "internal-icon-preload";
const ICON_PRELOAD_MAX_OVERALL_RATIO: f64 = 0.35;
const STATE_FILE_NAME: &str = "rate_limit_state.json";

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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRateLimitState {
    #[serde(default)]
    blocked_until_unix_ms: Option<u64>,
    #[serde(default)]
    policies: HashMap<String, Vec<PersistedBucket>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedBucket {
    max_hits: u32,
    period_secs: u64,
    #[serde(default)]
    hits_unix_ms: Vec<u64>,
    #[serde(default)]
    server_hits: u32,
    #[serde(default)]
    server_updated_at_unix_ms: Option<u64>,
}

pub fn default_state_path() -> Option<PathBuf> {
    if let Some(xdg_cache) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(
            PathBuf::from(xdg_cache)
                .join("path-of-hypr")
                .join(STATE_FILE_NAME),
        );
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join(".cache")
                .join("path-of-hypr")
                .join(STATE_FILE_NAME)
        })
}

struct LimiterState {
    policies: HashMap<String, Vec<Bucket>>,
    blocked_until: Option<Instant>,
}

pub struct RateLimiter {
    inner: Mutex<LimiterState>,
    state_path: Option<PathBuf>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(default_limiter_state()),
            state_path: None,
        }
    }

    pub fn with_persistence(path: PathBuf) -> Self {
        let mut state = default_limiter_state();
        if let Some(loaded) = load_persisted_state(&path, Instant::now(), unix_now_ms()) {
            state = loaded;
        }
        Self {
            inner: Mutex::new(state),
            state_path: Some(path),
        }
    }

    pub fn check_available(&self, policy: &str) -> Result<(), RateLimitBlocked> {
        self.check_available_at(Instant::now(), policy)
    }

    pub fn try_acquire(&self, policy: &str) -> Result<f64, RateLimitBlocked> {
        self.try_acquire_at(Instant::now(), policy)
    }

    /// Strict internal budget for cosmetic background icon preloads so rapid overlay opens
    /// can never push GGG API usage out of the Green zone or trip edge burst limits.
    pub fn try_acquire_icon_preload(&self) -> bool {
        self.try_acquire_icon_preload_at(Instant::now())
    }

    fn try_acquire_icon_preload_at(&self, now: Instant) -> bool {
        let mut state = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        prune_all(&mut state, now);

        if let Some(until) = state.blocked_until {
            if now < until {
                return false;
            }
            state.blocked_until = None;
        }

        if current_max_ratio(&state) >= ICON_PRELOAD_MAX_OVERALL_RATIO {
            return false;
        }

        if let Some(buckets) = state.policies.get(POLICY_ICON_PRELOAD) {
            for bucket in buckets {
                if bucket.effective_hits() >= bucket.max_hits {
                    return false;
                }
            }
        }

        if let Some(buckets) = state.policies.get_mut(POLICY_ICON_PRELOAD) {
            for bucket in buckets {
                bucket.hits.push_back(now);
            }
        }

        self.persist_state(&state, now);
        true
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
        for check_policy in [policy, POLICY_EDGE_GUARD] {
            if let Some(buckets) = state.policies.get(check_policy) {
                for bucket in buckets {
                    if bucket.effective_hits() >= bucket.safe_ceiling() {
                        max_wait = max_wait.max(bucket.wait_until_available(now));
                    }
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
        for check_policy in [policy, POLICY_EDGE_GUARD] {
            if let Some(buckets) = state.policies.get(check_policy) {
                for bucket in buckets {
                    if bucket.effective_hits() >= bucket.safe_ceiling() {
                        max_wait = max_wait.max(bucket.wait_until_available(now));
                    }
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
        if policy != POLICY_EDGE_GUARD
            && let Some(buckets) = state.policies.get_mut(POLICY_EDGE_GUARD)
        {
            for bucket in buckets {
                bucket.hits.push_back(now);
            }
        }

        let ratio = current_max_ratio(&state);
        self.persist_state(&state, now);
        Ok(ratio)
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
            if retry_after_secs.is_some_and(|s| s > 0) {
                prune_all(&mut state, now);
                self.persist_state(&state, now);
            }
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
        prune_all(&mut state, now);
        self.persist_state(&state, now);
    }

    fn persist_state(&self, state: &LimiterState, now: Instant) {
        let Some(path) = &self.state_path else {
            return;
        };
        let persisted = serialize_state(state, now, unix_now_ms());
        if let Err(err) = save_persisted_state(path, &persisted) {
            warn!(error = %err, path = %path.display(), "failed to persist rate limit state");
        }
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

fn default_limiter_state() -> LimiterState {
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
    // Cloudflare WAF in front of pathofexile.com trips a 600s 429 around ~27-31 unauthenticated
    // requests per 5-10 minutes; this guard caps total Trade API traffic safely below that edge.
    policies.insert(
        POLICY_EDGE_GUARD.to_string(),
        vec![Bucket::new(22, 300), Bucket::new(28, 600)],
    );
    // Internal-only pacing for cosmetic icon preloads: max 1/6s, 4/min, 8/5min.
    policies.insert(
        POLICY_ICON_PRELOAD.to_string(),
        vec![Bucket::new(1, 6), Bucket::new(4, 60), Bucket::new(8, 300)],
    );
    LimiterState {
        policies,
        blocked_until: None,
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn serialize_state(state: &LimiterState, now: Instant, now_unix_ms: u64) -> PersistedRateLimitState {
    let blocked_until_unix_ms = state.blocked_until.and_then(|until| {
        if until > now {
            Some(now_unix_ms.saturating_add(until.duration_since(now).as_millis() as u64))
        } else {
            None
        }
    });

    let mut policies = HashMap::with_capacity(state.policies.len());
    for (policy, buckets) in &state.policies {
        let serialized_buckets: Vec<PersistedBucket> = buckets
            .iter()
            .map(|b| {
                let period_ms = b.period.as_millis() as u64;
                let hits_unix_ms: Vec<u64> = b
                    .hits
                    .iter()
                    .filter_map(|&ts| {
                        let age_ms = now.saturating_duration_since(ts).as_millis() as u64;
                        if age_ms < period_ms {
                            Some(now_unix_ms.saturating_sub(age_ms))
                        } else {
                            None
                        }
                    })
                    .collect();

                let (server_hits, server_updated_at_unix_ms) = match b.server_updated_at {
                    Some(ts) => {
                        let age_ms = now.saturating_duration_since(ts).as_millis() as u64;
                        if age_ms < period_ms && b.server_hits > 0 {
                            (b.server_hits, Some(now_unix_ms.saturating_sub(age_ms)))
                        } else {
                            (0, None)
                        }
                    }
                    None => (0, None),
                };

                PersistedBucket {
                    max_hits: b.max_hits,
                    period_secs: b.period.as_secs(),
                    hits_unix_ms,
                    server_hits,
                    server_updated_at_unix_ms,
                }
            })
            .collect();
        policies.insert(policy.clone(), serialized_buckets);
    }

    PersistedRateLimitState {
        blocked_until_unix_ms,
        policies,
    }
}

fn save_persisted_state(path: &Path, state: &PersistedRateLimitState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(state).map_err(std::io::Error::other)?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json)?;
    fs::rename(&tmp_path, path)
}

fn load_persisted_state(path: &Path, now: Instant, now_unix_ms: u64) -> Option<LimiterState> {
    let raw = fs::read_to_string(path).ok()?;
    let persisted: PersistedRateLimitState = serde_json::from_str(&raw).ok()?;
    let mut state = default_limiter_state();

    if let Some(until_ms) = persisted.blocked_until_unix_ms
        && until_ms > now_unix_ms
    {
        state.blocked_until = Some(now + Duration::from_millis(until_ms - now_unix_ms));
    }

    for (policy, persisted_buckets) in persisted.policies {
        if persisted_buckets.is_empty() {
            continue;
        }
        let mut restored = Vec::with_capacity(persisted_buckets.len());
        for pb in persisted_buckets {
            let mut bucket = Bucket::new(pb.max_hits, pb.period_secs);
            let period_ms = bucket.period.as_millis() as u64;

            for hit_ms in pb.hits_unix_ms {
                let age_ms = now_unix_ms.saturating_sub(hit_ms);
                if age_ms < period_ms
                    && let Some(ts) = now.checked_sub(Duration::from_millis(age_ms))
                {
                    bucket.hits.push_back(ts);
                }
            }

            if let Some(updated_ms) = pb.server_updated_at_unix_ms {
                let age_ms = now_unix_ms.saturating_sub(updated_ms);
                if age_ms < period_ms
                    && pb.server_hits > 0
                    && let Some(ts) = now.checked_sub(Duration::from_millis(age_ms))
                {
                    bucket.server_hits = pb.server_hits;
                    bucket.server_updated_at = Some(ts);
                }
            }

            restored.push(bucket);
        }
        state.policies.insert(policy, restored);
    }

    prune_all(&mut state, now);
    Some(state)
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
        .iter()
        .filter(|(policy, _)| policy.as_str() != POLICY_ICON_PRELOAD)
        .flat_map(|(_, buckets)| buckets.iter())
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

    #[test]
    fn persists_active_usage_and_prunes_expired_entries_across_restarts() {
        let path = env::temp_dir().join(format!(
            "path_of_hypr_rl_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);

        let limiter = RateLimiter::with_persistence(path.clone());
        limiter.update_policy_from_headers(
            POLICY_SEARCH,
            &[("5:10:60,30:300:600", "2:10:0,20:300:0")],
            Some(90),
        );

        let reloaded = RateLimiter::with_persistence(path.clone());
        let snap = reloaded.snapshot();
        assert_eq!(snap.ratio, 1.0);
        assert!(snap.blocked_remaining_secs.is_some_and(|s| s >= 85 && s <= 90));

        // Verify an expired persisted file prunes back to 0% on reload.
        let expired = PersistedRateLimitState {
            blocked_until_unix_ms: Some(1),
            policies: HashMap::from([(
                POLICY_SEARCH.to_string(),
                vec![PersistedBucket {
                    max_hits: 30,
                    period_secs: 300,
                    hits_unix_ms: vec![1, 2, 3],
                    server_hits: 25,
                    server_updated_at_unix_ms: Some(1),
                }],
            )]),
        };
        save_persisted_state(&path, &expired).expect("write expired state");
        let after_expiry = RateLimiter::with_persistence(path.clone());
        let expired_snap = after_expiry.snapshot();
        assert_eq!(expired_snap.ratio, 0.0);
        assert_eq!(expired_snap.blocked_remaining_secs, None);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn internal_icon_preload_enforces_spacing_and_green_zone_guard() {
        let limiter = RateLimiter::new();
        let start = Instant::now();

        // First preload allowed; immediate second blocked by 1/6s spacing.
        assert!(limiter.try_acquire_icon_preload_at(start));
        assert!(!limiter.try_acquire_icon_preload_at(start + Duration::from_secs(2)));
        // Internal preload hits must not inflate the user-facing GGG rate limit bar.
        assert_eq!(limiter.snapshot_at(start).ratio, 0.0);

        // After 6s, allowed again up to 4/min.
        assert!(limiter.try_acquire_icon_preload_at(start + Duration::from_secs(7)));
        assert!(limiter.try_acquire_icon_preload_at(start + Duration::from_secs(14)));
        assert!(limiter.try_acquire_icon_preload_at(start + Duration::from_secs(21)));
        assert!(!limiter.try_acquire_icon_preload_at(start + Duration::from_secs(28)));

        // If GGG usage reaches >= 35%, icon preloads are paused immediately.
        let later = start + Duration::from_secs(90);
        limiter.update_policy_from_headers_at(
            later,
            POLICY_SEARCH,
            &[("30:300:600", "11:300:0")],
            None,
        );
        assert!(!limiter.try_acquire_icon_preload_at(later));
    }

    #[test]
    fn cloudflare_edge_guard_caps_combined_search_and_fetch_traffic() {
        let limiter = RateLimiter::new();
        let mut t = Instant::now();

        // 9 search+fetch pairs = 18 total API requests within 5 minutes (safe ceiling of 22).
        for _ in 0..9 {
            assert!(limiter.try_acquire_at(t, POLICY_SEARCH).is_ok());
            assert!(limiter.try_acquire_at(t, POLICY_FETCH).is_ok());
            t += Duration::from_secs(15);
        }

        // The 10th pair must be paused by the Cloudflare edge guard before hitting Cloudflare's 429.
        assert!(limiter.try_acquire_at(t, POLICY_SEARCH).is_err());
        assert!(limiter.snapshot_at(t).ratio >= 0.80);
    }
}
