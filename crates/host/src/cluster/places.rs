//! Places for callers who follow events. Every tenant has its own in this process, so somebody who
//! takes all of his leaves the others theirs.
use super::*;
use std::{collections::btree_map::Entry, sync::Mutex};
use tokio::sync::Semaphore;

/// Without a number from the deployment (`subscriptions`).
const PLACES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Follow {
    /// `GET /service/events`: one request, for as long as it goes on.
    Request,
    /// `GET /service/feed`: the whole service, for one page.
    Feed,
}
/// Goes back when it is dropped.
pub(super) type Place = tokio::sync::OwnedSemaphorePermit;

#[derive(Default)]
pub(super) struct Places(BTreeMap<(String, Follow), (usize, Arc<Semaphore>)>);
impl Places {
    /// Of several services of one tenant the largest number counts for all of them.
    fn take(&mut self, tenant: &str, follow: Follow, most: usize) -> Option<Place> {
        let places = match self.0.entry((tenant.to_owned(), follow)) {
            Entry::Vacant(new) => new.insert((most, Arc::new(Semaphore::new(most)))),
            Entry::Occupied(known) => known.into_mut(),
        };
        if places.0 < most {
            places.1.add_permits(most - places.0);
            places.0 = most;
        }
        places.1.clone().try_acquire_owned().ok()
    }
}

/// `subscriptions` of a deployment file: how many callers of the tenant may follow at once.
pub(super) fn most(cfg: &Value) -> Outcome<usize> {
    let most = number(cfg, "subscriptions", PLACES)?;
    checked(most <= Semaphore::MAX_PERMITS, "invalid_subscriptions")?;
    Ok(most)
}

pub(super) fn take(cfg: &Value, follow: Follow) -> Outcome<Place> {
    static TAKEN: Mutex<Places> = Mutex::new(Places(BTreeMap::new()));
    let (tenant, most) = (text(cfg, "tenant")?, most(cfg)?);
    let mut taken = TAKEN.lock().unwrap_or_else(|p| p.into_inner());
    let place = taken.take(tenant, follow, most);
    place.ok_or_else(|| "rate_limited".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenant_that_takes_every_place_leaves_the_others_theirs() {
        let mut places = Places::default();
        let held: Vec<_> = (0..64)
            .map(|_| places.take("a", Follow::Feed, 64).unwrap())
            .collect();
        assert!(places.take("a", Follow::Feed, 64).is_none());
        assert!(places.take("a", Follow::Request, 64).is_some());
        assert!(places.take("b", Follow::Feed, 1).is_some());
        drop(held);
        assert!(places.take("a", Follow::Feed, 64).is_some());
    }

    #[test]
    fn the_largest_number_of_a_tenant_counts() {
        let mut places = Places::default();
        let first = places.take("a", Follow::Feed, 1);
        assert!(first.is_some() && places.take("a", Follow::Feed, 1).is_none());
        let second = places.take("a", Follow::Feed, 2);
        assert!(second.is_some() && places.take("a", Follow::Feed, 1).is_none());
    }

    #[test]
    fn the_deployment_may_name_another_number() {
        assert_eq!(most(&json!({})).unwrap(), 64);
        assert_eq!(most(&json!({"subscriptions":500})).unwrap(), 500);
        for wrong in [json!(0), json!(-1), json!("64"), json!(u64::MAX)] {
            let refusal = most(&json!({"subscriptions":wrong})).unwrap_err();
            assert_eq!(refusal, "invalid_subscriptions");
        }
    }
}
