//! Real context admission and SQLite, with only reader/provider I/O substituted.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
#[path = "../../../../tests/support/peers.rs"]
#[allow(dead_code)]
mod peers;

#[derive(Default)]
struct Reader(AtomicUsize);
impl ports::AgentContextReader for Reader {
    fn experience(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(json!({"frozen":true,"source":"original-snapshot","body":"Exact original experience"}))
    }
    fn workflow_outputs(&self, _: &str, _: Option<&str>, _: &Value) -> Result<Value> {
        Err(err("unsupported", "not used by this context read"))
    }
}
#[derive(Default)]
struct NativeReader {
    pending: Mutex<Vec<ports::ConversationObservation>>,
    sends: AtomicUsize,
    replies: AtomicUsize,
}
impl ports::Harness for NativeReader {
    fn open_session(&self, request: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        runtime::IdleHarness.open_session(request)
    }
    fn dispatch_turn(&self, request: &ports::TurnDispatch) -> Result<()> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        let turn = &request.turn.id;
        self.pending.lock().unwrap().extend([
            ports::ConversationObservation::Admitted {
                turn: turn.clone(),
                message: None,
                external_turn: Some(turn.clone()),
            },
            ports::ConversationObservation::Consumed {
                turn: turn.clone(),
                message: None,
            },
            ports::ConversationObservation::ToolCall {
                turn: turn.clone(),
                request: json!(turn),
                thread: format!("fixture-native-{}", request.session.id),
                external_turn: turn.clone(),
                call: "original-context-read".into(),
                tool: "devdesk_agent_experience_read".into(),
                arguments: json!({"source_project_id":request.session.project_id,"snapshot_id":"original-snapshot","max_bytes":14000}),
                workspace_dir: "fixture".into(),
            },
        ]);
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(std::mem::take(&mut *self.pending.lock().unwrap()))
    }
    fn answer_tool_call(&self, _: &Session, request: &Value, receipt: &ToolReceipt) -> Result<()> {
        assert!(receipt.success, "{receipt:?}");
        assert_eq!(receipt.structured_content.as_ref().unwrap()["frozen"], true);
        self.replies.fetch_add(1, Ordering::SeqCst);
        self.pending
            .lock()
            .unwrap()
            .push(ports::ConversationObservation::Terminal {
                turn: request.as_str().unwrap().into(),
                outcome: ports::ProviderTerminal::Completed,
                reason: "Original context result received".into(),
                quiescent: true,
            });
        Ok(())
    }
    fn stop_session(&self, _: &Session, execution: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: execution.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
}
struct BusyContextObservation {
    inner: Arc<dyn ProjectStore>,
    phase: &'static str,
    remaining: AtomicUsize,
}
delegate_aux_store_ports!(BusyContextObservation);
impl ResourceCommitStore for BusyContextObservation {
    fn root(&self) -> String {
        self.inner.root()
    }
    fn snapshot(&self) -> Result<ProjectState> {
        self.inner.snapshot()
    }
    delegated_resource_commit_store!();
    fn submit_changes(
        &self,
        changes: &concurrency::PreparedChangeSet,
    ) -> Result<concurrency::CommitOutcome> {
        if changes.changes.iter().any(|change| {
            change.value["type"] == "context_call_observation"
                && change.value["data"]["phase"] == self.phase
        }) && self
            .remaining
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(err(
                "storage_busy",
                "Original context observation cannot yet be journalled",
            ));
        }
        self.inner.submit_changes(changes)
    }
}

