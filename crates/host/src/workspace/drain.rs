//! Getting ready for a restart: nothing new starts, and what runs may finish.
//! Queued turns, prepared intents, event cursors and waits for people are stored already,
//! so they need no time here and simply go on after the restart.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize};

pub(crate) struct ActiveWriter(Arc<AtomicUsize>);
impl Drop for ActiveWriter {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct Drain {
    requested: AtomicBool,
    writers: Arc<AtomicUsize>,
}

/// An Agent issued this call from its turn and gets no further without the answer. Left for
/// the next Host, the turn would wait for the call and the drain for the turn.
pub(super) fn awaited_by_a_turn(intent: &Value) -> bool {
    intent["command"]["payload"]["agent_platform_call_id"].is_string()
}

#[test]
fn a_drain_answers_the_calls_of_a_running_turn_and_starts_nothing_else() {
    let intent = |method: &str, payload: Value| json!({"status":"prepared","method":method,"command":{"payload":payload}});
    let call = json!({"execution_id":"e","agent_platform_call_id":"platform-call-1"});
    assert!(awaited_by_a_turn(&intent("workflow.tool.execute", call)));
    for method in ["workflow.tool.execute", "session.open", "turn.enqueue"] {
        assert!(!awaited_by_a_turn(&intent(
            method,
            json!({"execution_id":"e"})
        )));
    }
}

impl Workspace {
    /// Reserve before checking admission. A concurrent drain either observes
    /// this writer or prevents its work from starting.
    pub(crate) fn enter_writer(&self) -> Option<ActiveWriter> {
        let w = ActiveWriter(self.drain.writers.clone());
        w.0.fetch_add(1, Ordering::SeqCst);
        (!self.drain.requested.load(Ordering::SeqCst)).then_some(w)
    }
    /// Starts or ends the drain. Returns whether that changed anything.
    pub(crate) fn set_draining(&self, draining: bool) -> bool {
        let changed = self.drain.requested.swap(draining, Ordering::SeqCst) != draining;
        self.background.wake.notify.notify_one();
        changed
    }
    pub(crate) fn draining(&self) -> bool {
        self.drain.requested.load(Ordering::Acquire)
    }

    /// The turns that still run, and whether the Host may stop without interrupting any.
    pub(crate) fn drain_status(&self) -> Result<Value> {
        let engines: Vec<_> = self.opened.lock().unwrap().values().cloned().collect();
        let mut running = vec![];
        for engine in engines {
            let project = engine.store.project_id();
            if engine.conversation_running()? == 0 {
                continue;
            }
            let mut after = None;
            loop {
                let page = engine.store.conversation_page(false, after.as_deref())?;
                for turn in &page.ids {
                    let Some(facts) = engine.store.conversation_runtime_facts(turn)? else {
                        continue;
                    };
                    if !facts.worker_active {
                        continue;
                    }
                    running.push(json!({"project_id":project.as_deref().unwrap_or(devdesk_domain::GLOBAL_DISCUSSION_NAMESPACE),"session_id":facts.session.id,
                        "turn_id":turn,
                        "waiting_for_person":facts.turn.status == TurnStatus::WaitingInteraction}));
                }
                match page.next_after {
                    Some(next) if !page.ids.is_empty() => after = Some(next),
                    _ => break,
                }
            }
        }
        let draining = self.draining();
        let writers = self.drain.writers.load(Ordering::SeqCst);
        let idle =
            draining && writers == 0 && running.is_empty() && !self.background.admitting()?;
        let mut status = json!({"draining":draining,"idle":idle,"running":running});
        // Keep the existing wire format when there is no write in flight.
        if writers > 0 {
            status["active_writers"] = json!(writers);
        }
        Ok(status)
    }
}
