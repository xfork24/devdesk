//! Bearer authentication failures are throttled so a client that keeps presenting a revoked
//! or guessed token cannot spin the ledger. Valid tokens are never affected: a token is only
//! consulted here after its lookup failed, or when it has already failed too often.
use std::{collections::HashMap, sync::Mutex};

/// Failures one presented token may cause per window before it is refused outright.
pub(super) const PER_TOKEN: u32 = 10;
/// Failures across all tokens per window before unknown tokens are refused without a lookup.
pub(super) const GLOBAL: u32 = 200;
pub(super) const WINDOW_MS: u64 = 60_000;
const MAX_TRACKED: usize = 2048;

#[derive(Default)]
pub(super) struct FailureThrottle {
    windows: Mutex<HashMap<String, (u64, u32)>>,
}

const ALL: &str = "*";

impl FailureThrottle {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (u64, u32)>> {
        self.windows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True while `token` has failed `PER_TOKEN` times in the current window.
    pub(super) fn blocked(&self, token: &str, at: u64) -> bool {
        let windows = self.lock();
        let over = |key: &str, limit: u32| {
            windows
                .get(key)
                .is_some_and(|(start, n)| at < start + WINDOW_MS && *n >= limit)
        };
        over(token, PER_TOKEN)
    }

    /// True while failures across all tokens exceed `GLOBAL` in the current window.
    pub(super) fn saturated(&self, at: u64) -> bool {
        self.lock()
            .get(ALL)
            .is_some_and(|(start, n)| at < start + WINDOW_MS && *n >= GLOBAL)
    }

    pub(super) fn fail(&self, token: &str, at: u64) {
        let mut windows = self.lock();
        if windows.len() >= MAX_TRACKED {
            windows.retain(|_, (start, _)| at < *start + WINDOW_MS);
        }
        for key in [token, ALL] {
            if key == token && windows.len() >= MAX_TRACKED && !windows.contains_key(key) {
                continue;
            }
            let entry = windows.entry(key.to_owned()).or_insert((at, 0));
            if at >= entry.0 + WINDOW_MS {
                *entry = (at, 0);
            }
            entry.1 += 1;
        }
    }
}

pub(super) fn global() -> &'static FailureThrottle {
    static THROTTLE: std::sync::OnceLock<FailureThrottle> = std::sync::OnceLock::new();
    THROTTLE.get_or_init(FailureThrottle::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_refused_after_too_many_failures_and_recovers_after_the_window() {
        let t = FailureThrottle::default();
        for _ in 0..PER_TOKEN {
            assert!(!t.blocked("bad", 1_000));
            t.fail("bad", 1_000);
        }
        assert!(t.blocked("bad", 2_000));
        assert!(!t.blocked("other", 2_000), "another token is unaffected");
        assert!(
            !t.blocked("bad", 1_000 + WINDOW_MS),
            "the window has passed"
        );
    }

    #[test]
    fn many_distinct_bad_tokens_saturate_the_global_limit() {
        let t = FailureThrottle::default();
        for n in 0..GLOBAL {
            assert!(!t.saturated(0));
            t.fail(&format!("guess-{n}"), 0);
        }
        assert!(t.saturated(10));
        assert!(!t.saturated(WINDOW_MS + 1));
    }

    #[test]
    fn the_tracking_table_stays_bounded() {
        let t = FailureThrottle::default();
        for n in 0..(MAX_TRACKED * 3) {
            t.fail(&format!("t-{n}"), 0);
        }
        assert!(t.lock().len() <= MAX_TRACKED + 1);
    }
}