#[test]
fn a_context_observation_survives_read_journal_contention_without_reading_again() {
    contended_context("read", false, false);
}
#[test]
fn a_context_observation_survives_reply_journal_contention_without_replying_again() {
    contended_context("reply", false, false);
}
#[test]
fn a_context_observation_lost_on_restart_is_never_invented_or_read_again() {
    contended_context("read", true, false);
}
#[test]
fn a_context_observation_arriving_after_cancellation_never_replies_to_the_stopped_worker() {
    contended_context("read", false, true);
}
fn contended_context(phase: &'static str, restart: bool, cancel: bool) {
    let directory = tempfile::tempdir().unwrap();
    let mut e = engine(directory.path());
    runtime::install_software_domain(&e);
    let project = e
        .execute(
            "project.create",
            peers::cmd(json!({"title":"Native context observation contention"})),
        )
        .unwrap();
    let project = project["id"].as_str().unwrap();
    let instance = e.execute("agent.instance.create", peers::cmd(json!({"name":"Reader","agent_revision_id":crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),"scope":format!("project:{project}"),"project_id":project}))).unwrap();
    let session = peers::queue_peer(
        &e,
        project,
        crate::runtime::shipped("software-development.agent-gpt-6-2-sol-analyst"),
        instance["id"].as_str().unwrap(),
        e.store.as_ref(),
    );
    let turn = e
        .store
        .snapshot()
        .unwrap()
        .turns
        .iter()
        .find(|t| t.session_id == session)
        .unwrap()
        .id
        .clone();
    let reader = Arc::new(Reader::default());
    let harness = Arc::new(NativeReader::default());
    let storage = Arc::new(BusyContextObservation {
        inner: e.store.clone(),
        phase,
        remaining: AtomicUsize::new(11),
    });
    e.context_reader = Some(reader.clone());
    e.harness = harness.clone();
    e.store = storage.clone();
    for _ in 0..40 {
        e.tick_conversations(4).unwrap();
        e.drive_platform_tools().unwrap();
        if reader.0.load(Ordering::SeqCst) > 0 && storage.remaining.load(Ordering::SeqCst) > 0 {
            assert!(
                e.scheduling_hints()
                    .unwrap()
                    .stages
                    .contains(&SchedulingStage::Platform)
            );
        }
        if (restart || cancel)
            && e.store
                .snapshot()
                .unwrap()
                .governance
                .iter()
                .any(|r| r.r#type == "agent_context_call" && r.data["status"] == "running")
        {
            break;
        }
    }
    if cancel {
        let state = e.store.snapshot().unwrap();
        let original = state.turns.iter().find(|t| t.id == turn).unwrap();
        assert_eq!(harness.replies.load(Ordering::SeqCst), 0);
        e.execute(
            "conversation.cancel",
            Command {
                command_id: id(),
                target: Some(turn.clone()),
                expected_revision: Some(original.revision),
                payload: json!({}),
            },
        )
        .unwrap();
        for _ in 0..40 {
            e.tick_conversations(4).unwrap();
            e.drive_platform_tools().unwrap();
        }
        let state = e.store.snapshot().unwrap();
        let call = state
            .governance
            .iter()
            .find(|r| r.r#type == "agent_context_call")
            .unwrap();
        assert_eq!(call.data["status"], "succeeded");
        assert_eq!(call.data["result"]["frozen"], true);
        assert_eq!(call.data["reply_status"], "worker_unavailable");
        assert_eq!(reader.0.load(Ordering::SeqCst), 1);
        assert_eq!(harness.replies.load(Ordering::SeqCst), 0);
        assert_eq!(
            state.turns.iter().find(|t| t.id == turn).unwrap().status,
            TurnStatus::Cancelled
        );
        assert!(state.executions.iter().all(|worker| worker.writer_revoked));
    } else if restart {
        assert_eq!(reader.0.load(Ordering::SeqCst), 1);
        assert_eq!(harness.replies.load(Ordering::SeqCst), 0);
        drop(e);
        drop(storage);
        let mut restored = engine(directory.path());
        restored.context_reader = Some(reader.clone());
        restored.harness = harness.clone();
        for _ in 0..12 {
            restored.tick_conversations(4).unwrap();
            restored.drive_platform_tools().unwrap();
        }
        let state = restored.store.snapshot().unwrap();
        let call = state
            .governance
            .iter()
            .find(|r| r.r#type == "agent_context_call")
            .unwrap();
        assert_eq!(call.data["status"], "needs_reconciliation");
        assert_eq!(
            reader.0.load(Ordering::SeqCst),
            1,
            "a missing observation never grants another read"
        );
        assert_eq!(harness.replies.load(Ordering::SeqCst), 0);
        assert_ne!(
            state.turns.iter().find(|t| t.id == turn).unwrap().status,
            TurnStatus::Completed
        );
    } else {
        let state = e.store.snapshot().unwrap();
        let call = state
            .governance
            .iter()
            .find(|r| r.r#type == "agent_context_call")
            .expect("actual native context call");
        assert_eq!(call.data["status"], "succeeded");
        assert_eq!(call.data["reply_sent"], true);
        assert_eq!(call.data["reply_status"], "delivered");
        assert_eq!(storage.remaining.load(Ordering::SeqCst), 0);
        assert_eq!(
            reader.0.load(Ordering::SeqCst),
            1,
            "resume the observation, never the source read"
        );
        assert_eq!(
            harness.replies.load(Ordering::SeqCst),
            1,
            "the original native reply is sent only once"
        );
        assert_eq!(
            state.turns.iter().find(|t| t.id == turn).unwrap().status,
            TurnStatus::Completed
        );
        for phase in ["read", "reply"] {
            assert_eq!(
                state
                    .governance
                    .iter()
                    .filter(|r| r.r#type == "context_call_observation"
                        && r.definition_id == call.id
                        && r.data["phase"] == phase)
                    .count(),
                1
            );
        }
    }
    assert_eq!(harness.sends.load(Ordering::SeqCst), 1);
}
