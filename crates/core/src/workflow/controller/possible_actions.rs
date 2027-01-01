//! The one computed list of what a manager can do now. Every wake-up and every
//! `workflow.inspect` carry it: each entry names its operation, the exact arguments to
//! copy, what the manager itself still has to write and where that comes from. What
//! cannot move yet is listed with what is missing, who holds it and which event frees it.
//! The list is advice: every command repeats its own authorization.
use crate::{
    platform_facts::{one, restored},
    possible_action_steps::{StepOutlook, StepScene},
    workflow_commits::WorkflowHeaderFacts,
    *,
};
use std::collections::{BTreeMap, BTreeSet};

/// What a refused offer says and at which event head it was refused.
const REFUSALS: &str = "refusals";
/// The refusal names the manager's own words, not the state: other words may pass.
const WORDING_CODES: &[&str] = &["duplicate_repair_action", "invalid_params"];
/// Refusals that say nothing about the state the manager acted on.
const TRANSIENT_CODES: &[&str] = &[
    "storage_busy",
    "revision_conflict",
    "resource_pending",
    "retry_in_progress",
    "material_seal_unresolved",
];

pub(crate) struct ManagerActions {
    /// What the manager receives.
    pub view: Value,
    /// Entries the manager has to deal with before it may wait.
    pub due: usize,
    /// Entries someone or something else will move.
    pub held: usize,
    /// Why a silent run stops here: all that is left waits for a person nobody asked.
    pub stop: Option<String>,
    /// Something is known to end the wait: a hold names its mover, or the root itself waits
    /// for a plan change or for a decision a person was asked for.
    pub moving: bool,
    /// Changes when the offers, the holds or the workflow's own events change.
    pub basis: String,
}

/// Which operations this manager may use: its policy and the tools it actually holds.
pub(crate) struct Allowance<'a> {
    pub policy: &'a WorkflowControlPolicy,
    pub tools: Option<BTreeSet<String>>,
}

impl Allowance<'_> {
    fn holds(&self, method: &str) -> bool {
        self.tools
            .as_ref()
            .is_none_or(|tools| tools.contains(method))
    }
    fn direct(&self, method: &str) -> bool {
        let operation = crate::controllers::operation(method);
        self.holds(method)
            && self.policy.allowed_operations.contains(operation)
            && !self.policy.human_operations.contains(operation)
    }
    /// The policy keeps this operation for a person: the manager asks for the decision.
    fn needs_person(&self, method: &str) -> bool {
        let operation = crate::controllers::operation(method);
        self.policy.allowed_operations.contains(operation)
            && self.policy.human_operations.contains(operation)
            && self.direct("workflow.decision.request")
    }

    /// The manager can call the method, or ask a person to allow it.
    pub(crate) fn usable(&self, method: &str) -> bool {
        self.direct(method) || self.needs_person(method)
    }

    /// The entry as this manager may use it, or `None` when it may not use it at all.
    pub(crate) fn offer(&self, entry: Value) -> Option<Value> {
        let method = entry["operation"].as_str().unwrap_or_default().to_owned();
        if self.direct(&method) || (method == "query.workflow_delegation" && self.holds(&method)) {
            return Some(entry);
        }
        if !self.needs_person(&method) {
            return None;
        }
        let arguments = entry["arguments"].clone();
        let mut asked = entry.clone();
        asked["operation"] = json!("workflow.decision.request");
        asked["arguments"] = json!({"instance_id":arguments["instance_id"],
            "plan_revision_id":arguments["plan_revision_id"],
            "expected_revision":arguments["expected_revision"],
            "control_version":arguments["control_version"],
            "operation":method,"arguments":arguments});
        asked["fill"]["interaction"] = json!(
            "写给签署人的说明，七项齐全：title、background、requested_action、completed_work、review_summary、materials、evidence。evidence 至少引用本执行"
        );
        asked["fill"]["reason"] = json!("为什么需要这项决定");
        asked["why"] = json!(format!(
            "{}。策略规定 {method} 由人决定，先请求决定",
            entry["why"].as_str().unwrap_or_default()
        ));
        Some(asked)
    }
}

