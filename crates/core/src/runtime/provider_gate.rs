//! Release order of the work that waits on one provider limit. The durable wait is on the
//! step or manager itself; this only decides who goes first, so losing it in a restart
//! costs at most one extra probe.
use std::collections::HashMap;

/// A probe that never reports (its step was paused or stopped) hands over after this.
const PROBE_LEASE_MS: u64 = 2 * 60_000;
/// Gap between two releases once the provider accepts requests again.
const RELEASE_GAP_MS: u64 = 5_000;

#[derive(Default)]
struct Limit {
    closed_until: u64,
    probe: Option<(String, u64)>,
    /// Set by an accepted request; the time the next waiter may go.
    open_from: Option<u64>,
}

/// Shared by every project engine of one Host, because they share the provider accounts.
#[derive(Default)]
pub struct ProviderGate(std::sync::Mutex<HashMap<String, Limit>>);

impl ProviderGate {
    fn limits(&self) -> std::sync::MutexGuard<'_, HashMap<String, Limit>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Whether `holder` may send its request now. Asking again keeps its turn.
    pub fn admit(&self, key: &str, holder: &str, now: u64) -> bool {
        let mut limits = self.limits();
        let limit = limits.entry(key.into()).or_default();
        if now < limit.closed_until {
            return false;
        }
        if let Some(from) = limit.open_from {
            if now < from {
                return false;
            }
            limit.open_from = Some(now + RELEASE_GAP_MS);
            return true;
        }
        if limit
            .probe
            .as_ref()
            .is_some_and(|(other, until)| other != holder && now < *until)
        {
            return false;
        }
        limit.probe = Some((holder.into(), now + PROBE_LEASE_MS));
        true
    }
    pub fn refused(&self, key: &str, wake_at: u64, now: u64) {
        let mut limits = self.limits();
        let limit = limits.entry(key.into()).or_default();
        limit.closed_until = if limit.closed_until > now {
            limit.closed_until.min(wake_at)
        } else {
            wake_at
        };
        limit.probe = None;
        limit.open_from = None;
    }
    /// The provider answered a request, so every limit on its path is open.
    pub fn accepted<'a>(&self, keys: impl IntoIterator<Item = &'a String>, now: u64) {
        let mut limits = self.limits();
        for key in keys {
            if let Some(limit) = limits.get_mut(key)
                && limit.open_from.is_none()
            {
                *limit = Limit {
                    open_from: Some(now),
                    ..Default::default()
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_waiter_probes_and_the_rest_follow_one_by_one_after_it_is_accepted() {
        let gate = ProviderGate::default();
        gate.refused("quota", 100, 0);
        gate.refused("quota", 105, 1);
        assert!(!gate.admit("quota", "a", 99));
        assert!(gate.admit("quota", "a", 100));
        assert!(
            gate.admit("quota", "a", 101),
            "the same waiter keeps its turn"
        );
        assert!(!gate.admit("quota", "b", 200));
        assert!(
            gate.admit("other", "b", 200),
            "limits do not block each other"
        );
        gate.accepted([&"quota".to_owned()], 300);
        assert!(gate.admit("quota", "b", 300));
        assert!(!gate.admit("quota", "c", 301));
        assert!(gate.admit("quota", "c", 300 + RELEASE_GAP_MS));
    }

    #[test]
    fn a_refused_probe_closes_the_limit_again_for_everyone() {
        let gate = ProviderGate::default();
        assert!(gate.admit("quota", "a", 100));
        gate.refused("quota", 5_000, 110);
        assert!(!gate.admit("quota", "b", 4_999));
        assert!(gate.admit("quota", "b", 5_000));
        // A probe whose work was stopped reports nothing.
        assert!(!gate.admit("quota", "a", 5_001));
        assert!(gate.admit("quota", "a", 5_000 + PROBE_LEASE_MS));
    }
}
