use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct BackendState {
    consecutive_failures: u32,
    opened_until: Option<Instant>,
    ema_rtt_ms: f64,
    has_rtt: bool,
}

impl Default for BackendState {
    fn default() -> Self {
        Self {
            consecutive_failures: 0,
            opened_until: None,
            ema_rtt_ms: 50.0,
            has_rtt: false,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BackendHealthSnapshot {
    pub healthy: bool,
    pub circuit_open: bool,
    pub consecutive_failures: u32,
    pub ema_rtt_ms: Option<f64>,
    pub tested: bool,
}

/// Tracks per-backend circuit-breaker status and EWMA round-trip latency.
#[derive(Clone)]
pub struct HealthTracker {
    failure_threshold: u32,
    cooldown: Duration,
    backends: Arc<RwLock<BTreeMap<String, BackendState>>>,
}

impl Default for HealthTracker {
    fn default() -> Self {
        Self::new(3, Duration::from_secs(30))
    }
}

impl HealthTracker {
    pub fn new(failure_threshold: u32, cooldown: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            cooldown,
            backends: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn is_healthy(&self, backend_id: &str) -> bool {
        let guard = self.backends.read().expect("health lock");
        let Some(st) = guard.get(backend_id) else {
            return true;
        };
        match st.opened_until {
            Some(until) => Instant::now() >= until,
            None => true,
        }
    }

    pub fn rtt_ms(&self, backend_id: &str) -> f64 {
        self.backends
            .read()
            .expect("health lock")
            .get(backend_id)
            .filter(|s| s.has_rtt)
            .map(|s| s.ema_rtt_ms)
            .unwrap_or(50.0)
    }

    pub fn record_success(&self, backend_id: &str, rtt_ms: f64) {
        let mut guard = self.backends.write().expect("health lock");
        let st = guard.entry(backend_id.to_string()).or_default();
        st.consecutive_failures = 0;
        st.opened_until = None;
        if st.has_rtt {
            st.ema_rtt_ms = st.ema_rtt_ms * 0.7 + rtt_ms * 0.3;
        } else {
            st.ema_rtt_ms = rtt_ms;
            st.has_rtt = true;
        }
    }

    pub fn record_failure(&self, backend_id: &str) {
        let mut guard = self.backends.write().expect("health lock");
        let st = guard.entry(backend_id.to_string()).or_default();
        st.consecutive_failures = st.consecutive_failures.saturating_add(1);
        if st.consecutive_failures >= self.failure_threshold {
            st.opened_until = Some(Instant::now() + self.cooldown);
        }
    }

    pub fn snapshot(&self, backend_id: &str) -> BackendHealthSnapshot {
        let guard = self.backends.read().expect("health lock");
        let Some(st) = guard.get(backend_id) else {
            return BackendHealthSnapshot {
                healthy: true,
                circuit_open: false,
                consecutive_failures: 0,
                ema_rtt_ms: None,
                tested: false,
            };
        };
        let circuit_open = st
            .opened_until
            .is_some_and(|until| Instant::now() < until);
        BackendHealthSnapshot {
            healthy: !circuit_open,
            circuit_open,
            consecutive_failures: st.consecutive_failures,
            ema_rtt_ms: if st.has_rtt { Some(st.ema_rtt_ms) } else { None },
            tested: st.has_rtt || st.consecutive_failures > 0,
        }
    }
}
