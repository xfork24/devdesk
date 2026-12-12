//! Deterministic provider. The actual Engine admits each call and owns all routing.
use super::runtime;
use devdesk_adapters::permission_profiles;
use devdesk_core::{ports::*, *};
use devdesk_domain::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct Peers {
    pub pending: Mutex<HashMap<Id, Vec<ConversationObservation>>>,
    pub planning_barrier: Mutex<std::collections::HashSet<Id>>,
    pub root_plan: Mutex<Option<Value>>,
    pub schedules: Mutex<HashMap<Id, Value>>,
    pub replies: Mutex<Vec<ToolReceipt>>,
}
impl devdesk_core::ports::Harness for Peers {
    fn open_session(&self, r: &SessionStart) -> Result<SessionReceipt> {
        runtime::IdleHarness.open_session(r)
    }
    fn stop_session(&self, _: &Session, e: &RuntimeExecution) -> Result<ports::WorkerStop> {
        Ok(ports::WorkerStop {
            operation_id: e.operation_id.clone(),
            writer_revoked: true,
            mode: "fixture".into(),
            requires_successor: false,
        })
    }
    fn inspect_worker_stop(
        &self,
        _: &Session,
        _: &RuntimeExecution,
    ) -> Result<Option<ports::WorkerStop>> {
        Ok(None)
    }
    fn inspect_worker_cleanup(&self, _: &Session, _: &RuntimeExecution) -> Result<bool> {
        Ok(false)
    }
    fn session_log(&self, _: &RuntimeExecution) -> Result<Option<String>> {
        Ok(Some("fixture".into()))
    }
    fn cleanup_worker(&self, _: &Session, _: &RuntimeExecution) -> Result<()> {
        Ok(())
    }
    fn dispatch_turn(&self, r: &TurnDispatch) -> Result<()> {
        let sid = &r.session.id;
        let turn = &r.turn.id;
        let mut pending = self.pending.lock().unwrap();
        let events = pending.entry(sid.clone()).or_default();
        events.push(ConversationObservation::Admitted {
            turn: turn.clone(),
            message: None,
            external_turn: Some(turn.clone()),
        });
        events.push(ConversationObservation::Consumed {
            turn: turn.clone(),
            message: None,
        });
        if r.turn.input == "Native scheduler fixture" {
            events.push(completed(turn));
            return Ok(());
        }
        let body: Value = serde_json::from_str(&r.turn.input).unwrap();
        let mut tool = "devdesk_agent_message";
        let arguments = if let Some(request) = body["planning"].as_object() {
            assert_eq!(body["renderer_version"], "orchestration-task/v2");
            tool = "devdesk_workflow_start";
            let proposal = self.root_plan.lock().unwrap().take().unwrap();
            json!({"expected_revision":request["expected_revision"],"workflow_ref":request["workflow_ref"],
                "role_agent_bindings":request["role_agent_bindings"],"inputs":{"plan":proposal}})
        } else if body["source"] == "agent" {
            if body["message"]["kind"] == "accept" && body["delegation"]["text"] == "hold" {
                return Ok(());
            }
            let (kind, text, reference) = match body["message"]["kind"].as_str().unwrap() {
                "question" => (
                    "answer",
                    "An answer is not a work order",
                    &body["message_id"],
                ),
                "delegate" if body["message"]["text"] == "decline" => {
                    ("reject", "outside my expertise", &body["message_id"])
                }
                "delegate" => ("accept", "taking this task", &body["message_id"]),
                "accept" => ("result", "delivered", &body["message"]["reply_to"]),
                _ => panic!("unexpected automatic dispatch"),
            };
            if kind == "result" {
                self.planning_barrier.lock().unwrap().remove(sid);
            }
            let planned = self
                .schedules
                .lock()
                .unwrap()
                .get(sid)
                .filter(|_| kind == "result")
                .map(Value::to_string);
            json!({"message":{"message_id":turn,"kind":kind,"text":planned.as_deref().unwrap_or(text),"reply_to":reference}})
        } else {
            body
        };
        events.push(ConversationObservation::ToolCall {
            turn: turn.clone(),
            request: json!(turn),
            thread: format!("fixture-native-{sid}"),
            external_turn: turn.clone(),
            call: turn.clone(),
            tool: tool.into(),
            arguments,
            workspace_dir: "fixture".into(),
        });
        Ok(())
    }
    fn poll_session(&self, s: &Session) -> Result<Vec<ConversationObservation>> {
        let mut pending = self.pending.lock().unwrap();
        if !self.planning_barrier.lock().unwrap().is_empty() && pending.get(&s.id).is_some_and(|events|events.iter().any(|event|matches!(event,ConversationObservation::ToolCall{arguments,..} if arguments["message"]["kind"]=="result"))) {
            return Ok(vec![])
        }
        Ok(pending.remove(&s.id).unwrap_or_default())
    }
    fn answer_tool_call(&self, s: &Session, request: &Value, r: &ToolReceipt) -> Result<()> {
        self.replies.lock().unwrap().push(r.clone());
        self.pending
            .lock()
            .unwrap()
            .entry(s.id.clone())
            .or_default()
            .push(completed(request.as_str().unwrap()));
        Ok(())
    }
}
fn completed(turn: &str) -> ConversationObservation {
    ConversationObservation::Terminal {
        turn: turn.into(),
        outcome: ProviderTerminal::Completed,
        reason: "done".into(),
        quiescent: true,
    }
}

