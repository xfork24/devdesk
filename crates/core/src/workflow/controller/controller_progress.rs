//! What a manager did with a turn, kept in its own checkpoint: the calls it made, the
//! previews it holds, the offers that were refused, and how often it ended without moving
//! anything. A turn that leaves work behind is dispatched again with growing pauses. The
//! same state after a bounded number of turns ends in a diagnosis, never in silence.
use crate::{
    controllers::control_query,
    governance::record,
    platform_facts::{one, restored},
    possible_actions::ManagerActions,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};

const TURN: &str = "turn";
const PREVIEWS: &str = "previews";
const IDLE: &str = "idle";
const RECHECK: &str = "recheck";
/// Kept across a registered wait; the rest of the checkpoint belongs to that wait.
const CARRIED: &[&str] = &[
    TURN,
    PREVIEWS,
    IDLE,
    RECHECK,
    "refusals",
    crate::controller_updates::SEEN,
    crate::controller_messages::HANDED_OVER,
    crate::runtime_adoption::FAILED_SWITCH,
    crate::runtime_decisions::KEPT,
];
/// Pause before the turn that follows the first, second and third unchanged ending. One
/// more unchanged ending stops the manager: this is loop fuel, not a limit on work.
const IDLE_PAUSES_MS: [u64; 3] = [0, 30_000, 120_000];
/// When a wait that nobody is known to end is looked at again. What only takes a moment,
/// like a worker that is still stopping, is over by then. Whatever is left needs a person.
const RECHECK_PAUSES_MS: [u64; 2] = [15_000, 60_000];

pub(crate) enum Idle {
    /// Everything left is someone else's move: the platform waits for its event, and looks
    /// again at the given time when nobody is known to make that move.
    Wait { recheck: Option<u64> },
    /// Work remains: start a turn now, or at the given time.
    Again { at: u64 },
    /// Nothing moved for as many turns as the fuel allows.
    Stalled(String),
}

/// `finished` is false for a wait that leaves offered work behind.
pub(crate) fn carried(checkpoint: &Value, finished: bool) -> Vec<(&'static str, Value)> {
    // A registered wait ends the count of turns that ended with nothing moved, unless the
    // work it leaves behind starts the manager again at once.
    CARRIED
        .iter()
        .filter(|key| (**key != IDLE || !finished) && !checkpoint[**key].is_null())
        .map(|key| (*key, checkpoint[*key].clone()))
        .collect()
}

/// Internal bookkeeping is not part of the handoff a successor session reads.
pub(crate) fn hide_internal(checkpoint: &mut Value) {
    if let Some(fields) = checkpoint.as_object_mut() {
        for key in CARRIED {
            fields.remove(*key);
        }
    }
}

pub(crate) fn set(controller: &mut WorkflowController, key: &str, value: Value) {
    if !controller.checkpoint.is_object() {
        controller.checkpoint = json!({});
    }
    controller.checkpoint[key] = value;
}

/// The preview an applying call depends on.
fn preview_of(method: &str, arguments: &Value) -> Option<&'static str> {
    match method {
        "workflow.change.apply" => Some("workflow.change.preview"),
        "workflow.step.rework" if arguments["rework"].is_object() => {
            Some("workflow.rework.preview")
        }
        _ => None,
    }
}

/// A newer message or fact makes every preview this manager holds a guess.
pub(crate) fn void_previews(controller: &mut WorkflowController, because: &str) {
    if controller.checkpoint[PREVIEWS].is_object() {
        set(controller, PREVIEWS, json!({"voided_by":because}));
    }
}

fn idle_step(checkpoint: &Value, basis: &str, at: u64) -> (usize, Option<u64>) {
    let previous = &checkpoint[IDLE];
    let count = if previous["basis"] == basis {
        previous["count"].as_u64().unwrap_or(0) as usize + 1
    } else {
        1
    };
    (count, IDLE_PAUSES_MS.get(count - 1).map(|pause| at + pause))
}

fn forget_recheck(controller: &mut WorkflowController) {
    if let Some(checkpoint) = controller.checkpoint.as_object_mut() {
        checkpoint.remove(RECHECK);
    }
}