/// Every argument the entry fixes is the one the call used.
fn same_call(entry: &Value, method: &str, arguments: &Value) -> bool {
    fn covers(expected: &Value, actual: &Value) -> bool {
        match expected {
            Value::Object(fields) => fields.iter().all(|(key, value)| {
                covers(value, &actual[key]) || (key == "instance_id" && actual[key].is_null())
            }),
            Value::Array(items) => actual.as_array().is_some_and(|given| {
                items.len() == given.len()
                    && items
                        .iter()
                        .zip(given)
                        .all(|(item, value)| covers(item, value))
            }),
            _ => expected == actual,
        }
    }
    entry["operation"] == method && covers(&entry["arguments"], arguments)
}

fn offer_key(entry: &Value) -> String {
    configuration_hash(&(&entry["operation"], &entry["arguments"]))
}

/// Remarks and plan changes are different acts. A remark belongs to the acceptance or to
/// a repair and leaves the plan alone.
fn remarks_and_plan(allowance: &Allowance<'_>, root: &WorkflowHeaderFacts) -> Value {
    let mut value = json!({"remarks":"对产物的意见、核验建议和措辞说明都不改计划。结果可接纳时写进 workflow.step.accept 的 reason。需要修订时写进返工的 reason 或 acceptance_requirements。操作员的澄清由平台随步骤下发，不必转述成新节点。"});
    if allowance.direct("workflow.change.preview") {
        let document = &root.instance.plan.document;
        let reviews: BTreeSet<&str> = document
            .review_policies
            .values()
            .map(|policy| policy.review_step.as_str())
            .collect();
        let frozen = document
            .steps
            .iter()
            .filter(|step| {
                step.confirmation == ConfirmationPolicy::Human
                    || reviews.contains(step.key.as_str())
                    || root.instance.steps.iter().any(|execution| {
                        execution.step == step.key
                            && execution.status != StepExecutionStatus::Queued
                    })
            })
            .map(|step| step.key.as_str())
            .collect::<Vec<_>>();
        value["plan_change"] = json!({"operation":"workflow.change.preview",
            "arguments":{"instance_id":root.record.id,"plan_revision_id":root.instance.active_plan_revision_id},
            "fill":{"changeset":"含 plan_revision_id、reason 和 operations。只写要新增或改接的普通步骤"},
            "only_when":"签署范围内确实缺一个步骤，或依赖接错。必须有上一版计划时还没有的新证据（新完成的产物，或未生效的失败回执）",
            "cannot_change":frozen});
    }
    value
}

impl Engine {
    /// The tools a manager session really carries, or `None` while no session is bound.
    pub(crate) fn manager_tools_held(session: Option<&Session>) -> Option<BTreeSet<String>> {
        let lock = session?
            .runtime_binding
            .as_ref()?
            .agent_configuration
            .as_ref()?
            .integration_lock
            .as_ref()?;
        Some(
            lock.platform_tools
                .iter()
                .filter_map(|tool| tool.data["qualified_name"].as_str().map(str::to_owned))
                .collect(),
        )
    }

