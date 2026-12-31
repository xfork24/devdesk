//! Native controller actions retain literal arguments and their original write
//! versions. Results and reply acknowledgements have immutable journals.
use crate::{
    concurrency::*,
    controllers::{control_query, is_control_tool, native_reply_value, operation},
    governance::{record, update_record},
    platform_facts::{one, restored},
    workflow_commits::WorkflowHeaderFacts,
    workflow_resources::version,
    *,
};

const WAIT_TARGET_HINT: &str = "waiting_for 接受流程 instance_id、步骤名或 execution_id、人工决定回执的 id、分段派发回执的 id，或已发出的跨项目委托的 delegation_id。不填事件名称。可省略 waiting_for 等待当前根事件。";

fn preview_recovery_hint(error: &mut Error) {
    if error.code == "protected_delivery" {
        error.message.push_str("。缺陷确实存在时追加一轮修复：先预演 workflow.change.preview 的 append_repair，再按 next 提交，可直接照抄的参数在 possible_actions。若争议只涉及评审遗漏的证据，且操作员在首轮报告后引用其完整输出 ID 提交了补件，根流程的自动确认只读评审可预演一次证据复核。用 producer_step，producer_output_id 填本轮 report_output_id。核对上游全部保留及补件摘要后按 next 提交，仍需独立复审。");
    } else if error.message == "评审未被拒绝" {
        error.message.push_str("。不可据此退回上游。已暂停、尚待接纳且自动确认的首轮只读评审，如有具体新反例，可对评审本身一次性调用 workflow.step.rework，reason 引用本轮报告的完整输出 ID 并说明反例。省略 rework、preview_hash、decision_ref。核对结果后恢复调度，独立复审，不能指定结论。");
    } else {
        error.message.push_str("。预演未改变计划。先核对 workflow.inspect 返回的 possible_actions。核验建议和措辞意见不走计划变更，缺少新依据时不要重复提交同一变更。");
    }
}

/// Marks an execution in `waiting_for` that the manager will not repeat.
const DISPUTE: &str = "dispute:";

/// The operation under which a refused plan tells how to correct it.
const CORRECT_PLAN: &str = "correct this plan";

/// The call a refusal told the manager to correct.
fn correction_base(refused: &Value) -> Option<&str> {
    refused["error"]["context"]
        .as_array()?
        .iter()
        .find(|note| note["operation"] == CORRECT_PLAN)?["details"]["inputs"]["plan_edits"]["refused_call"]
        .as_str()
}

/// Events keep arriving while a wait is registered. Loop fuel, not a limit.
const NOTICE_ATTEMPTS: usize = 16;

/// The step or delegation an offered call is about.
fn entry_subject(entry: &Value) -> Option<&str> {
    ["execution_id", "blocked_execution_id", "delegation_id"]
        .iter()
        .find_map(|key| entry[*key].as_str())
}

/// The wait a manager registers when it will not make the moves it is offered.
fn dispute(mut wait: Value, ids: &[&str]) -> Value {
    wait["summary"] = json!("写明核对了什么、为什么不应重试或返工、需要谁做什么");
    wait["waiting_for"] = json!(
        ids.iter()
            .map(|id| format!("{DISPUTE}{id}"))
            .collect::<Vec<_>>()
    );
    wait
}

/// Whether an accepted call is progress, as against reading or saying that it waits.
fn advances_work(method: &str) -> bool {
    !crate::controllers::control_query(method)
        && !matches!(
            method,
            "workflow.controller.wait" | "workflow.controller.notify" | "query.workflow_delegation"
        )
}

impl Engine {
    /// Tells a manager whose plan was refused how to correct it without writing it out again.
    fn correctable_plan(&self, call: &ConfigurationRecord, error: Error) -> Result<Error> {
        let inputs = &call.data["arguments"]["inputs"];
        if call.data["method"] != "workflow.start"
            || (inputs["plan"].is_null() && inputs["plan_edits"].is_null())
        {
            return Ok(error);
        }
        let Some(base) = self.correctable_call(call, inputs)? else {
            return Ok(error);
        };
        Ok(error.with_context(
            CORRECT_PLAN,
            json!({"instructions":"只改有问题的部分：再次调用 workflow.start，inputs 只写 plan_edits，其余内容沿用 refused_call 指向的提交。refused_call 与 edits 并列填写。每条修改写 value 或 remove: true。",
                "inputs":{"plan_edits":{"refused_call":base,"edits":[{"path":"/nodes/0/role_ref","value":"..."}]}}}),
        ))
    }

    /// The refused call whose plan the next correction can start from: this one, or the one the
    /// refusal before it named when this one is a correction that leads to no plan.
    fn correctable_call(&self, call: &ConfigurationRecord, inputs: &Value) -> Result<Option<Id>> {
        if self.submitted_plan(&call.definition_id, inputs).is_ok() {
            return Ok(Some(call.id.clone()));
        }
        let read = |id: &str| -> Result<Option<ConfigurationRecord>> {
            let selected = one(self.store.as_ref(), "governance", id)?;
            selected
                .value
                .is_some()
                .then(|| restored(self, &selected))
                .transpose()
        };
        let controller: Option<WorkflowController> = read(&call.definition_id)?
            .map(|row| row.decode())
            .transpose()?;
        let Some(last) = controller.and_then(|c| c.plan_rejections.last().cloned()) else {
            return Ok(None);
        };
        Ok(read(&last)?.and_then(|row| correction_base(&row.data).map(Into::into)))
    }

    pub(crate) fn controller_service_reader(
        controller: &WorkflowController,
        session: Option<&Session>,
    ) -> bool {
        if controller.workspace_only
            || controller.planning.is_some()
            || controller.policy.permits("inspect").is_err()
        {
            return false;
        }
        let Some(binding) = session.and_then(|s| s.runtime_binding.as_ref()) else {
            return false;
        };
        let Some(permissions) = &binding.permissions else {
            return false;
        };
        binding
            .agent_configuration
            .as_ref()
            .and_then(|a| a.integration_lock.as_ref())
            .is_some_and(|l| {
                l.platform_tools.iter().any(|tool| {
                    tool.data["qualified_name"] == "workflow.inspect"
                        && permissions.binding_lock.as_ref().is_none_or(|lock| {
                            crate::configured_workflows::permission_lock_allows_tool(lock, tool)
                        })
                        && [
                            &permissions.harness.policy.tools,
                            &permissions.sandbox.policy.tools,
                        ]
                        .into_iter()
                        .all(|policy| match policy {
                            ToolPermission::AllAvailable => true,
                            ToolPermission::Restricted { allow, deny } => {
                                !deny.contains(&tool.id)
                                    && (allow.is_empty() || allow.contains(&tool.id))
                            }
                        })
                })
            })
    }

    pub(crate) fn controller_service_status(
        &self,
        controller: &WorkflowController,
        root: &WorkflowHeaderFacts,
    ) -> Result<Option<Value>> {
        require(
            !controller.workspace_only
                && controller.root_instance_id.as_deref() == Some(root.record.id.as_str())
                && root.instance.root_instance_id == root.record.id
                && controller.project_id == root.instance.project_id
                && controller.owner_id == root.instance.owner_id,
            "服务状态查询超出主管原工作范围",
        )?;
        controller.policy.permits("inspect")?;
        self.domain_reader
            .as_ref()
            .map_or(Ok(None), |d| d.workflow_service_status(self, root))
    }