/// The wait now running was registered although nobody is known to end it.
pub(crate) fn unowned_wait(checkpoint: &Value) -> bool {
    checkpoint[RECHECK].is_object()
}

/// Names the state, what was offered and what became of it.
fn diagnosis(actions: &Value, checkpoint: &Value, opening: &str) -> String {
    let names = |key: &str| {
        actions[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                let step = entry["step"].as_str().unwrap_or("流程");
                match (entry["operation"].as_str(), entry["message"].as_str()) {
                    (Some(operation), Some(message)) => format!("{step} {operation}：{message}"),
                    (Some(operation), None) => format!("{step} 可用 {operation}"),
                    _ => format!("{step} 在等{}", entry["missing"].as_str().unwrap_or("事件")),
                }
            })
            .collect::<Vec<_>>()
    };
    let calls = checkpoint[TURN]["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|call| {
            format!(
                "{}{}",
                call["method"].as_str().unwrap_or_default(),
                call["code"]
                    .as_str()
                    .map_or_else(|| " 成功".to_owned(), |code| format!(" 被拒 {code}"))
            )
        })
        .collect::<Vec<_>>();
    let mut text = opening.to_owned();
    for (label, items) in [
        ("仍可做", names("available")),
        ("已被拒绝", names("refused")),
        ("在等", names("waiting")),
    ] {
        if !items.is_empty() {
            text.push_str(&format!("{label}：{}。", items.join("；")));
        }
    }
    text.push_str(&if calls.is_empty() {
        "最近一轮没有提交任何操作。".to_owned()
    } else {
        format!("最近一轮的操作：{}。", calls.join("、"))
    });
    if let Some(summary) = checkpoint["summary"].as_str() {
        text.push_str(&format!("主管说明：{summary}。"));
    }
    text.push_str("请补充指令，或接管后处理上列事项。");
    text
}

impl Engine {
    /// Adds the list to an inspection: the whole tree for the root, its own part for a child.
    pub(crate) fn attach_possible_actions(
        &self,
        call: &ConfigurationRecord,
        controller: &WorkflowController,
        target: &str,
        result: &mut Value,
    ) -> Result<()> {
        let (_, _, session) = self.controller_instance_session(controller)?;
        let ManagerActions { mut view, .. } =
            self.manager_actions(&call.definition_id, controller, session.as_ref())?;
        if controller.root_instance_id.as_deref() != Some(target) {
            for key in ["available", "waiting", "later"] {
                if let Some(entries) = view[key].as_array_mut() {
                    entries.retain(|entry| entry["instance_id"] == target);
                }
            }
        }
        // The page keeps its name for old skills but no longer promises what policy denies.
        if let Some(allowed) = result["allowed_actions"].as_array_mut() {
            allowed.retain(|action| {
                action.as_str().is_some_and(|operation| {
                    controller.policy.allowed_operations.contains(operation)
                        && !controller.policy.human_operations.contains(operation)
                })
            });
            for entry in view["available"].as_array().into_iter().flatten() {
                let operation = json!(crate::controllers::operation(
                    entry["operation"].as_str().unwrap_or_default()
                ));
                if !allowed.contains(&operation) {
                    allowed.push(operation);
                }
            }
        }
        result["possible_actions"] = view;
        Ok(())
    }

