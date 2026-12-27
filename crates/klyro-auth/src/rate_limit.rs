use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(300);
const MAX_ATTEMPTS: usize = 8;

/// Simple in-memory sliding-window rate limiter for native login attempts.
#[derive(Clone, Default)]
pub struct LoginRateLimiter {
    inner: Arc<Mutex<HashMap<String, Vec<Instant>>>>,
}

impl LoginRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `Some(retry_after_secs)` if the key is currently rate-limited.
    pub fn check(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let mut map = self.inner.lock().expect("rate limiter lock");
        let entries = map.get_mut(key)?;
        entries.retain(|t| now.saturating_duration_since(*t) < WINDOW);
        if entries.is_empty() {
            map.remove(key);
            return None;
        }
        if entries.len() >= MAX_ATTEMPTS {
            let oldest = entries[0];
            let elapsed = now.saturating_duration_since(oldest);
            let remaining = WINDOW.saturating_sub(elapsed).as_secs().max(1);
            return Some(remaining);
        }
        None
    }

    pub fn record_failure(&self, key: &str) {
        let now = Instant::now();
        let mut map = self.inner.lock().expect("rate limiter lock");
        let entries = map.entry(key.to_string()).or_default();
        entries.retain(|t| now.saturating_duration_since(*t) < WINDOW);
        entries.push(now);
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