pub fn cmd(payload: Value) -> Command {
    Command {
        command_id: id(),
        target: None,
        expected_revision: None,
        payload,
    }
}
pub fn queue_peer(
    e: &Engine,
    project: &str,
    agent: &str,
    instance: &str,
    store: &dyn ports::ProjectStore,
) -> Id {
    let mut request = Command {
        target: Some(project.into()),
        expected_revision: Some(0),
        ..cmd(json!({"agent_instance_id":instance}))
    };
    e.resolve_session_composition(&runtime::ResourceFixture { store }, &mut request)
        .unwrap();
    runtime::queue_conversation_for_agent(e, project, agent, |state, binding| {
        let configuration: AgentExecutionConfiguration =
            serde_json::from_value(request.payload["agent_configuration"].clone()).unwrap();
        let mut selection =
            permission_selection_with_profile(state, "builtin-permission-harness-confined-read:1")?;
        selection.sandbox = PermissionSelection::Profile {
            permission_revision_id: "builtin-permission-sandbox-read-only:1".into(),
        };
        let permissions =
            resolve_permission_lock(state, &configuration.harness_revision_id, &selection)?;
        let permissions = permission_profiles::compile_permission_profiles(
            state,
            &permissions,
            Some(ExecutionScope {
                work_type: WorkType::Discussion,
                writable_paths: vec![],
                read_only_paths: vec![],
            }),
        )?;
        binding.agent_configuration = Some(configuration);
        runtime::set_permissions(binding, permissions);
        Ok(())
    })
    .0
}
pub fn step(e: &Engine) {
    e.tick_conversations(2).unwrap();
    e.drive_platform_tools().unwrap();
}
pub fn settle(e: &Engine) {
    for _ in 0..24 {
        step(e);
        let s = e.store.snapshot().unwrap();
        if s.turns
            .iter()
            .all(|t| matches!(t.status, TurnStatus::Completed | TurnStatus::Cancelled))
            && !s
                .governance
                .iter()
                .any(|r| r.r#type == "agent_channel" && r.data["status"] == "queued")
        {
            return;
        }
    }
    panic!(
        "unsettled turns: {:?}",
        e.store
            .snapshot()
            .unwrap()
            .turns
            .iter()
            .map(|t| (&t.id, t.status))
            .collect::<Vec<_>>()
    )
}