    /// Writes down what a finished call changed about the manager's own position. Plain
    /// reads leave no trace, so an inspection never moves the controller's revision.
    pub(crate) fn note_manager_call(
        &self,
        call: &ConfigurationRecord,
        controller: &mut WorkflowController,
    ) -> Result<()> {
        let data = &call.data;
        let method = data["method"].as_str().unwrap_or_default();
        let failed = data["status"] == "failed";
        let preview = matches!(
            method,
            "workflow.change.preview" | "workflow.rework.preview"
        );
        if (!failed && control_query(method) && !preview)
            || matches!(method, "workflow.controller.wait" | "workflow.service" if !failed)
            || controller.root_instance_id.is_none()
        {
            return Ok(());
        }
        let turn = &data["turn_id"];
        let mut calls = if controller.checkpoint[TURN]["turn_id"] == *turn {
            controller.checkpoint[TURN]["calls"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        } else {
            vec![]
        };
        let arguments = &data["arguments"];
        calls.push(
            json!({"method":method,"execution_id":arguments["execution_id"],
            "code":if failed {data["error"]["code"].clone()} else {Value::Null}}),
        );
        set(controller, TURN, json!({"turn_id":turn,"calls":calls}));
        if failed {
            return self.remember_refused_offer(
                &call.definition_id,
                controller,
                method,
                arguments,
                &data["error"],
            );
        }
        if preview {
            let root = controller.root_instance_id.as_deref().unwrap_or_default();
            let head = one(self.store.as_ref(), "workflow_root_event", root)?.revision;
            let mut previews = controller.checkpoint[PREVIEWS].clone();
            if !previews.is_object() || !previews["voided_by"].is_null() {
                previews = json!({});
            }
            previews[method] = json!({"head":head});
            set(controller, PREVIEWS, previews);
        }
        Ok(())
    }

    /// Refuses to act on a preview that a later message or result has overtaken, and names
    /// what overtook it. A person's signature on the exact request stands on its own.
    pub(crate) fn require_current_preview(
        &self,
        controller_id: &str,
        controller: &WorkflowController,
        method: &str,
        arguments: &Value,
    ) -> Result<()> {
        let Some(preview) = preview_of(method, arguments) else {
            return Ok(());
        };
        if arguments["decision_ref"].is_string() {
            return Ok(());
        }
        let outdated = |because: &str| {
            Err(err(
                "preview_outdated",
                format!(
                    "{because}。预演的依据已变化，本次未执行。先核对新内容，仍需要时重新调用 {preview}"
                ),
            ))
        };
        let inbox = one(
            self.store.as_ref(),
            "controller_pending_inputs",
            controller_id,
        )?;
        if inbox
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.is_empty())
        {
            return outdated("操作员有未读的新消息，先用 workflow.controller.wait 读取");
        }
        let previews = &controller.checkpoint[PREVIEWS];
        if let Some(because) = previews["voided_by"].as_str() {
            return outdated(because);
        }
        let (Some(head), Some(root)) = (
            previews[preview]["head"].as_u64(),
            controller.root_instance_id.as_deref(),
        ) else {
            return Ok(());
        };
        let (events, _, _) = crate::controller_events::native_events(
            self,
            root,
            head,
            Some((controller_id, controller.epoch)),
        )?;
        match events
            .iter()
            .find_map(|event| crate::controller_events::new_evidence(&event["source"]))
        {
            Some(evidence) => outdated(&evidence),
            None => Ok(()),
        }
    }

    /// A command names an execution the plan has since replaced: say which one is current.
    pub(crate) fn require_live_execution(
        &self,
        instance: &WorkflowHeaderFacts,
        arguments: &Value,
    ) -> Result<()> {
        let Some(id) = arguments["execution_id"].as_str() else {
            return Ok(());
        };
        if instance.instance.steps.iter().any(|step| step.id == id) {
            return Ok(());
        }
        let history = one(self.store.as_ref(), "workflow_history_source", id)?;
        if history.value.is_none() {
            return Ok(());
        }
        let archived = restored(self, &history)?;
        if archived.data["workflow_instance_id"] != instance.record.id {
            return Ok(());
        }
        let current = instance
            .instance
            .steps
            .iter()
            .find(|step| archived.data["node_id"] == step.node_id)
            .map_or_else(String::new, |step| {
                format!(
                    "步骤 {} 的当前执行为 {}，状态 {}。",
                    step.step,
                    step.id,
                    json!(step.status).as_str().unwrap_or_default()
                )
            });
        Err(err(
            "execution_archived",
            format!(
                "执行 {id} 已归档，不再接受操作。{current}可用动作见 workflow.inspect 的 possible_actions"
            ),
        ))
    }