    /// Computes the list for the whole tree under this manager's root.
    pub(crate) fn manager_actions(
        &self,
        controller_id: &str,
        controller: &WorkflowController,
        session: Option<&Session>,
    ) -> Result<ManagerActions> {
        let root_id = controller
            .root_instance_id
            .as_deref()
            .ok_or_else(|| err("not_found", "尚未启动流程"))?;
        let _scope = self.store.advisory_read_scope();
        let root = WorkflowHeaderFacts::read(self, root_id)?;
        let allowance = Allowance {
            policy: &controller.policy,
            tools: Self::manager_tools_held(session),
        };
        let driver = one(self.store.as_ref(), "workflow_driver_root", root_id)?;
        let commands = driver.value.as_ref().is_none_or(|row| {
            agent_driver(&row["data"]["mode"]) && row["data"]["controller_id"] == controller_id
        });
        let delegations = crate::possible_action_delegations::read(self, root_id)?;
        let approvals: BTreeMap<String, Value> = self
            .controller_step_approvals(root_id)?
            .into_iter()
            .filter_map(|gate| {
                let id = gate["arguments"]["execution_id"].as_str()?.to_owned();
                Some((id, gate))
            })
            .collect();
        let (mut offers, mut waiting, mut later) = (vec![], vec![], vec![]);
        // Whoever paused a workflow resumes it.
        let changing = self.plan_changes(root_id)?;
        let mut moving = root.instance.paused || changing || self.root_awaits_decision(root_id)?;
        let mut cursor = String::new();
        loop {
            let page = self.native_workflow_members(root_id, &cursor)?;
            let Some(last) = page.last() else { break };
            cursor.clone_from(last);
            for id in page {
                let member = if id == root_id {
                    WorkflowHeaderFacts {
                        record: root.record.clone(),
                        instance: root.instance.clone(),
                        header: root.header.clone(),
                    }
                } else {
                    WorkflowHeaderFacts::read(self, &id)?
                };
                if !commands || !self.member_entries(&member, &allowance, &mut offers)? {
                    continue;
                }
                let covered = self.member_segment_nodes(
                    &member,
                    driver.value.as_ref(),
                    controller_id,
                    controller,
                )?;
                let scene = StepScene {
                    engine: self,
                    member: &member,
                    covered: &covered,
                    approvals: &approvals,
                    delegations: &delegations,
                    agent_driven: driver.value.is_some(),
                    allowance: &allowance,
                };
                let mut phases = BTreeSet::new();
                for execution in &member.instance.steps {
                    match scene.outlook(execution)? {
                        StepOutlook::Settled => {}
                        StepOutlook::Later(item) => later.push(item),
                        StepOutlook::Held(item) => waiting.push(item),
                        StepOutlook::Open { entries, held } => {
                            let mut usable = false;
                            let mut moves_without_us = true;
                            for entry in entries {
                                if let Some(phase) = entry["phase"].as_str()
                                    && !phases.insert(phase.to_owned())
                                {
                                    usable = true;
                                    moves_without_us = false;
                                    continue;
                                }
                                if let Some(entry) = allowance.offer(entry) {
                                    usable = true;
                                    moves_without_us &= entry["optional"] == true;
                                    offers.push(entry);
                                }
                            }
                            if !usable || moves_without_us {
                                waiting.push(held);
                            }
                        }
                    }
                }
            }
        }
        for entry in delegations.entries(self, &root)? {
            if let Some(entry) = allowance.offer(entry) {
                offers.push(entry);
            }
        }
        waiting.extend(delegations.waiting());
        if commands && !changing && root.active().is_ok() {
            match self.runtime_offer(&root, controller)? {
                Some(Ok(entry)) => offers.extend(allowance.offer(entry)),
                Some(Err(item)) => later.push(item),
                None => {}
            }
        }
        if changing {
            // Every operation on the run is refused until the platform is done with it.
            offers.clear();
            waiting.push(json!({"reason":"运行计划正在变更",
                "unblocked_by":"平台完成或拒绝这次变更","mover":"platform"}));
        }
        moving |= waiting.iter().any(|entry| entry["mover"].is_string());
        let head = one(self.store.as_ref(), "workflow_root_event", root_id)?.revision;
        let refused = withhold_refused(controller, head, &mut offers);
        let due = offers
            .iter()
            .filter(|entry| entry["optional"] != true)
            .count();
        let mut view = json!({"available":offers,"waiting":waiting});
        if !later.is_empty() {
            view["later"] = json!(later);
        }
        if !refused.is_empty() {
            view["refused"] = json!(refused);
        }
        if commands {
            view["not_a_plan_change"] = remarks_and_plan(&allowance, &root);
        }
        view["wait"] = json!({"operation":"workflow.controller.wait",
            "arguments":{"instance_id":root_id,"plan_revision_id":root.instance.active_plan_revision_id,
                "delivery_id":controller.delivery_id},
            "fill":{"summary":"本轮处理了什么，在等什么"},
            "only_when":if due == 0 {"现在就登记，然后结束本轮"} else {"available 逐项处理完之后"}});
        view["instruction"] = json!(
            "这是现在允许的全部动作。arguments 原样照抄，只补 fill 列出的字段。waiting 里的事项由 unblocked_by 所写的事件唤醒，不要催办、预演或重试。refused 里的调用在状态变化前会被再次拒绝。"
        );
        let held = view["waiting"].as_array().map_or(0, Vec::len);
        let mut stop = (due == 0)
            .then(|| silent_stop(view["waiting"].as_array().map_or(&[][..], Vec::as_slice)))
            .flatten();
        if due == 0 && held == 0 && self.silent_run(root_id)? {
            stop = refused_stop(&refused);
        }
        let keys = view["available"]
            .as_array()
            .into_iter()
            .flatten()
            .map(offer_key)
            .collect::<Vec<_>>();
        let basis = configuration_hash(&(head, keys, held));
        Ok(ManagerActions {
            view,
            due,
            held,
            stop,
            moving,
            basis,
        })
    }

