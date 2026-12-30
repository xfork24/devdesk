//! Which open delegations have nothing new to deliver. Mirroring one reads the receiving
//! workflow, its manager and the signed contract in full, and an open delegation is asked
//! about every second for as long as the work takes, which is hours.
use super::*;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// What time alone changes, a deadline or a provider that is back, is looked at this often.
const FULL_LOOK: Duration = Duration::from_secs(15);

/// Everything both sides store that a pass over one delegation reads. The generation covers
/// the workflow stores. Ledger rows are written past it, so they are named one by one.
#[derive(PartialEq)]
pub(super) struct Mark {
    generations: (u64, u64),
    rows: [Option<u64>; 3],
}

impl Mark {
    /// `None` when a pass is always due: while something is being sent, answered or
    /// cancelled, and for a delegation that a service of another project carries out.
    fn read(w: &Workspace, source: &Engine, id: &str) -> Result<Option<Self>> {
        let Some(out) = ledger::get(source, &format!("out:{id}"))? else {
            return Ok(None);
        };
        let request = &out.value["request"];
        let (Some(destination), Some(entry)) =
            (request["destination"].as_str(), request["entry"].as_str())
        else {
            return Ok(None);
        };
        if out.value["service_origin"].is_object()
            || !matches!(
                out.value["status"].as_str(),
                Some("received" | "running" | "waiting_input" | "blocked")
            )
        {
            return Ok(None);
        }
        let target = w.project_engine(Some(destination))?;
        let (Some(from), Some(to)) = (
            source.store.hint_generation(),
            target.store.hint_generation(),
        ) else {
            return Ok(None);
        };
        let row = |key: String| -> Result<Option<u64>> {
            Ok(ledger::get(&target, &key)?.map(|row| row.revision))
        };
        Ok(Some(Self {
            generations: (from, to),
            rows: [
                Some(out.revision),
                row(format!("in:{id}"))?,
                row(format!("entry:{entry}"))?,
            ],
        }))
    }
}

/// The state each delegation was in when its last pass found nothing to do.
#[derive(Default)]
pub(crate) struct Quiet(Mutex<BTreeMap<String, (Mark, Instant)>>);

impl Quiet {
    /// Runs `pass` unless nothing it reads has changed since the last one that succeeded. The
    /// state is read before the pass, so a change made during it leads to another.
    pub(super) fn unless_settled(
        &self,
        w: &Workspace,
        source: &Engine,
        id: &str,
        pass: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        // Failing to tell is a reason to look, and the pass names the error.
        let now = Mark::read(w, source, id).ok().flatten();
        let lock = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(now) = &now
            && lock()
                .get(id)
                .is_some_and(|(seen, at)| seen == now && at.elapsed() < FULL_LOOK)
        {
            return Ok(());
        }
        lock().remove(id);
        pass()?;
        if let Some(now) = now {
            lock().insert(id.to_owned(), (now, Instant::now()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::reuse_tests::project;
    use super::*;
    use std::cell::Cell;

    const ID: &str = "abababababababababababababababababababababababababababababababab";

    #[test]
    fn an_open_delegation_is_read_again_only_after_either_side_changed() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let (from, to) = (project(&w, "source"), project(&w, "target"));
        let source = w.project_engine(Some(&from)).unwrap();
        let target = w.project_engine(Some(&to)).unwrap();
        let put = |engine: &Engine, key: &str, value: Value| {
            engine
                .store
                .extension_state_put(ledger::NAMESPACE, key, Some(0), &value)
                .unwrap();
        };
        let out = format!("out:{ID}");
        put(
            &source,
            &out,
            json!({"id":ID,"status":"running","events":[],
                "request":{"destination":to,"entry":"demo.work"}}),
        );
        put(
            &target,
            &format!("in:{ID}"),
            json!({"id":ID,"status":"running","events":[]}),
        );
        put(&target, "entry:demo.work", json!({"name":"demo.work"}));

        let passes = Cell::new(0);
        let quiet = Quiet::default();
        let offer = || {
            quiet
                .unless_settled(&w, &source, ID, || {
                    passes.set(passes.get() + 1);
                    Ok(())
                })
                .unwrap();
            passes.get()
        };
        assert_eq!((offer(), offer(), offer()), (1, 1, 1));

        // Each thing a pass reads leads to exactly one more.
        for (engine, key) in [
            (&source, out.clone()),
            (&target, format!("in:{ID}")),
            (&target, "entry:demo.work".to_owned()),
        ] {
            let row = ledger::item(engine, &key).unwrap();
            engine
                .store
                .extension_state_put(ledger::NAMESPACE, &key, Some(row.revision), &row.value)
                .unwrap();
            let before = passes.get();
            assert_eq!((offer(), offer()), (before + 1, before + 1), "{key}");
        }
        for engine in [&source, &target] {
            emit_delegation_wakeup_event(engine, "root", &devdesk_core::id(), json!({}));
            let before = passes.get();
            assert_eq!((offer(), offer()), (before + 1, before + 1));
        }

        // A pass that failed is tried again, and so is one that has a message to deliver.
        let row = ledger::item(&source, &out).unwrap();
        ledger::update(&source, &row, "blocked", json!({})).unwrap();
        for _ in 0..2 {
            assert!(
                quiet
                    .unless_settled(&w, &source, ID, || Err(err("storage_busy", "later")))
                    .is_err()
            );
        }
        let row = ledger::item(&source, &out).unwrap();
        ledger::update(&source, &row, "answer_pending", json!({})).unwrap();
        let before = passes.get();
        assert_eq!((offer(), offer()), (before + 1, before + 2));
    }
}