    /// Decides what follows a turn that ended without a registered wait.
    pub(crate) fn after_unfinished_turn(
        &self,
        commit: &mut WorkflowCommit<'_>,
        row: &ConfigurationRecord,
        controller: &mut WorkflowController,
        session: Option<&Session>,
    ) -> Result<Idle> {
        let actions = self.manager_actions(&row.id, controller, session)?;
        if let Some(reason) = actions.stop {
            return Ok(Idle::Stalled(reason));
        }
        if actions.due == 0 && actions.held > 0 {
            return Ok(
                match self.recheck_wait(commit, row, controller, &actions)? {
                    Ok(recheck) => Idle::Wait { recheck },
                    Err(reason) => Idle::Stalled(reason),
                },
            );
        }
        let (count, at) = idle_step(&controller.checkpoint, &actions.basis, now());
        // Nothing to do and nothing to wait for cannot improve with another turn.
        let at = at.filter(|_| actions.due > 0);
        let Some(at) = at else {
            let opening =
                format!("团队主管连续 {count} 轮结束时流程状态没有变化，已停止再次派发。");
            let reason = diagnosis(&actions.view, &controller.checkpoint, &opening);
            self.notify_stalled_manager(commit, row, controller, &actions.basis, &reason)?;
            return Ok(Idle::Stalled(reason));
        };
        set(
            controller,
            IDLE,
            json!({"basis":actions.basis,"count":count}),
        );
        Ok(Idle::Again { at })
    }

    /// Nobody may wait for an event that nothing will ever cause. While someone is known to
    /// end the wait this returns no time. Otherwise it returns when to look again, and in the
    /// end the reason to stop with, after telling the person in charge.
    pub(crate) fn recheck_wait(
        &self,
        commit: &mut WorkflowCommit<'_>,
        row: &ConfigurationRecord,
        controller: &mut WorkflowController,
        actions: &ManagerActions,
    ) -> Result<std::result::Result<Option<u64>, String>> {
        if actions.moving {
            forget_recheck(controller);
            return Ok(Ok(None));
        }
        let previous = &controller.checkpoint[RECHECK];
        let looked = if previous["basis"] == actions.basis {
            previous["count"].as_u64().unwrap_or(0) as usize
        } else {
            0
        };
        if let Some(pause) = RECHECK_PAUSES_MS.get(looked) {
            set(
                controller,
                RECHECK,
                json!({"basis":actions.basis,"count":looked + 1}),
            );
            return Ok(Ok(Some(now() + pause)));
        }
        forget_recheck(controller);
        let reason = diagnosis(
            &actions.view,
            &controller.checkpoint,
            "流程在等待，但没有任何人或平台任务会让它继续。",
        );
        self.notify_stalled_manager(commit, row, controller, &actions.basis, &reason)?;
        Ok(Err(reason))
    }

    /// Everything left belongs to someone else: register the watches a wait would have.
    pub(crate) fn wait_for_the_others(
        &self,
        commit: &mut WorkflowCommit<'_>,
        row: &ConfigurationRecord,
        controller: &mut WorkflowController,
        turn: &str,
        recheck: Option<u64>,
    ) -> Result<()> {
        let root = controller.root_instance_id.clone().unwrap_or_default();
        let kept = carried(&controller.checkpoint, true);
        controller.checkpoint = json!({"summary":"主管结束本轮时已没有可做的动作，由平台登记等待","waiting_for":[],"turn_id":turn});
        for (key, value) in kept {
            controller.checkpoint[key] = value;
        }
        crate::controller_updates::seen(&mut controller.checkpoint);
        let (reads, watches) = crate::workflow_delegation::watch(self, &root)?;
        commit.witness(reads)?;
        if !watches.is_empty() {
            controller.checkpoint["delegations"] = json!(
                crate::workflow_delegation::observed_watches(commit, &row.id, turn, watches)?
            );
            controller.checkpoint["delegation_observed"] = json!(true);
        }
        let held = self.manager_externally_held(&root)?;
        if !held.is_empty() {
            controller.checkpoint["external_watch"] = json!(held);
        }
        controller.run_state = "waiting".into();
        controller.wait_turn_id = Some(turn.to_owned());
        controller.wait_deadline = recheck;
        controller.reason.clear();
        Ok(())
    }

