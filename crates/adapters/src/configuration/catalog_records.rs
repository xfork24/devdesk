//! Catalog records that several datasets hold in the same words. Every project keeps its own copy
//! of the global and packaged definitions, and in memory one copy is enough. Records are
//! compared in full, so a record that differs in anything, its scope included, is never shared.
use super::configuration_cache::Reservation;
use super::*;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
};

struct Entry {
    record: Weak<ConfigurationRecord>,
    /// What the record costs the cache. All catalogs that hold the record hold it together.
    charge: Weak<Reservation>,
}
static RECORDS: LazyLock<Mutex<HashMap<Id, Vec<Entry>>>> = LazyLock::new(Default::default);

/// The memory one catalog is accounted for: its own part, and a share of each record.
pub(super) struct Charges {
    _own: Reservation,
    _records: Vec<Arc<Reservation>>,
}
impl SnapshotAllocation for Charges {}

/// What a catalog still has to be admitted with.
pub(super) struct Admission {
    own: usize,
    paid: Vec<Arc<Reservation>>,
    unpaid: Vec<(Arc<ConfigurationRecord>, usize)>,
}

fn size(value: &impl Serialize) -> Result<usize> {
    let mut counter = performance::ByteCount(0);
    serde_json::to_writer(&mut counter, value).map_err(storage)?;
    // A decoded value takes about twice the room of its stored form.
    Ok(counter.0.saturating_mul(2))
}

/// Replaces what other catalogs already hold by their records. New records are known to others
/// from here on, so that projects that are opened together share them too.
pub(super) fn share(state: &mut ProjectState) -> Result<Admission> {
    let mut admission = Admission {
        own: size(&state.projects)?,
        paid: Vec::with_capacity(state.governance.len()),
        unpaid: vec![],
    };
    let mut pool = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
    pool.retain(|_, entries| {
        entries.retain(|entry| entry.record.strong_count() > 0);
        !entries.is_empty()
    });
    let mut failure = None;
    state.governance.share(|record| {
        let entries = pool.entry(record.id.clone()).or_default();
        let (record, charge) = entries
            .iter()
            .find_map(|entry| {
                let held = entry.record.upgrade().filter(|held| held == record)?;
                Some((held, entry.charge.upgrade()))
            })
            .unwrap_or_else(|| {
                entries.push(Entry {
                    record: Arc::downgrade(record),
                    charge: Weak::new(),
                });
                (record.clone(), None)
            });
        match charge.map(Ok).unwrap_or_else(|| Err(size(&*record))) {
            Ok(charge) => admission.paid.push(charge),
            Err(Ok(bytes)) => admission.unpaid.push((record.clone(), bytes)),
            Err(Err(error)) => {
                failure.get_or_insert(error);
            }
        }
        record
    });
    failure.map_or(Ok(admission), Err)
}

impl Admission {
    #[cfg(test)]
    pub fn of(own: usize) -> Self {
        Self {
            own,
            paid: vec![],
            unpaid: vec![],
        }
    }
    pub fn bytes(&self) -> usize {
        self.unpaid
            .iter()
            .fold(self.own, |sum, (_, bytes)| sum.saturating_add(*bytes))
    }
    /// Divides the granted reservation of `bytes()` among the parts it was made for.
    pub fn accept(self, mut granted: Reservation) -> Charges {
        let (own, mut parts) = (granted.split(self.own), self.paid);
        let mut pool = RECORDS.lock().unwrap_or_else(|e| e.into_inner());
        for (record, bytes) in self.unpaid {
            let part = granted.split(bytes);
            let Some(entry) = pool.get_mut(&record.id).and_then(|entries| {
                entries
                    .iter_mut()
                    .find(|entry| std::ptr::eq(entry.record.as_ptr(), Arc::as_ptr(&record)))
            }) else {
                parts.push(Arc::new(part));
                continue;
            };
            // Another catalog with this record may have been admitted in the meantime.
            parts.push(entry.charge.upgrade().unwrap_or_else(|| {
                let charge = Arc::new(part);
                entry.charge = Arc::downgrade(&charge);
                charge
            }));
        }
        Charges {
            _own: own,
            _records: parts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(identity: &str, scope: Scope, body: &str) -> ConfigurationRecord {
        SourceDefinition {
            r#type: "spec".into(),
            identity: identity.into(),
            revision: 1,
            name: identity.into(),
            scope,
            refs: Default::default(),
            data: json!({"schema_version":3,"body":body,"checks":[]}),
        }
        .into_record()
        .unwrap()
    }
    fn catalog(records: Vec<ConfigurationRecord>) -> ProjectState {
        ProjectState {
            governance: records.into(),
            ..Default::default()
        }
    }

    #[test]
    fn projects_share_equal_records_once_and_nothing_that_differs() {
        let global = |body: &str| source("shared-records-common", Scope::global(), body);
        let own = |project: &str| source("shared-records-own", Scope::project(project), "text");
        let mut first = catalog(vec![global("text"), own("a")]);
        let paid = share(&mut first).unwrap();
        let whole = paid.bytes();
        let first_charges = paid.accept(Reservation::granted(whole));

        let mut second = catalog(vec![global("text"), own("b")]);
        let paid = share(&mut second).unwrap();
        assert!(std::ptr::eq(&first.governance[0], &second.governance[0]));
        assert_eq!(second.governance[1].scope, Scope::project("b"));
        assert!(!std::ptr::eq(&first.governance[1], &second.governance[1]));
        let rest = paid.bytes();
        assert!(rest < whole, "the common record is paid for once");
        let second_charges = paid.accept(Reservation::granted(rest));

        // The same identity with another text is another record.
        let mut third = catalog(vec![global("other")]);
        share(&mut third).unwrap();
        assert_eq!(third.governance[0].data["body"], "other");
        assert_eq!(first.governance[0].data["body"], "text");

        // What one project changes stays in that project.
        second.governance[0].name = "changed".into();
        assert_eq!(first.governance[0].name, "shared-records-common");

        // The record stays accounted for until the last catalog that holds it has gone.
        drop(first_charges);
        let mut fourth = catalog(vec![global("text")]);
        assert_eq!(
            share(&mut fourth).unwrap().bytes(),
            size(&fourth.projects).unwrap()
        );
        drop(second_charges);
        assert!(share(&mut fourth).unwrap().bytes() > size(&fourth.projects).unwrap());
    }

    #[test]
    fn catalogs_that_load_at_the_same_time_share_their_records() {
        let record = || source("shared-records-race", Scope::global(), "text");
        let (mut a, mut b) = (catalog(vec![record()]), catalog(vec![record()]));
        let (first, second) = (share(&mut a).unwrap(), share(&mut b).unwrap());
        assert!(std::ptr::eq(&a.governance[0], &b.governance[0]));
        let (x, y) = (first.bytes(), second.bytes());
        let first = first.accept(Reservation::granted(x));
        let second = second.accept(Reservation::granted(y));
        assert!(Arc::ptr_eq(&first._records[0], &second._records[0]));
    }
}
