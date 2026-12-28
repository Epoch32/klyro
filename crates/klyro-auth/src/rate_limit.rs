use governor::clock::{Clock, DefaultClock};
use governor::{DefaultDirectRateLimiter, Quota, RateLimiter};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(300);
const MAX_ATTEMPTS: u32 = 8;
const MAX_TRACKED_KEYS: usize = 4_096;

struct KeyState {
    limiter: DefaultDirectRateLimiter,
    blocked_until: Option<Instant>,
    last_seen: Instant,
}

impl KeyState {
    fn new(now: Instant) -> Self {
        // Allow MAX_ATTEMPTS - 1 failures in burst; the MAX_ATTEMPTS-th failure hits the limiter
        // and blocks for WINDOW, matching the prior sliding-window behavior.
        let period = WINDOW / MAX_ATTEMPTS;
        let quota = Quota::with_period(period)
            .expect("non-zero quota period")
            .allow_burst(NonZeroU32::new(MAX_ATTEMPTS - 1).expect("non-zero burst"));
        Self {
            limiter: RateLimiter::direct(quota),
            blocked_until: None,
            last_seen: now,
        }
    }
}

/// Bounded GCRA login rate limiter backed by `governor`.
#[derive(Clone, Default)]
pub struct LoginRateLimiter {
    inner: Arc<Mutex<HashMap<String, KeyState>>>,
}

impl LoginRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn evict_expired(map: &mut HashMap<String, KeyState>, now: Instant) {
        map.retain(|_, st| {
            st.blocked_until.is_some_and(|until| until > now)
                || now.saturating_duration_since(st.last_seen) < WINDOW
        });
        if map.len() >= MAX_TRACKED_KEYS
            && let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, st)| st.last_seen)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        }
    }

    /// Returns `Some(retry_after_secs)` if the key is currently rate-limited.
    pub fn check(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let mut map = self.inner.lock().expect("rate limiter lock");
        let st = map.get_mut(key)?;
        if let Some(until) = st.blocked_until {
            if until > now {
                let remaining = until.saturating_duration_since(now).as_secs().max(1);
                return Some(remaining);
            }
            st.blocked_until = None;
        }
        if now.saturating_duration_since(st.last_seen) >= WINDOW {
            map.remove(key);
        }
        None
    }

    pub fn record_failure(&self, key: &str) {
        let now = Instant::now();
        let mut map = self.inner.lock().expect("rate limiter lock");
        if !map.contains_key(key) && map.len() >= MAX_TRACKED_KEYS {
            Self::evict_expired(&mut map, now);
        }
        let st = map.entry(key.to_string()).or_insert_with(|| KeyState::new(now));
        st.last_seen = now;
        if let Err(not_until) = st.limiter.check() {
            let wait = not_until
                .wait_time_from(DefaultClock::default().now())
                .max(Duration::from_secs(1));
            st.blocked_until = Some(now + wait);
        }
    }

    pub fn clear(&self, key: &str) {
        let mut map = self.inner.lock().expect("rate limiter lock");
        map.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max_failures_and_clears_on_success() {
        let limiter = LoginRateLimiter::new();
        for _ in 0..MAX_ATTEMPTS {
            assert!(limiter.check("127.0.0.1:hazel").is_none());
            limiter.record_failure("127.0.0.1:hazel");
        }
        assert!(limiter.check("127.0.0.1:hazel").is_some());
        assert!(limiter.check("127.0.0.1:other").is_none());

        limiter.clear("127.0.0.1:hazel");
        assert!(limiter.check("127.0.0.1:hazel").is_none());
    }
}