    pub(crate) fn notify_stalled_manager(
        &self,
        commit: &mut WorkflowCommit<'_>,
        row: &ConfigurationRecord,
        controller: &WorkflowController,
        basis: &str,
        reason: &str,
    ) -> Result<()> {
        let Some(root) = controller.root_instance_id.as_deref() else {
            return Ok(());
        };
        let id = format!("controller-stalled:{}:{basis}", row.id);
        let existing = one(self.store.as_ref(), "governance", &id)?;
        commit.witness([version(&existing)])?;
        // Nobody attends a silent run: its state carries the reason.
        if existing.value.is_some() || self.silent_run(root)? {
            return Ok(());
        }
        let workflow = WorkflowHeaderFacts::read(self, root)?;
        let title = "团队主管未能推进流程";
        let mut notice = record(
            "controller_interaction",
            row.id.clone(),
            row.scope.clone(),
            title.into(),
            1,
            None,
            json!({"instance_id":root,"plan_revision_id":workflow.instance.active_plan_revision_id,
                "interaction":{"title":title,"background":reason,
                    "requested_action":"补充指令，或接管后处理列出的事项",
                    "completed_work":"平台已按递增间隔重复派发主管","review_summary":"流程状态在这些轮次之间没有变化",
                    "materials":[],"evidence":[]}}),
            true,
        );
        notice.id = id;
        commit.insert_record(&notice)
    }
}

/// What the next turn is told about the one that ended early.
pub(crate) fn unfinished(checkpoint: &Value) -> Option<Value> {
    let idle = &checkpoint[IDLE];
    let count = idle["count"].as_u64()?;
    Some(json!({"unchanged_turns":count,
        "calls":checkpoint[TURN]["calls"],
        "instruction":"上一轮结束时还有 possible_actions.available 列出的事项，流程状态没有变化。本轮逐项处理，不能处理的写明原因，最后登记 workflow.controller.wait"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registered_wait_keeps_what_was_decided_about_the_runtime() {
        let checkpoint = json!({"summary":"等待","runtime_kept":{"configuration_ref":"c"},
            "runtime_switch_failed":{"message":"不支持","configuration_ref":"c"}});
        let kept = carried(&checkpoint, true);
        for key in ["runtime_kept", "runtime_switch_failed"] {
            assert!(
                kept.contains(&(key, checkpoint[key].clone())),
                "{key} {kept:?}"
            );
        }
    }

    #[test]
    fn unchanged_endings_wait_longer_and_then_stop() {
        let mut checkpoint = json!({});
        let mut pauses = vec![];
        for _ in 0..4 {
            let (count, at) = idle_step(&checkpoint, "same", 1_000);
            pauses.push(at.map(|at| at - 1_000));
            checkpoint = json!({"idle":{"basis":"same","count":count}});
        }
        assert_eq!(pauses, [Some(0), Some(30_000), Some(120_000), None]);
        assert_eq!(idle_step(&checkpoint, "moved", 1_000), (1, Some(1_000)));
    }

    #[test]
    fn the_diagnosis_names_the_state_the_offers_and_the_refusals() {
        let text = diagnosis(
            &json!({"available":[{"step":"check","operation":"workflow.step.retry"}],
                "refused":[{"step":"build","operation":"workflow.step.rework","message":"评审未被拒绝"}],
                "waiting":[{"step":"sign","missing":"人的签署"}]}),
            &json!({"turn":{"calls":[{"method":"workflow.change.preview","code":"blocked"}]}}),
            "主管连续 4 轮没有推进流程。",
        );
        for part in [
            "连续 4 轮",
            "check 可用 workflow.step.retry",
            "评审未被拒绝",
            "sign 在等人的签署",
            "workflow.change.preview 被拒 blocked",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn a_registered_wait_keeps_the_managers_own_records() {
        let mut checkpoint = json!({"summary":"等","refusals":[1],"turn":{"calls":[]}});
        let kept = carried(&checkpoint, true);
        assert_eq!(kept.len(), 2);
        hide_internal(&mut checkpoint);
        assert_eq!(checkpoint, json!({"summary":"等"}));
    }
}