    /// A plan change that was accepted and not applied yet. The platform drives it.
    fn plan_changes(&self, root: &str) -> Result<bool> {
        Ok(one(self.store.as_ref(), "workflow_change_pending", root)?
            .value
            .is_some())
    }

    /// A pending request waits for the person asked.
    fn root_awaits_decision(&self, root: &str) -> Result<bool> {
        let decisions = one(self.store.as_ref(), "workflow_root_decisions", root)?;
        Ok(decisions
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.iter().any(|row| row["status"] == "pending")))
    }

    /// The calls that work now, for a reply that refuses one: those of the same step when it
    /// has any, otherwise all of them. A refused read gets the ids this root can read.
    pub(crate) fn refusal_alternatives(&self, call: &ConfigurationRecord) -> Result<Value> {
        let data = &call.data;
        let code = data["error"]["code"].as_str().unwrap_or_default();
        if TRANSIENT_CODES.contains(&code) {
            return Ok(Value::Null);
        }
        let row = restored(
            self,
            &one(self.store.as_ref(), "governance", &call.definition_id)?,
        )?;
        let controller: WorkflowController = row.decode()?;
        if controller.workspace_only || controller.status != "active" {
            return Ok(Value::Null);
        }
        let Some(root) = controller.root_instance_id.as_deref() else {
            return Ok(Value::Null);
        };
        let method = data["method"].as_str().unwrap_or_default();
        if matches!(
            method,
            "workflow.outputs.read" | "workflow.execution.inspect"
        ) {
            let root = WorkflowHeaderFacts::read(self, root)?;
            let steps = root
                .instance
                .steps
                .iter()
                .map(|step| json!({"step":step.step,"execution_id":step.id,"output_ids":step.outputs.values().collect::<Vec<_>>()}))
                .collect::<Vec<_>>();
            return Ok(json!({"readable":steps,
                "how":"workflow.outputs.read 的 ids 只填 output_ids 里的编号，pointer 只填 JSON 指针，读全文时省略。workflow.execution.inspect 只填 execution_id。其他项目的进度用 query.workflow_delegation"}));
        }
        let (_, _, session) = self.controller_instance_session(&controller)?;
        let actions = self
            .manager_actions(&call.definition_id, &controller, session.as_ref())?
            .view;
        let execution = &data["arguments"]["execution_id"];
        let of_step = |key: &str| {
            actions[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|entry| {
                    execution.is_string()
                        && (entry["execution_id"] == *execution
                            || entry["blocked_execution_id"] == *execution)
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let (own, held) = (of_step("available"), of_step("waiting"));
        if !own.is_empty() || !held.is_empty() {
            return Ok(json!({"available":own,"waiting":held}));
        }
        Ok(
            json!({"available":actions["available"],"waiting":actions["waiting"],
            "wait":actions["wait"],"not_a_plan_change":actions["not_a_plan_change"]}),
        )
    }

    /// Whether the manager of `root` has a move, or what the run waits for: the same list
    /// the manager works from, for a service that reports the state of the run.
    pub fn manager_outlook(&self, root: &str) -> Result<Value> {
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        let Some(id) = driver
            .value
            .as_ref()
            .and_then(|row| row["data"]["controller_id"].as_str())
        else {
            return Ok(Value::Null);
        };
        let selected = one(self.store.as_ref(), "governance", id)?;
        let controller: WorkflowController = restored(self, &selected)?.decode()?;
        let mut outlook = json!({"id":id,"revision":selected.revision,"epoch":controller.epoch,
            "status":controller.status,"run_state":controller.run_state,"reason":controller.reason});
        if controller.root_instance_id.as_deref() != Some(root) {
            return Ok(outlook);
        }
        let (_, _, session) = self.controller_instance_session(&controller)?;
        let actions = self.manager_actions(id, &controller, session.as_ref())?;
        let brief = |key: &str, fields: &[&str]| {
            actions.view[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|entry| {
                    fields
                        .iter()
                        .filter(|field| !entry[**field].is_null())
                        .map(|field| ((*field).to_owned(), entry[*field].clone()))
                        .collect::<serde_json::Map<_, _>>()
                })
                .collect::<Vec<_>>()
        };
        outlook["next"] = json!(brief(
            "available",
            &[
                "kind",
                "step",
                "execution_id",
                "blocked_execution_id",
                "optional"
            ]
        ));
        outlook["waiting"] = json!(brief(
            "waiting",
            &["kind", "step", "execution_id", "missing", "source"]
        ));
        outlook["turn"] = json!(if actions.due > 0 { "manager" } else { "others" });
        Ok(outlook)
    }

    /// The complete list of the manager of `root`, for tests that act on it directly.
    #[cfg(feature = "test-fixtures")]
    pub fn manager_list(&self, root: &str) -> Result<Value> {
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        let id = text(
            &driver.value.as_ref().unwrap_or(&Value::Null)["data"],
            "controller_id",
        )?;
        let controller: WorkflowController =
            restored(self, &one(self.store.as_ref(), "governance", &id)?)?.decode()?;
        let (_, _, session) = self.controller_instance_session(&controller)?;
        let actions = self.manager_actions(&id, &controller, session.as_ref())?;
        let mut view = actions.view;
        view["stop"] = json!(actions.stop);
        view["moving"] = json!(actions.moving);
        Ok(view)
    }

    /// Entries of the instance itself. Returns whether its steps are worth listing.
    fn member_entries(
        &self,
        member: &WorkflowHeaderFacts,
        allowance: &Allowance<'_>,
        offers: &mut Vec<Value>,
    ) -> Result<bool> {
        let instance = &member.instance;
        if instance.cancel_requested
            || matches!(
                instance.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Cancelled
            )
        {
            return Ok(false);
        }
        let arguments = json!({"instance_id":member.record.id,
            "plan_revision_id":instance.active_plan_revision_id,
            "expected_revision":member.record.revision,"control_version":instance.control_version});
        if instance.paused {
            offers.extend(allowance.offer(json!({"kind":"resume","operation":"workflow.resume",
                "instance_id":member.record.id,"arguments":arguments,"optional":true,
                "why":"流程已暂停，步骤不会派发。只在暂停是你为处理本流程而发起时恢复。操作员的暂停由操作员恢复"})));
        } else if self.native_completion_ready(member)? {
            offers.extend(allowance.offer(
                json!({"kind":"complete","operation":"workflow.complete",
                    "instance_id":member.record.id,"arguments":arguments,
                    "why":"全部步骤已接纳，完成条件已满足"}),
            ));
        }
        Ok(true)
    }

    pub(crate) fn member_segment_nodes(
        &self,
        member: &WorkflowHeaderFacts,
        driver: Option<&Value>,
        controller_id: &str,
        controller: &WorkflowController,
    ) -> Result<BTreeSet<Id>> {
        let Some(driver) = driver else {
            return Ok(BTreeSet::new());
        };
        let covered = self.segment_coverage(member, driver, controller_id, controller.epoch)?;
        serde_json::from_value(
            covered
                .value
                .ok_or_else(|| err("storage", "流程委托范围缺失"))?,
        )
        .map_err(|error| err("storage", error.to_string()))
    }

    /// Remembers an offer the platform refused, so that the same state is not offered
    /// the same call again. The controller's own record keeps it across restarts.
    pub(crate) fn remember_refused_offer(
        &self,
        controller_id: &str,
        controller: &mut WorkflowController,
        method: &str,
        arguments: &Value,
        error: &Value,
    ) -> Result<()> {
        let code = error["code"].as_str().unwrap_or_default();
        if TRANSIENT_CODES.contains(&code) || controller.root_instance_id.is_none() {
            return Ok(());
        }
        let actions = self.manager_actions(controller_id, controller, None)?;
        let Some(entry) = actions.view["available"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| same_call(entry, method, arguments))
        else {
            return Ok(());
        };
        let root = controller.root_instance_id.as_deref().unwrap_or_default();
        let head = one(self.store.as_ref(), "workflow_root_event", root)?.revision;
        let key = offer_key(entry);
        let mut kept = controller.checkpoint[REFUSALS]
            .as_array()
            .cloned()
            .unwrap_or_default();
        kept.retain(|row| row["head"] == head && row["offer"] != key);
        kept.push(json!({"offer":key,"head":head,"code":code,"message":error["message"]}));
        if !controller.checkpoint.is_object() {
            controller.checkpoint = json!({});
        }
        controller.checkpoint[REFUSALS] = json!(kept);
        Ok(())
    }
}

/// How the note of a silent run that needs a person begins.
pub(crate) const SILENT_STOP: &str = "静默流程停在需要人决定的事项";

/// The reasons a silent run cannot go on without a person, when nothing else moves it.
fn silent_stop(waiting: &[Value]) -> Option<String> {
    let reasons = waiting
        .iter()
        .map(|entry| {
            (entry["stops_silent_run"] == true)
                .then(|| entry["missing"].as_str())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    (!reasons.is_empty()).then(|| format!("{SILENT_STOP}：{}", reasons.join("；")))
}

/// The platform refused every move that was left and nothing runs: no event will change that.
fn refused_stop(refused: &[Value]) -> Option<String> {
    let reasons = refused
        .iter()
        .filter_map(|entry| entry["message"].as_str())
        .collect::<Vec<_>>();
    (!reasons.is_empty()).then(|| {
        format!(
            "静默流程剩下的动作都被平台拒绝，需要人处理：{}",
            reasons.join("；")
        )
    })
}

/// Takes the refused offers out of the list while nothing has changed since.
fn withhold_refused(
    controller: &WorkflowController,
    head: u64,
    offers: &mut Vec<Value>,
) -> Vec<Value> {
    let mut withheld = vec![];
    for refusal in controller.checkpoint[REFUSALS]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["head"] == head)
    {
        let Some(index) = offers
            .iter()
            .position(|entry| offer_key(entry) == refusal["offer"])
        else {
            continue;
        };
        let wording = WORDING_CODES.contains(&refusal["code"].as_str().unwrap_or_default());
        if wording && offers[index]["fill"].is_object() {
            offers[index]["last_refusal"] = refusal["message"].clone();
            continue;
        }
        let entry = offers.remove(index);
        withheld.push(json!({"operation":entry["operation"],"step":entry["step"],
            "execution_id":entry["execution_id"],"code":refusal["code"],"message":refusal["message"],
            "unblocked_by":"流程出现新的步骤结果、材料、决定或操作员消息"}));
    }
    withheld
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(fill: bool) -> Value {
        let mut entry = json!({"operation":"workflow.step.retry","step":"check","execution_id":"run",
            "arguments":{"instance_id":"root","execution_id":"run","expected_step_revision":4}});
        if fill {
            entry["fill"] = json!({"reason":"…"});
        }
        entry
    }
    fn refused(entry: &Value, head: u64, code: &str) -> WorkflowController {
        let mut controller: WorkflowController = serde_json::from_value(json!({
            "project_id":"p","owner_id":"o","root_instance_id":"root","agent_revision_id":"a","role_ref":"r",
            "harness_permission_ref":"h","policy":WorkflowControlPolicy::default(),"policy_digest":"d",
            "session_id":null,"epoch":1,"status":"active","event_cursor":1,"wakeup_turns":0,"reason":"","bootstrap_epoch":1
        }))
        .unwrap();
        controller.checkpoint = json!({"refusals":[{"offer":offer_key(entry),"head":head,"code":code,"message":"拒绝原因"}]});
        controller
    }

    #[test]
    fn a_silent_run_stops_only_when_nothing_but_a_person_can_move_it() {
        let person = json!({"stops_silent_run":true,"missing":"「签核」有待决问题"});
        let running = json!({"missing":"本轮执行结果"});
        assert!(
            silent_stop(std::slice::from_ref(&person))
                .unwrap()
                .contains("「签核」有待决问题")
        );
        assert_eq!(silent_stop(&[person, running]), None);
        assert_eq!(silent_stop(&[]), None);
    }

    #[test]
    fn a_refused_call_is_withheld_until_something_changes() {
        let mut offers = vec![entry(true)];
        let controller = refused(&offers[0], 7, "blocked");
        let withheld = withhold_refused(&controller, 7, &mut offers);
        assert!(offers.is_empty());
        assert_eq!(withheld[0]["message"], "拒绝原因");
        assert!(refused_stop(&withheld).unwrap().contains("拒绝原因"));
        assert_eq!(refused_stop(&[]), None);
        let mut offers = vec![entry(true)];
        assert!(withhold_refused(&controller, 8, &mut offers).is_empty());
        assert_eq!(offers.len(), 1, "a new event offers it again");
    }

    #[test]
    fn a_refusal_of_the_managers_wording_keeps_the_offer_and_quotes_it() {
        let mut offers = vec![entry(true)];
        let controller = refused(&offers[0], 7, "duplicate_repair_action");
        assert!(withhold_refused(&controller, 7, &mut offers).is_empty());
        assert_eq!(offers[0]["last_refusal"], "拒绝原因");
    }

    #[test]
    fn only_a_call_with_the_offered_arguments_counts_as_the_offer() {
        let offered = entry(true);
        let mut call =
            json!({"execution_id":"run","expected_step_revision":4,"reason":"具体的修复动作"});
        assert!(same_call(&offered, "workflow.step.retry", &call));
        assert!(!same_call(&offered, "workflow.step.rework", &call));
        call["expected_step_revision"] = json!(3);
        assert!(
            !same_call(&offered, "workflow.step.retry", &call),
            "a stale revision is the caller's mistake, not the state's"
        );
    }

    #[test]
    fn policy_and_tools_decide_what_is_offered_and_what_a_person_decides() {
        let mut policy = WorkflowControlPolicy::default();
        let offered = |policy: &WorkflowControlPolicy, tools: Option<&[&str]>| {
            Allowance {
                policy,
                tools: tools.map(|names| names.iter().map(|name| name.to_string()).collect()),
            }
            .offer(entry(true))
        };
        assert!(offered(&policy, None).is_some());
        assert!(offered(&policy, Some(&["workflow.inspect"])).is_none());
        policy.human_operations.insert("retry".into());
        let asked = offered(&policy, None).unwrap();
        assert_eq!(asked["operation"], "workflow.decision.request");
        assert_eq!(asked["arguments"]["operation"], "workflow.step.retry");
        assert_eq!(asked["arguments"]["arguments"]["execution_id"], "run");
        policy.allowed_operations.remove("retry");
        assert!(offered(&policy, None).is_none());
    }
}
