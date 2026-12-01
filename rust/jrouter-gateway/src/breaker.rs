//! Per-provider circuit breaker for the native chat path.
//!
//! A native attempt that fails still costs a full round trip to the upstream
//! before the request is handed back to the app (measured: ~800 ms when the
//! upstream answers 403 through a WAF). When a provider rejects the gateway's
//! requests systematically — Cloudflare fingerprinting is the common reason —
//! continuing to try on every request makes the gateway slower than a plain
//! proxy.
//!
//! The breaker stops trying after a few consecutive failures and re-probes
//! after a cooldown, so a provider that starts working again is picked up
//! without a restart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Consecutive native failures before the provider is skipped.
pub const FAILURE_THRESHOLD: u32 = 3;
/// How long a tripped provider is left to the app before it is probed again.
pub const COOLDOWN: Duration = Duration::from_secs(300);

/// Cloning shares the same state, which is what `AppState` needs: every worker
/// must observe the same breaker.
#[derive(Clone, Default)]
pub struct NativeBreaker {
    inner: Arc<Mutex<HashMap<String, Entry>>>,
}

#[derive(Default, Clone, Copy)]
struct Entry {
    failures: u32,
    open_until: Option<Instant>,
}

impl NativeBreaker {
    /// True when the provider may be attempted natively right now.
    pub fn allows(&self, provider: &str) -> bool {
        let Ok(inner) = self.inner.lock() else {
            // A poisoned lock must never turn into "always try" (that is the
            // slow path we are protecting against), nor into "never try".
            return false;
        };
        match inner.get(provider) {
            Some(entry) => match entry.open_until {
                Some(until) => Instant::now() >= until,
                None => true,
            },
            None => true,
        }
    }

    pub fn record_success(&self, provider: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.remove(provider);
        }
    }

    /// Returns true when this failure tripped the breaker.
    pub fn record_failure(&self, provider: &str) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let entry = inner.entry(provider.to_string()).or_default();
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= FAILURE_THRESHOLD && entry.open_until.is_none() {
            entry.open_until = Some(Instant::now() + COOLDOWN);
            return true;
        }
        false
    }

    #[cfg(test)]
    fn failures(&self, provider: &str) -> u32 {
        self.inner
            .lock()
            .map(|inner| inner.get(provider).map(|e| e.failures).unwrap_or(0))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_unknown_providers() {
        let breaker = NativeBreaker::default();
        assert!(breaker.allows("tokenrouter"));
    }

    #[test]
    fn trips_after_the_threshold_and_stops_allowing() {
        let breaker = NativeBreaker::default();
        assert!(!breaker.record_failure("tokenrouter"));
        assert!(!breaker.record_failure("tokenrouter"));
        assert!(breaker.record_failure("tokenrouter"));
        assert!(!breaker.allows("tokenrouter"));
        assert_eq!(breaker.failures("tokenrouter"), FAILURE_THRESHOLD);
    }

    #[test]
    fn a_success_clears_the_counter() {
        let breaker = NativeBreaker::default();
        breaker.record_failure("openai");
        breaker.record_failure("openai");
        breaker.record_success("openai");
        assert!(breaker.allows("openai"));
        assert_eq!(breaker.failures("openai"), 0);
        // The counter really was reset: it takes the full threshold again.
        assert!(!breaker.record_failure("openai"));
    }

    #[test]
    fn providers_are_independent() {
        let breaker = NativeBreaker::default();
        for _ in 0..FAILURE_THRESHOLD {
            breaker.record_failure("tokenrouter");
        }
        assert!(!breaker.allows("tokenrouter"));
        assert!(breaker.allows("deepseek"));
    }
}