    fn execute_controller_notice(
        &self,
        selected: &ResourceSnapshot,
        call: &ConfigurationRecord,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        // Waiting and notifying advance no business. When an event overtakes
        // what was read, read the head and the original actor and delivery again;
        // never reuse old guards. The manager stated none of those versions.
        for attempt in 1.. {
            let _attempt = (method == "workflow.controller.wait")
                .then(|| self.store.observe_query("controller.wait.attempt"));
            match self.execute_controller_notice_once(selected, call, method, args) {
                Err(error)
                    if crate::workflow_controls::overtaken(&error) && attempt < NOTICE_ATTEMPTS => {
                }
                result => return result,
            }
        }
        unreachable!("the final attempt returns")
    }
    fn execute_controller_notice_once(
        &self,
        selected: &ResourceSnapshot,
        call: &ConfigurationRecord,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        let fingerprint = configuration_hash(&(
            "controller-notice/v1",
            &call.id,
            selected.revision,
            method,
            args,
        ));
        let action = format!("{}:action", call.id);
        if let Some(receipt) = self.store.replay_commit(&action, &fingerprint)? {
            return Ok(receipt.result);
        }
        let (mut controller, authority, service_reader) = self.controller_call_guards(call)?;
        require(!controller.workspace_only, "讨论工作台没有根流程控制权")?;
        controller.policy.permits("inspect")?;
        let original = one(self.store.as_ref(), "governance", &call.definition_id)?;
        require(
            authority.require(&original.resource)? == original.revision,
            "经理准备期间已变化",
        )?;
        let row = restored(self, &original)?;
        let c = Command {
            command_id: action,
            target: Some(row.id.clone()),
            expected_revision: Some(original.revision),
            payload: args.clone(),
        };
        let actor = WorkflowActor::Controller {
            controller_id: row.id.clone(),
            session_id: text(&call.data, "session_id")?,
            turn_id: text(&call.data, "turn_id")?,
            epoch: controller.epoch,
        };
        let context = InvocationContext::workflow(actor, Some(controller.project_id.clone()))
            .with_authority(authority)?;
        let mut commit = crate::workflow_commits::WorkflowCommit::new(self, method, &c, &context)?;
        commit.witness([version(selected), version(&original)])?;
        // Whatever the turn wanted to wait for, a person has said something newer.
        if method == "workflow.controller.wait"
            && let Some(result) = crate::controller_messages::hand_over(
                self,
                &mut commit,
                &row.id,
                &mut controller,
                call,
            )?
        {
            commit.replace_record(&original, row, json!(controller))?;
            return commit.finish(&fingerprint, result);
        }
        let root = controller.root_instance_id.clone();
        let root = root
            .as_deref()
            .ok_or_else(|| err("not_found", "经理没有工作流根"))?;
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        require(
            driver.value.as_ref().is_none_or(|driver| {
                driver["data"]["retiring_controller_id"] != call.definition_id
            }),
            "原经理的根调度权已撤销",
        )?;
        commit.witness([version(&driver)])?;
        if method == "workflow.controller.notify" {
            let target = args["instance_id"]
                .as_str()
                .or_else(|| args["id"].as_str())
                .unwrap_or(root);
            let instance = WorkflowHeaderFacts::read(self, target)?;
            require(
                instance.instance.root_instance_id == root,
                format!(
                    "通知必须绑定当前根与计划：instance_id={target} 不属于你管理的流程，请填 {root} 或它的子流程"
                ),
            )?;
            require(
                args["plan_revision_id"] == instance.instance.active_plan_revision_id,
                format!(
                    "通知必须绑定当前根与计划：plan_revision_id 须为 instance_id={target} 的当前计划 {}，实际为 {}",
                    instance.instance.active_plan_revision_id, args["plan_revision_id"]
                ),
            )?;
            commit.witness([version(&instance.header)])?;
            let interaction = self.validate_controller_interaction(
                &mut commit,
                &instance,
                &args["interaction"],
                &json!({}),
            )?;
            let escalation =
                self.workflow_notice_escalation(&mut commit, &instance, &interaction)?;
            let mut notice = record(
                "controller_interaction",
                row.id.clone(),
                row.scope.clone(),
                text(&interaction, "title")?,
                1,
                None,
                json!({"instance_id":target,"plan_revision_id":args["plan_revision_id"],"turn_id":call.data["turn_id"],"interaction":interaction, "recovery_execution_id":escalation}),
                true,
            );
            let id = if let Some(execution) = escalation {
                notice.id = format!("workflow-recovery-escalation:{execution}");
                let existing = one(self.store.as_ref(), "governance", &notice.id)?;
                commit.witness([version(&existing)])?;
                if let Some(raw) = &existing.value {
                    require(
                        raw["type"] == "controller_interaction"
                            && raw["data"]["recovery_execution_id"] == execution,
                        "恢复升级与原执行不符",
                    )?;
                    return commit.finish(
                        &fingerprint,
                        json!({"id":notice.id,"status":"published","reused":true}),
                    );
                }
                commit.insert_record(&notice)?;
                notice.id
            } else {
                commit.new_record(notice, "controller-notice")?
            };
            return commit.finish(&fingerprint, json!({"id":id,"status":"published"}));
        }
        let workflow = WorkflowHeaderFacts::read(self, root)?;
        let wait_arguments = || {
            json!({
                "instance_id":root,"plan_revision_id":workflow.instance.active_plan_revision_id,
                "delivery_id":controller.delivery_id,
                "summary":args["summary"].as_str().unwrap_or("已核对当前流程状态，等待后续事件")
            })
        };
        let missing = ["plan_revision_id", "delivery_id", "summary"]
            .into_iter()
            .filter(|key| {
                args[key]
                    .as_str()
                    .is_none_or(|value| value.trim().is_empty())
            })
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(err("invalid_params",format!(
                "等待流程事件必填 plan_revision_id、delivery_id、summary。缺少 {}。计划使用当前流程的原计划 ID，delivery_id 复制本轮投递。",
                missing.join("、")
            )).with_context("workflow.controller.wait",json!({"retry_arguments":wait_arguments()})));
        }
        if controller.status != "active" || json!(controller.delivery_id) != args["delivery_id"] {
            return Err(err(
                "blocked",
                "等待必须绑定当前经理投递，请使用本轮 delivery_id。",
            )
            .with_context(
                "workflow.controller.wait",
                json!({"retry_arguments":wait_arguments()}),
            ));
        }
        let summary = text(args, "summary")?;
        let waiting: Vec<String> = serde_json::from_value(
            args.get("waiting_for").cloned().unwrap_or(json!([])),
        )
        .map_err(|_| {
            err("invalid_params", WAIT_TARGET_HINT).with_context(
                "workflow.controller.wait",
                json!({"retry_arguments":wait_arguments()}),
            )
        })?;
        // Every event of this root wakes the manager, whatever is listed here, so
        // the list is a note about the wait. A step name means its current
        // execution; a word that names nothing is reported and left out.
        let mut targets = Vec::new();
        let mut unknown = Vec::new();
        // Executions the manager looked into and will not repeat, for the reason in `summary`.
        let mut disputed = std::collections::BTreeSet::new();
        for given in &waiting {
            if let Some(id) = given.strip_prefix(DISPUTE) {
                disputed.insert(id.to_owned());
                continue;
            }
            let name = given
                .split_once(':')
                .filter(|(prefix, _)| {
                    matches!(
                        *prefix,
                        "instance" | "execution" | "segment" | "decision" | "step"
                    )
                })
                .map_or(given.as_str(), |(_, name)| name);
            let step = workflow
                .instance
                .steps
                .iter()
                .rev()
                .find(|step| step.step == name);
            let id = step.map_or(name, |step| step.id.as_str()).to_owned();
            match self.controller_wait_target(root, &row.id, controller.epoch, &id) {
                Ok(versions) => {
                    commit.witness(versions)?;
                    if !targets.contains(&id) {
                        targets.push(id);
                    }
                }
                Err(error) if error.code == "invalid_params" => {
                    unknown.push(given.chars().take(120).collect::<String>());
                }
                Err(error) => return Err(error),
            }
        }
        let waiting = targets;
        let seconds =
            crate::controller_events::wait_seconds(args, controller.policy.timeout_seconds)?;
        let (events, page, consumed) = crate::controller_events::native_events(
            self,
            root,
            controller.source_cursor,
            Some((&row.id, controller.epoch)),
        )?;
        commit.witness([version(&page)])?;
        controller.source_cursor = consumed;
        let mut acknowledged = 0;
        for item in &events {
            let source = &item["source"];
            // The parent dispatch reply reports its own execution. The manager
            // still needs the new child instances to dispatch their entry steps.
            if source["origin_turn_id"] != call.data["turn_id"]
                || crate::controller_events::child_creation_event(source)
            {
                break;
            }
            let Some(id) = source["cause_call_id"].as_str() else {
                break;
            };
            let reply = one(
                self.store.as_ref(),
                "governance",
                &format!("controller-tool-reply:{id}"),
            )?;
            commit.witness([version(&reply)])?;
            if !reply.value.as_ref().is_some_and(|r| {
                r["type"] == "controller_tool_reply"
                    && r["definition_id"] == id
                    && r["data"]["status"] == "delivered"
            }) {
                break;
            }
            controller.source_cursor = item["id"].as_u64().unwrap();
            acknowledged += 1;
        }
        controller.acknowledged_cursor = controller.source_cursor;
        let mut pending = events.len() - acknowledged;
        if pending == 0 && page.revision > controller.source_cursor {
            let (remaining, head, consumed) = crate::controller_events::native_events(
                self,
                root,
                controller.source_cursor,
                Some((&row.id, controller.epoch)),
            )?;
            commit.witness([version(&head)])?;
            controller.source_cursor = consumed;
            pending = remaining.len();
        }
        let (reads, watches) = crate::workflow_delegation::watch(self, root)?;
        commit.witness(reads)?;
        let (_, _, session) = self.controller_instance_session(&controller)?;
        let mut stands = false;
        let mut stop_and_explain = Value::Null;
        let pending_dispatch = if pending == 0 {
            let (mut actionable, exhausted) =
                self.workflow_recovery_attention(&mut commit, &workflow, false)?;
            actionable.retain(|(id, _)| {
                // A diagnosed handoff may wait for its own live recipient.
                // Never hide another operation, an unknown effect or a decision.
                !(workflow.instance.steps.iter().any(|s| {
                    s.id == *id
                        && s.status == StepExecutionStatus::Failed
                        && s.failure.as_ref().is_some_and(|f| {
                            f.code == "needs_manager"
                                && f.effect == ExecutionFailureEffect::NotApplied
                        })
                }) && crate::workflow_delegation::waiting_for_recipient(&watches, id))
            });
            stands = actionable.iter().any(|(id, _)| disputed.contains(id));
            actionable.retain(|(id, _)| !disputed.contains(id));
            if !actionable.is_empty() {
                let ids = actionable
                    .iter()
                    .map(|(id, _)| id.as_str())
                    .collect::<Vec<_>>();
                let stop = dispute(wait_arguments(), &ids);
                return Err(err(
                    "technical_recovery_pending",
                    format!(
                        "请先诊断并处理可恢复执行，再等待相应执行结果：{}。核对后认为不应重试或返工的，按 stop_and_explain 停下并说明理由",
                        ids.join(", ")
                    ),
                )
                .with_context("workflow.controller.wait", json!({"stop_and_explain":stop})));
            }
            self.notify_exhausted_recovery(&mut commit, &row.id, &exhausted)?;
            let mut due = self.manager_pending_dispatch(root, &row.id, &controller)?;
            if due.is_empty() && !controller.workspace_only {
                // Every step is done: no event will come, the manager itself ends the workflow.
                // In a silent run nobody else makes any other move either.
                let silent = self.silent_run(root)?;
                let actions = self.manager_actions(&row.id, &controller, session.as_ref())?;
                for entry in actions.view["available"].as_array().into_iter().flatten() {
                    let about = entry_subject(entry);
                    if entry["kind"] == "complete" {
                        due.push(entry.clone());
                    } else if !silent
                        || entry["optional"] == true
                        || about.is_some_and(|id| {
                            crate::workflow_delegation::waiting_for_recipient(&watches, id)
                        })
                    {
                        continue;
                    } else if about.is_some_and(|id| disputed.contains(id)) {
                        stands = true;
                    } else {
                        due.push(entry.clone());
                    }
                }
                let open = due.iter().filter_map(entry_subject).collect::<Vec<_>>();
                if silent && !open.is_empty() {
                    stop_and_explain = dispute(wait_arguments(), &open);
                }
            }
            due
        } else {
            vec![]
        };
        let status = if pending > 0 {
            "pending_events"
        } else if !pending_dispatch.is_empty() {
            "pending_dispatch"
        } else {
            "waiting"
        };
        // Nothing else to do, and the manager does not agree with what is offered: somebody
        // with the authority to decide has to read its reason.
        let stopped = stands && status == "waiting";
        controller.run_state = if stopped {
            controller.reason = summary.clone();
            "needs_attention"
        } else if status == "waiting" {
            "waiting"
        } else {
            "runnable"
        }
        .into();
        let carried = crate::controller_progress::carried(
            &controller.checkpoint,
            status != "pending_dispatch",
        );
        controller.checkpoint =
            json!({"summary":summary,"waiting_for":waiting,"turn_id":call.data["turn_id"]});
        for (key, value) in carried {
            controller.checkpoint[key] = value;
        }
        crate::controller_updates::seen(&mut controller.checkpoint);
        if !watches.is_empty() && status == "waiting" {
            controller.checkpoint["delegations"] =
                json!(crate::workflow_delegation::observed_watches(
                    &mut commit,
                    &row.id,
                    &text(&call.data, "turn_id")?,
                    watches,
                )?);
            controller.checkpoint["delegation_observed"] = json!(true);
        }
        if status == "waiting" && !controller.workspace_only {
            let held = self.manager_externally_held(root)?;
            if !held.is_empty() {
                controller.checkpoint["external_watch"] = json!(held);
            }
        }
        controller.wait_deadline = if pending_dispatch.is_empty() {
            seconds.map(|s| now() + s * 1000)
        } else {
            None
        };
        controller.wait_turn_id = if pending_dispatch.is_empty() {
            call.data["turn_id"].as_str().map(str::to_owned)
        } else {
            None
        };
        let mut result = json!({"status":if stopped {"stopped"} else {status},"pending":pending,"cursor":controller.source_cursor});
        if !unknown.is_empty() {
            result["waiting_for_ignored"] = json!({"values":unknown,"hint":WAIT_TARGET_HINT});
        }
        if status == "pending_events" {
            // Reading the journal is observational. Only the next controller
            // delivery can advance this cursor. Polling here holds that turn open.
            result["guidance"] = json!(
                "请立即结束本轮，Host 将在下一轮投递待处理事件。不要在本轮重复等待或轮询。workflow.events.read 仅读取历史，不会确认事件或推进投递游标。"
            );
        }
        if status == "waiting"
            && service_reader
            && let Some(current) = self.controller_service_status(&controller, &workflow)?
        {
            if current["awaiting_update"] == true {
                controller.checkpoint["service_watch"] = current.clone();
            }
            // The operation may have completed between inspection and wait.
            result["service_status"] = current;
        }
        let stop = if status == "waiting" {
            let actions = self.manager_actions(&row.id, &controller, session.as_ref())?;
            match actions.stop {
                None if !stopped
                    && !controller.workspace_only
                    && controller.wait_deadline.is_none()
                    && !controller.checkpoint["service_watch"].is_object() =>
                {
                    match self.recheck_wait(&mut commit, &row, &mut controller, &actions)? {
                        Ok(recheck) => {
                            controller.wait_deadline = recheck;
                            None
                        }
                        Err(reason) => Some(reason),
                    }
                }
                stop => stop,
            }
        } else {
            None
        };
        if let Some(reason) = stop {
            controller.run_state = "needs_attention".into();
            controller.reason.clone_from(&reason);
            controller.wait_deadline = None;
            result["status"] = json!("stopped");
            result["reason"] = json!(reason);
        }
        if !pending_dispatch.is_empty() {
            result["pending_dispatch"] = json!(pending_dispatch);
            result["guidance"] = json!(
                "列出的步骤没有活动委托。action 为 accept 的步骤需先核对产物再接纳，不能重新派发。其他步骤按各自计划派发。kind 为 complete 的流程已全部办结，现在就用所列参数调用 workflow.complete 收尾，不会再有事件唤醒你。也可按权限授予新委托。推进各分支后再登记等待。"
            );
        }
        if stop_and_explain.is_object() {
            result["stop_and_explain"] = stop_and_explain;
            result["guidance"] = json!(
                "静默流程没有人答复，这里不能登记等人。按 pending_dispatch 所列的调用处理，依据已签契约、已交材料和平台凭据作出判断。核对后认为都不应照做的，按 stop_and_explain 停下并写明理由，流程会如实显示为已停下。kind 为 complete 的流程直接收尾。"
            );
        }
        commit.replace_record(&original, row, json!(controller))?;
        commit.finish(&fingerprint, result)
    }
    fn controller_wait_target(
        &self,
        root: &str,
        controller: &str,
        epoch: u64,
        id: &str,
    ) -> Result<Vec<ResourceVersion>> {
        // A platform step can share its ID with a platform call. The workflow
        // execution's authority takes precedence over an unrelated call record.
        let owner = one(self.store.as_ref(), "workflow_execution_owner", id)?;
        let (authority, instance_id) = if let Some(instance) = &owner.value {
            (owner.clone(), text(instance, "instance_id")?)
        } else {
            let selected = one(self.store.as_ref(), "governance", id)?;
            if selected.value.is_none() {
                return crate::workflow_delegation::wait_target(self, root, id)?
                    .map(|ticket| vec![ticket])
                    .ok_or_else(|| err("invalid_params", WAIT_TARGET_HINT));
            }
            let object = restored(self, &selected)?;
            let instance_id = match object.r#type.as_str() {
                "workflow_instance" => object.id,
                "workflow_pending_decision" => object.definition_id,
                "workflow_segment" => {
                    require(
                        object.data["actor"]["kind"] == "controller"
                            && object.data["actor"]["controller_id"] == controller
                            && object.data["actor"]["epoch"] == epoch,
                        "等待委托必须属于当前经理授权",
                    )?;
                    object.definition_id
                }
                _ => return Err(err("invalid_params", WAIT_TARGET_HINT)),
            };
            (selected, instance_id)
        };
        let instance = WorkflowHeaderFacts::read(self, &instance_id)?;
        require(
            instance.instance.root_instance_id == root,
            "等待对象不属于当前根实例",
        )?;
        Ok(vec![version(&authority), version(&instance.header)])
    }
    fn controller_call_guards(
        &self,
        call: &ConfigurationRecord,
    ) -> Result<(WorkflowController, ReadSet, bool)> {
        let selected = one(self.store.as_ref(), "governance", &call.definition_id)?;
        let row = restored(self, &selected)?;
        let controller: WorkflowController = row.decode()?;
        require(
            row.r#type == "workflow_controller"
                && controller.status == "active"
                && !controller.plan_exhausted()
                && call.data["epoch"] == controller.epoch
                && controller.session_id.as_deref() == call.data["session_id"].as_str(),
            "原经理资格或代次已撤销",
        )?;
        let lease = one(
            self.store.as_ref(),
            "controller_lease_active",
            &json!([row.id, controller.epoch]).to_string(),
        )?;
        require(lease.revision == 1, "原经理租约已过期")?;
        let driver = controller
            .root_instance_id
            .as_deref()
            .map(|root| one(self.store.as_ref(), "workflow_driver_root", root))
            .transpose()?;
        require(
            !driver
                .as_ref()
                .and_then(|row| row.value.as_ref())
                .is_some_and(|row| row["data"]["retiring_controller_id"] == call.definition_id),
            "原经理的根调度权已撤销",
        )?;
        let (current, instance, session) = self.controller_instance_session(&controller)?;
        let service_reader = Self::controller_service_reader(&controller, session.as_ref());
        require(current, "原经理 Agent 实例已停用或换绑")?;
        let native = self.native_worker_guards(
            &text(&call.data, "session_id")?,
            &text(&call.data, "turn_id")?,
            &text(&call.data, "worker_operation_id")?,
        )?;
        Ok((
            controller,
            native
                .merge([version(&selected), version(&lease)])?
                .merge(instance.versions().iter().cloned())?,
            service_reader,
        ))
    }
    pub(crate) fn drive_native_controller_calls(&self) -> Result<()> {
        self.drive_controller_actions()?;
        self.reply_native_controller_calls()
    }
    /// Drive durable action results independently of reply delivery, including
    /// recovery after an action committed before the provider was notified.
    pub fn drive_controller_actions(&self) -> Result<()> {
        let began = std::time::Instant::now();
        for (visited, selected) in self
            .pending_runtime_records("controller_tool_call", "prepared")?
            .into_iter()
            .enumerate()
        {
            if visited > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            let call = restored(self, &selected)?;
            let result = self.execute_native_controller_action(&selected, &call);
            if result.as_ref().is_err_and(|e| {
                matches!(e.code.as_str(), "storage_busy" | "material_seal_unresolved")
            }) {
                continue;
            }
            let key = ResourceKey::new(
                "governance",
                format!("controller-action-observation:{}", call.id),
            );
            let _admission = self
                .store
                .observe_native_call(&call.id, "native.manager.result");
            let mut observed = record(
                "controller_action_observation",
                call.id.clone(),
                call.scope.clone(),
                "原经理工具结果".into(),
                1,
                None,
                json!({"call_version":version(&selected),"result":result,"issuer":"kernel_controller"}),
                true,
            );
            observed.id = key.id.clone();
            self.store.commit_changes(&PreparedChangeSet {
                command_id: key.id.clone(),
                fingerprint: configuration_hash(&observed.data),
                read_set: ReadSet::new(vec![ResourceVersion {
                    resource: key.clone(),
                    revision: 0,
                }])?,
                changes: vec![ResourceChange {
                    resource: key.clone(),
                    value: self.store.encode_runtime_record(&observed)?,
                }],
                result: json!({"id":observed.id}),
                time: now() as i64,
            })?;
            let mut data = call.data.clone();
            match result {
                Ok(value) => {
                    data["status"] = json!("succeeded");
                    if let Some(basis) = value.get("inspection_basis") {
                        data["inspection_basis"] = basis.clone();
                    }
                    data["receipt"] = value;
                }
                Err(error) => {
                    data["status"] = json!("failed");
                    data["error"] = json!(self.correctable_plan(&call, error)?);
                }
            }
            data["observation_id"] = json!(observed.id);
            // Sampled once with the result: replaying the receipt never re-reads the inbox.
            data["waiting_messages"] = crate::controller_messages::waiting_notice(self, &call)?;
            let mut next = call.clone();
            update_record(&mut next, data);
            let mut update = PreparedChangeSet {
                command_id: format!("controller-action-admit:{}", call.id),
                fingerprint: configuration_hash(&(
                    "controller-action-admit/v1",
                    &call.id,
                    &observed.id,
                )),
                read_set: ReadSet::new(vec![
                    version(&selected),
                    ResourceVersion {
                        resource: key,
                        revision: 1,
                    },
                ])?,
                changes: vec![ResourceChange {
                    resource: selected.resource,
                    value: self.store.encode_runtime_record(&next)?,
                }],
                result: json!({"id":call.id}),
                time: now() as i64,
            };
            self.observe_call_result(&next, &mut update)?;
            if let Err(error) = self.store.commit_changes(&update)
                && !matches!(error.code.as_str(), "revision_conflict" | "storage_busy")
            {
                return Err(error);
            }
        }
        Ok(())
    }
    // Keep the manager's own record and the accepted call observation in one transaction.
    fn observe_call_result(
        &self,
        call: &ConfigurationRecord,
        update: &mut PreparedChangeSet,
    ) -> Result<()> {
        let data = &call.data;
        let selected = one(self.store.as_ref(), "governance", &call.definition_id)?;
        if selected.value.is_none() {
            return Ok(());
        }
        let mut record = restored(self, &selected)?;
        let mut controller: WorkflowController = record.decode()?;
        if controller.status != "active"
            || data["epoch"] != controller.epoch
            || data["session_id"].as_str() != controller.session_id.as_deref()
            || controller.plan_exhausted()
        {
            return Ok(());
        }
        let before = json!(controller);
        self.count_plan_rejection(call, &mut controller)?;
        if !controller.workspace_only {
            self.note_manager_call(call, &mut controller)?;
            if data["status"] == "succeeded" && advances_work(&text(data, "method")?) {
                controller.timeout_restarts = 0;
            }
        }
        if json!(controller) == before {
            return Ok(());
        }
        update_record(&mut record, json!(controller));
        update.read_set = update.read_set.clone().merge([version(&selected)])?;
        update.changes.push(ResourceChange {
            resource: selected.resource,
            value: self.store.encode_runtime_record(&record)?,
        });
        Ok(())
    }

    // Duplicate delivery, stale epochs and an expected signature challenge cost
    // no attempts. Only a committed change or operator action resets the bound.
    fn count_plan_rejection(
        &self,
        call: &ConfigurationRecord,
        controller: &mut WorkflowController,
    ) -> Result<()> {
        let data = &call.data;
        let Some(method) = plan_submission(data) else {
            return Ok(());
        };
        if method == "workflow.start" {
            if controller.planning.is_none() {
                return Ok(());
            }
        } else {
            let Some(root) = &controller.root_instance_id else {
                return Ok(());
            };
            if one(
                self.store.as_ref(),
                "governance",
                &format!("workflow-plan-admission:{root}"),
            )?
            .value
            .is_none()
            {
                return Ok(());
            }
        }
        if data["status"] == "failed" {
            // A new reason means the last one was dealt with: only the same refusal over and
            // over is a manager that gets no further.
            if let Some(last) = controller.plan_rejections.last() {
                let last = one(self.store.as_ref(), "governance", last)?;
                let last = last
                    .value
                    .as_ref()
                    .map(|row| &row["data"]["error"]["message"]);
                if last.is_some_and(|reason| *reason != data["error"]["message"]) {
                    controller.plan_rejections.clear();
                }
            }
            controller.plan_rejections.push(call.id.clone());
        } else {
            controller.plan_rejections.clear();
        }
        Ok(())
    }

    fn execute_native_controller_action(
        &self,
        selected: &ResourceSnapshot,
        call: &ConfigurationRecord,
    ) -> Result<Value> {
        let action = format!("{}:action", call.id);
        let _action = self
            .store
            .observe_native_call(&call.id, "native.manager.action");
        let method = text(&call.data, "method")?;
        let args = &call.data["arguments"];
        if matches!(
            method.as_str(),
            "workflow.controller.wait" | "workflow.controller.notify"
        ) {
            return self.execute_controller_notice(selected, call, &method, args);
        }
        if method == "workflow.service" {
            let fingerprint = configuration_hash(&(&method, &call.id, args));
            if let Some(receipt) = self.store.replay_commit(&action, &fingerprint)? {
                return Ok(receipt.result);
            }
            let (controller, authority, _) = self.controller_call_guards(call)?;
            require(
                !controller.workspace_only && controller.planning.is_none(),
                "请在原工作流启动后调用服务",
            )?;
            let op = match args["action"].as_str() {
                Some("catalog") => "inspect",
                Some("cancel") => "cancel",
                Some("answer") => "input",
                _ => "dispatch",
            };
            controller.policy.permits(op)?;
            require(
                !controller.policy.human_operations.contains(op),
                "本次服务操作必须由操作员处理",
            )?;
            return crate::workflow_delegation::service::execute(
                self,
                &controller,
                authority.merge([version(selected)])?,
                action,
                fingerprint,
                args,
            );
        }
        if method == "workflow.delegation.adopt" {
            // Identical retries after a lost reply recover the already committed result.
            let fingerprint = configuration_hash(&(&method, &call.id, args));
            if let Some(receipt) = self.store.replay_commit(&action, &fingerprint)? {
                return Ok(receipt.result);
            }
            let (controller, authority, _) = self.controller_call_guards(call)?;
            require(
                !controller.workspace_only && controller.planning.is_none(),
                "委托只能由本次执行的主管接收",
            )?;
            controller.policy.permits("accept")?;
            require(
                !controller.policy.human_operations.contains("accept"),
                "本次签收必须由操作员处理",
            )?;
            let revision = args["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "需要委托回报修订"))?;
            return crate::workflow_delegation::review_report(
                self,
                &text(args, "delegation_id")?,
                revision,
                &format!("controller:{}:{}", call.definition_id, call.id),
                &text(args, "report_digest")?,
                Some(crate::workflow_delegation::Adoption {
                    root: controller
                        .root_instance_id
                        .as_deref()
                        .ok_or_else(|| err("not_found", "尚未启动流程"))?,
                    project: &controller.project_id,
                    authority: authority.merge([version(selected)])?,
                    action,
                    fingerprint,
                }),
            );
        }
        let actor = WorkflowActor::Controller {
            controller_id: call.definition_id.clone(),
            session_id: text(&call.data, "session_id")?,
            turn_id: text(&call.data, "turn_id")?,
            epoch: call.data["epoch"]
                .as_u64()
                .ok_or_else(|| err("storage", "原代次缺失"))?,
        };
        let observation = one(
            self.store.as_ref(),
            "governance",
            &format!("controller-action-observation:{}", call.id),
        )?;
        if let Some(raw) = observation.value {
            require(
                raw["type"] == "controller_action_observation"
                    && raw["definition_id"] == call.id
                    && raw["data"]["call_version"] == json!(version(selected)),
                "原调用结果身份不符",
            )?;
            return serde_json::from_value::<Result<Value>>(
                self.store.restore_runtime_record(&raw)?["data"]["result"].clone(),
            )
            .map_err(|e| err("storage", e.to_string()))?;
        }
        let grant_key =
            ResourceKey::new("governance", format!("controller-action-grant:{}", call.id));
        let previous = one(self.store.as_ref(), "governance", &grant_key.id)?;
        // A successful business commit can be read after its caller ended.
        if let Some(raw) = &previous.value {
            let grant = restored(self, &previous)?;
            if grant.data["command"].is_object() {
                let c: Command = serde_json::from_value(grant.data["command"].clone())
                    .map_err(|e| err("storage", e.to_string()))?;
                if let Some(receipt) = self
                    .store
                    .replay_commit(&c.command_id, &command_fingerprint(&method, &c))?
                {
                    // workflow.start persists a compact runtime record. Match
                    // its normal replay path before encoding a manager result.
                    return if method == "workflow.start" {
                        self.store.restore_runtime_record(&receipt.result)
                    } else {
                        Ok(receipt.result)
                    };
                }
            }
            require(
                raw["type"] == "controller_action_grant"
                    && grant.definition_id == call.id
                    && grant.data["method"] == method
                    && grant.data["arguments"] == *args,
                "原工具授权不能换参数",
            )?;
        }
        let (controller, authority, service_reader) = self.controller_call_guards(call)?;
        if controller.planning.is_some() {
            let calls = one(
                self.store.as_ref(),
                "controller_turn_calls",
                &text(&call.data, "turn_id")?,
            )?;
            require(
                calls.revision <= controller.policy.max_tool_calls_per_turn,
                "规划会话单轮工具调用已达预算",
            )?;
            require(
                matches!(
                    method.as_str(),
                    "workflow.start"
                        | "workflow.inspect"
                        | "workflow.controller.wait"
                        | "workflow.controller.notify"
                ),
                format!(
                    "规划期间只能核对目标、请求澄清或提交计划，不能调用 {method}。目标、可用角色和工具都在 workflow.inspect 返回的 planning 中，计划用 workflow.start 提交。计划受理后才能读取项目资料"
                ),
            )?;
        }
        if crate::handler_in_category(&method, ToolCategory::Manager) {
            return self.manager_tool(&controller, call, &method, args);
        }
        // A read-only platform tool shared with step agents. It alone must
        // never qualify a composition for the workflow-controller role.
        if !controller.workspace_only && method == "query.workflow_delegation" {
            controller.policy.permits("inspect")?;
            return crate::workflow_delegation::inspect_bound(
                self,
                &controller.project_id,
                &controller.owner_id,
                controller
                    .root_instance_id
                    .as_deref()
                    .ok_or_else(|| err("not_found", "尚未启动流程"))?,
                args,
            );
        }
        require(
            !controller.workspace_only && is_control_tool(&method),
            "经理未声明此编排工具",
        )?;
        controller.policy.permits(operation(&method))?;
        let root = controller.root_instance_id.as_deref();
        let target = args["instance_id"]
            .as_str()
            .or_else(|| args["id"].as_str())
            .or(root);
        if control_query(&method) {
            if root.is_none() && method == "workflow.inspect" {
                let catalog = self.store.configuration_snapshot()?;
                let owner = crate::work_owners::WorkOwnerFacts::read(
                    self.store.as_ref(),
                    &controller.owner_id,
                )?;
                let expired = controller
                    .planning
                    .as_ref()
                    .and_then(|p| p["expires_at"].as_u64())
                    .is_some_and(|t| t <= now());
                let allowed_actions = if expired { json!([]) } else { json!(["start"]) };
                return Ok(
                    json!({"owner_id":controller.owner_id,"owner_revision":owner.owner.revision,"planning":controller.planning,"expired":expired,"configuration":catalog.state.governance.iter().filter(|r|r.r#type=="project_configuration" && r.definition_id==controller.project_id).max_by_key(|r|r.version),"allowed_actions":allowed_actions}),
                );
            }
            let target = target.ok_or_else(|| err("not_found", "尚未启动流程"))?;
            let source = one(self.store.as_ref(), "workflow_run_authority", target)?;
            require(
                source.value.as_ref().is_some_and(|v| {
                    v["project_id"] == controller.project_id
                        && serde_json::from_value::<Scope>(v["scope"].clone()).is_ok_and(|scope| {
                            scope.project_id() == Some(controller.project_id.as_str())
                        })
                        && v["root_instance_id"].as_str() == root
                }),
                "原查询跨流程根。仅能检查当前根及子流程，跨项目委托进度请使用已授权的 query.workflow_delegation",
            )?;
            let mut params = args.clone();
            params["id"] = json!(target);
            params["project_id"] = json!(controller.project_id);
            if method == "workflow.inspect"
                && params["decision_ref"].is_null()
                && params["view"].is_null()
            {
                params["view"] = json!("summary");
            }
            let mut result = self
                .workflow_control_query(&method, &params)
                .ok_or_else(|| err("method_not_found", "未知编排查询"))?
                .map_err(|mut error| {
                    if matches!(
                        method.as_str(),
                        "workflow.change.preview" | "workflow.rework.preview"
                    ) && (matches!(error.code.as_str(), "blocked" | "invalid_params")
                        || (method == "workflow.rework.preview"
                            && error.code == "protected_delivery"))
                    {
                        preview_recovery_hint(&mut error);
                    }
                    error
                })?;
            if method == "workflow.inspect" && params["decision_ref"].is_null() {
                for execution in result["runtime"]["steps"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    execution.as_object_mut().unwrap().remove("inputs");
                }
                for step in result["steps"].as_array_mut().into_iter().flatten() {
                    step["execution"].as_object_mut().unwrap().remove("inputs");
                }
                result["input_parts"] = json!("workflow.execution.inspect: part=inputs");
                if service_reader
                    && Some(target) == root
                    && let Some(status) = self.controller_service_status(
                        &controller,
                        &WorkflowHeaderFacts::read(self, target)?,
                    )?
                {
                    result["service_status"] = status;
                }
                self.attach_possible_actions(call, &controller, target, &mut result)?;
                let request = configuration_hash(&params);
                let projection = configuration_hash(&result);
                let key = json!([
                    call.definition_id,
                    call.data["turn_id"],
                    request,
                    projection
                ]);
                let previous = one(
                    self.store.as_ref(),
                    "controller_inspection_receipt",
                    &key.to_string(),
                )?;
                if let Some(receipt) = previous.value {
                    return Ok(json!({
                        "status":"unchanged","receipt_ref":receipt["id"],"record":result["record"],
                        "page":result["page"],"children_page":result["children_page"],
                        "guidance":"本轮已读过同一页且流程状态未变。请继续使用原回执，或按 next_arguments 翻页。"
                    }));
                }
                result["inspection_basis"] = json!({"request":request,"projection":projection});
            }
            if method == "workflow.change.preview" {
                result.as_object_mut().unwrap().remove("document");
            }
            return Ok(result);
        }
        let target = if method == "workflow.start" {
            controller.owner_id.clone()
        } else {
            let id = target.ok_or_else(|| err("not_found", "尚未启动流程"))?;
            let actual = WorkflowHeaderFacts::read(self, id)?;
            require(
                Some(actual.instance.root_instance_id.as_str()) == root,
                "原控制命令跨流程根",
            )?;
            if previous.value.is_none() {
                self.require_live_execution(&actual, args)?;
            }
            id.into()
        };
        if previous.value.is_none() {
            self.require_current_preview(&call.definition_id, &controller, &method, args)?;
        }
        let command = if previous.value.is_some() {
            serde_json::from_value(restored(self, &previous)?.data["command"].clone())
                .map_err(|e| err("storage", e.to_string()))?
        } else {
            let expected = args["expected_revision"].as_u64().ok_or_else(|| {
                err(
                    "precondition_required",
                    "工具写入必须携带读取时的原资源版本",
                )
            })?;
            let c = Command {
                command_id: action,
                target: Some(target),
                expected_revision: Some(expected),
                payload: args.clone(),
            };
            let mut grant = record(
                "controller_action_grant",
                call.id.clone(),
                call.scope.clone(),
                "原生经理命令的固定版本".into(),
                1,
                None,
                json!({"method":method,"arguments":args,"command":c,"call_version":version(selected),"authority":authority,"actor":actor}),
                true,
            );
            grant.id = grant_key.id.clone();
            self.store.commit_changes(&PreparedChangeSet {
                command_id: grant_key.id.clone(),
                fingerprint: configuration_hash(&grant.data),
                read_set: authority.merge([version(selected), version(&previous)])?,
                changes: vec![ResourceChange {
                    resource: grant_key,
                    value: self.store.encode_runtime_record(&grant)?,
                }],
                result: json!({"id":grant.id}),
                time: now() as i64,
            })?;
            c
        };
        let original = restored(
            self,
            &one(
                self.store.as_ref(),
                "governance",
                &format!("controller-action-grant:{}", call.id),
            )?,
        )?;
        let original_basis: ReadSet = serde_json::from_value(original.data["authority"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        // The command repeats live authorization and all domain witnesses. Its
        // original native caller lease cannot be replaced by a newer worker.
        let keys = original_basis
            .versions()
            .iter()
            .map(|v| v.resource.clone())
            .collect::<Vec<_>>();
        let actual = self.store.read_resources(&keys)?;
        require(
            actual
                .iter()
                .map(version)
                .eq(original_basis.versions().iter().cloned()),
            "原经理执行资格在准备期间变化",
        )?;
        let frozen = original_basis.merge([
            ResourceVersion {
                resource: ResourceKey::new("governance", &original.id),
                revision: original.revision,
            },
            version(selected),
        ])?;
        self.execute_in_context(
            &method,
            command,
            &InvocationContext::workflow(actor, Some(controller.project_id))
                .with_authority(frozen)?,
        )
    }
    /// What every reply adds to the result itself: the state of the inbox and, for a
    /// refusal, the calls that work instead. Sampled with the first reply and read back
    /// from it afterwards, so that a repeated delivery is the same reply.
    fn reply_context(
        &self,
        call: &ConfigurationRecord,
        success: bool,
    ) -> Result<Vec<(&'static str, Value)>> {
        let id = format!("controller-reply-grant:{}", call.id);
        let replied = one(self.store.as_ref(), "governance", &id)?;
        let (messages, alternatives) = if replied.value.is_some() {
            let receipt = restored(self, &replied)?.data["receipt"].clone();
            let body = &receipt[if success {
                "structured_content"
            } else {
                "error"
            }];
            (
                body["waiting_messages"].clone(),
                body["alternatives"].clone(),
            )
        } else {
            let messages = match &call.data["waiting_messages"] {
                Value::Null => crate::controller_messages::waiting_notice(self, call)?,
                sampled => sampled.clone(),
            };
            let alternatives = if success {
                Value::Null
            } else {
                self.refusal_alternatives(call)?
            };
            (messages, alternatives)
        };
        Ok([
            ("waiting_messages", messages),
            ("alternatives", alternatives),
        ]
        .into_iter()
        .filter(|(_, part)| !part.is_null())
        .collect())
    }
    fn reply_native_controller_calls(&self) -> Result<()> {
        let began = std::time::Instant::now();
        for (visited, work) in self
            .pending_runtime_records("controller_reply_work", "pending")?
            .into_iter()
            .enumerate()
        {
            if visited > 0 && began.elapsed() >= std::time::Duration::from_millis(25) {
                break;
            }
            let work_row = restored(self, &work)?;
            let selected = one(self.store.as_ref(), "governance", &work_row.definition_id)?;
            let call = restored(self, &selected)?;
            if !matches!(call.data["status"].as_str(), Some("succeeded" | "failed")) {
                continue;
            }
            let _delivery = self
                .store
                .observe_native_call(&call.id, "native.manager.delivery");
            let sid = text(&call.data, "session_id")?;
            let session = one(self.store.as_ref(), "session", &sid)?;
            let actual: Session = serde_json::from_value(
                self.store.restore_runtime_value(
                    session
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "回复会话缺失"))?,
                )?,
            )
            .map_err(|e| err("storage", e.to_string()))?;
            let active = self
                .native_worker_guards(
                    &sid,
                    &text(&call.data, "turn_id")?,
                    &text(&call.data, "worker_operation_id")?,
                )
                .ok();
            let success = call.data["status"] == "succeeded";
            let mut value = if success {
                native_reply_value(
                    call.data["method"].as_str().unwrap_or(""),
                    &call.id,
                    call.data["receipt"].clone(),
                )
            } else {
                call.data["error"].clone()
            };
            for (key, part) in self.reply_context(&call, success)? {
                if let Some(result) = value.as_object_mut() {
                    result.insert(key.into(), part);
                }
            }
            let receipt = ToolReceipt {
                invocation_id: call.id.clone(),
                success,
                content: if success {
                    vec![]
                } else {
                    vec![json!({"type":"text","text":value.to_string()})]
                },
                structured_content: success.then_some(value.clone()),
                remote_effect: if success { "applied" } else { "not_applied" }.into(),
                error: (!success).then_some(value),
                origin: Origin::External,
            };
            let key = ResourceKey::new("governance", format!("controller-reply-grant:{}", call.id));
            let previous = one(self.store.as_ref(), "governance", &key.id)?;
            let mut grant = record(
                "controller_reply_grant",
                call.id.clone(),
                call.scope.clone(),
                "经理原生回复资格".into(),
                1,
                None,
                json!({"receipt":receipt,"request_id":call.data["request_id"],"call_version":version(&selected),"issuer":"kernel_controller"}),
                true,
            );
            grant.id = key.id.clone();
            let fresh = if previous.value.is_some() {
                grant = restored(self, &previous)?;
                require(
                    grant.data["receipt"] == json!(receipt)
                        && grant.data["call_version"] == json!(version(&selected)),
                    "原回复不能换结果或版本",
                )?;
                false
            } else {
                let mut reads = ReadSet::new(vec![
                    version(&selected),
                    version(&previous),
                    version(&session),
                ])?;
                if let Some(active) = &active {
                    reads = reads.merge(active.versions().iter().cloned())?;
                }
                self.store
                    .submit_changes(&PreparedChangeSet {
                        command_id: key.id.clone(),
                        fingerprint: configuration_hash(&grant.data),
                        read_set: reads,
                        changes: vec![ResourceChange {
                            resource: key,
                            value: grant.to_storage(),
                        }],
                        result: json!({"id":grant.id}),
                        time: now() as i64,
                    })?
                    .applied
            };
            let observed = if fresh && active.is_some() {
                let result = self
                    .harness
                    .answer_tool_call(&actual, &call.data["request_id"], &receipt)
                    .map(|_| Some(json!({"delivered":true})));
                Some((self.platform_observe(&grant, "reply", &result)?, result))
            } else {
                self.platform_observed(&grant, "reply")?
            };
            let status = if let Some((_, result)) = &observed {
                if result.is_ok() {
                    "delivered"
                } else {
                    "needs_reconciliation"
                }
            } else if active.is_none() {
                if fresh {
                    "worker_unavailable"
                } else {
                    "worker_unavailable_outcome_unknown"
                }
            } else {
                continue;
            };
            let mut reply = record(
                "controller_tool_reply",
                call.id.clone(),
                call.scope.clone(),
                "经理原生回复事实".into(),
                1,
                None,
                json!({"status":status,"grant_id":grant.id,"receipt":receipt,"issuer":"kernel_controller"}),
                true,
            );
            reply.id = format!("controller-tool-reply:{}", call.id);
            let reply_key = ResourceKey::new("governance", &reply.id);
            let mut done = work_row.clone();
            let mut data = done.data.clone();
            data["status"] = json!("completed");
            data["reply_id"] = json!(reply.id);
            update_record(&mut done, data);
            let mut reads = ReadSet::new(vec![
                version(&work),
                ResourceVersion {
                    resource: ResourceKey::new("governance", &grant.id),
                    revision: 1,
                },
                ResourceVersion {
                    resource: reply_key.clone(),
                    revision: 0,
                },
            ])?;
            if let Some((observed, _)) = observed {
                reads = reads.merge([observed])?;
            }
            self.store.commit_changes(&PreparedChangeSet {
                command_id: format!("controller-reply-finish:{}", call.id),
                fingerprint: configuration_hash(&reply.data),
                read_set: reads,
                changes: vec![
                    ResourceChange {
                        resource: reply_key,
                        value: reply.to_storage(),
                    },
                    ResourceChange {
                        resource: work.resource,
                        value: self.store.encode_runtime_record(&done)?,
                    },
                ],
                result: json!({"id":reply.id}),
                time: now() as i64,
            })?;
        }
        Ok(())
    }
}

// Preview is advisory. Its errors are recorded, but a rejected proposal
// must not suspend a previously admitted plan or reset its failure count.
fn plan_submission(data: &Value) -> Option<&str> {
    let method = data["method"].as_str()?;
    if !matches!(method, "workflow.start" | "workflow.change.apply") {
        return None;
    }
    let failed = data["status"] == "failed"
        && data["error"]["code"].as_str().is_some_and(|code| {
            code.starts_with("invalid_")
                || matches!(
                    code,
                    "blocked" | "permission_denied" | "configuration_required" | "not_found"
                )
        });
    let applied = method == "workflow.change.apply" && data["status"] == "succeeded";
    (failed || applied).then_some(method)
}

#[test]
fn a_refused_preview_says_where_to_look_and_that_remarks_change_no_plan() {
    let mut error = err("blocked", "冻结节点");
    preview_recovery_hint(&mut error);
    assert_eq!(error.code, "blocked");
    assert!(error.message.starts_with("冻结节点"));
    assert!(error.message.contains("possible_actions") && error.message.contains("不走计划变更"));
    let mut error = err("blocked", "评审未被拒绝");
    preview_recovery_hint(&mut error);
    assert!(error.message.contains("不可据此退回上游"));
    let mut protected = err("protected_delivery", "已合入工作不能重复执行");
    preview_recovery_hint(&mut protected);
    assert_eq!(protected.code, "protected_delivery");
    assert!(protected.message.contains("已合入工作不能重复执行"));
    assert!(protected.message.contains("report_output_id") && protected.message.contains("补件"));
    assert!(protected.message.contains("append_repair"));
}

#[test]
fn rejected_preview_does_not_suspend_admitted_plan() {
    let mut call =
        json!({"method":"workflow.change.preview","status":"failed","error":{"code":"blocked"}});
    assert_eq!(plan_submission(&call), None);
    for method in ["workflow.start", "workflow.change.apply"] {
        call["method"] = json!(method);
        assert_eq!(plan_submission(&call), Some(method));
    }
    call["status"] = json!("succeeded");
    assert_eq!(plan_submission(&call), Some("workflow.change.apply"));
    call["method"] = json!("workflow.change.preview");
    assert_eq!(plan_submission(&call), None);
}
