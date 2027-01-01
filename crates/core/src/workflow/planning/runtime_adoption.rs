//! Resuming a run on the harness and model its project has saved now.
//! One command takes the manager over, waits for a safe point and then switches the root,
//! its live child workflows and the manager in a single commit. Until that commit nothing
//! of the frozen runtime changes, so a refused or failed switch leaves the run resumable.
use crate::{
    concurrency::*,
    governance::record,
    platform_facts::{one, restored},
    runtime_decisions::{KEPT, chosen_by_a_person},
    runtime_members::{Assessment, session_busy},
    runtime_targets::{RoleRuntime, SavedRuntime, saved_runtime},
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};
use std::collections::BTreeMap;

const REFUSED: &str = "runtime_switch_refused";
/// A switch the manager asked for does not wait: nobody would answer a step meanwhile.
const UNSETTLED: &str = "runtime_switch_waiting";
/// The saved configuration a manager could not switch to, and why.
pub(crate) const FAILED_SWITCH: &str = "runtime_switch_failed";
const REASON: &str = "按项目当前配置恢复";

/// What a person chose when resuming a manager.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResumeRuntime {
    Project,
    Frozen,
}
impl ResumeRuntime {
    pub fn parse(payload: &Value) -> Result<Self> {
        match payload.get("runtime").map(Value::as_str) {
            None | Some(Some("project")) => Ok(Self::Project),
            Some(Some("frozen")) => Ok(Self::Frozen),
            _ => Err(err(
                "invalid_params",
                "runtime 只能是 project（按项目当前配置）或 frozen（保持原模型）",
            )),
        }
    }
}

/// The paused manager a switch resumes: its stored row, record and state.
pub(crate) struct SwitchedManager {
    pub row: ResourceSnapshot,
    pub source: ConfigurationRecord,
    pub controller: WorkflowController,
}

/// Whether the manager may move its run to what the project has saved: people chose those
/// runtimes, and did so after any other choice they made for this run alone.
fn manager_may_follow(
    state: &ProjectState,
    agents: &BTreeMap<Id, Id>,
    source: &Value,
    controller: &WorkflowController,
    configuration: &ConfigurationRecord,
) -> bool {
    [
        &source["instead_of"],
        &controller.checkpoint[KEPT]["configuration_ref"],
    ]
    .into_iter()
    .all(|seen| chosen_by_a_person(state, configuration, agents, seen.as_str()))
}

/// What a switch works on: the running root, or the root a planning request reserved.
struct Subject {
    root: Id,
    scope: Scope,
    plan_revision: Id,
    control: Value,
    planning: bool,
}

pub(crate) fn refusal_error(refusals: &[Value]) -> Error {
    let lines = refusals
        .iter()
        .map(|item| {
            let name = item["name"]
                .as_str()
                .or_else(|| item["role_ref"].as_str())
                .unwrap_or("流程");
            format!("{name}：{}", item["reason"].as_str().unwrap_or_default())
        })
        .collect::<Vec<_>>()
        .join("；");
    err(
        REFUSED,
        format!("不能按项目当前配置恢复。{lines}。原流程未改变，可选择保持原模型恢复"),
    )
    .with_context("runtime_switch", json!({"refusals":refusals}))
}

pub(crate) fn role_refusal(state: &ProjectState, role: &str, reason: &str) -> Value {
    json!({"role_ref":role,"name":state.configuration(role).map(|row| row.name.clone()).ok(),
        "reason":reason})
}

pub(crate) fn role_views(
    state: &ProjectState,
    roles: &[RoleRuntime],
    orchestrator: Option<&str>,
) -> Vec<Value> {
    roles
        .iter()
        .map(|role| role.view(state, orchestrator))
        .collect()
}

/// What holds a switch back besides the manager's own turn.
fn unsettled(waiting: &[Value]) -> Vec<&Value> {
    waiting
        .iter()
        .filter(|item| item["kind"] != "manager")
        .collect()
}

fn unsettled_error(waiting: &[&Value]) -> Error {
    let lines = waiting
        .iter()
        .map(|item| {
            format!(
                "{}：{}",
                item["name"].as_str().unwrap_or("步骤"),
                item["reason"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("；");
    err(
        UNSETTLED,
        format!("还有步骤没有停在可以切换的位置，流程继续使用原配置。{lines}"),
    )
}

fn assessment_view(state: &ProjectState, view: &Assessment, orchestrator: Option<&str>) -> Value {
    json!({"changed":view.changed(),"refusals":view.refusals,"waiting_for":view.waiting,
        "roles":role_views(state, &view.roles, orchestrator)})
}

impl Engine {
    fn saved_for_root(
        &self,
        catalog: &ProjectState,
        configuration: &ConfigurationRecord,
        root: &WorkflowHeaderFacts,
        manager: Option<&WorkflowController>,
    ) -> Result<SavedRuntime> {
        saved_runtime(catalog, configuration, &self.run_agents(root, manager)?)
    }

    /// The Agent of every role that takes part in the run, its live children included.
    fn run_agents(
        &self,
        root: &WorkflowHeaderFacts,
        manager: Option<&WorkflowController>,
    ) -> Result<BTreeMap<Id, Id>> {
        let mut agents = crate::runtime_members::agents(&root.instance, manager);
        for member in self.live_members(WorkflowHeaderFacts::read(self, &root.record.id)?)? {
            for (role, agent) in &member.instance.role_agent_bindings {
                agents.entry(role.clone()).or_insert_with(|| agent.clone());
            }
        }
        Ok(agents)
    }

    fn project_runtime_view(
        &self,
        catalog: &ProjectState,
        root: &WorkflowHeaderFacts,
        manager: Option<&WorkflowController>,
        configuration: &ConfigurationRecord,
    ) -> Result<(SavedRuntime, Assessment)> {
        let saved = self.saved_for_root(catalog, configuration, root, manager)?;
        let command = Command {
            command_id: "preview-only".into(),
            target: None,
            expected_revision: None,
            payload: json!({}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: root.record.id.clone(),
            },
            self.store.project_id(),
        );
        let method = "query.workflow.change.preview";
        let mut reads = WorkflowCommit::new(self, method, &command, &context)?;
        let root = WorkflowHeaderFacts::read(self, &root.record.id)?;
        let view = self.assess_runtime_switch(&mut reads, catalog, root, manager, &saved)?;
        Ok((saved, view))
    }

    /// Starts the switch for the manager named by a resume command, or returns None when
    /// the project's configuration already is what the run uses.
    pub(crate) fn begin_runtime_adoption(
        &self,
        commit: &mut WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        row: &ConfigurationRecord,
        controller: &WorkflowController,
        catalog: &ConfigurationCatalogSnapshot,
        withdrawn: Option<&str>,
    ) -> Result<Option<Value>> {
        let state = &catalog.state;
        let project = &controller.project_id;
        let Some(configuration) = crate::standards::project_configuration(state, project) else {
            return Ok(None);
        };
        let (subject, saved) = if let Some(id) = &controller.root_instance_id {
            let root = WorkflowHeaderFacts::read(self, id)?;
            if root.active().is_err() {
                return Ok(None);
            }
            let (saved, view) =
                self.project_runtime_view(state, &root, Some(controller), configuration)?;
            if !view.changed() {
                return Ok(None);
            }
            if !view.refusals.is_empty() {
                return Err(refusal_error(&view.refusals));
            }
            self.require_no_other_change(commit, id, withdrawn)?;
            (Subject::of(&root), saved)
        } else {
            let Some(switch) = self
                .planning_switch(controller, state)?
                .filter(|switch| switch.changed)
            else {
                return Ok(None);
            };
            if !switch.refusals.is_empty() {
                return Err(refusal_error(&switch.refusals));
            }
            let request = controller.planning.as_ref().unwrap_or(&Value::Null);
            let subject = Subject {
                root: text(request, "instance_id")?,
                scope: Scope::project(project),
                plan_revision: "planning".into(),
                control: Value::Null,
                planning: true,
            };
            (subject, switch.saved)
        };
        let mut paused = controller.clone();
        paused.epoch += 1;
        paused.status = "paused".into();
        paused.wakeup_turns = 0;
        paused.reason = "正在按项目当前配置恢复，等待安全点".into();
        crate::workflow_recovery::release_controller(&mut paused);
        self.prepare_controller_turn_cancellation(commit, controller)?;
        let manager = Some((&row.id, paused.epoch));
        let id = insert_change(commit, &subject, &saved, manager)?;
        paused.runtime_change = Some(id.clone());
        commit.replace_record(selected, row.clone(), json!(paused))?;
        self.prepare_controller_lease(commit, &row.id, &paused, false)?;
        Ok(Some(json!({"id":row.id,"runtime":{"change_id":id}})))
    }

    fn require_no_other_change(
        &self,
        commit: &mut WorkflowCommit<'_>,
        root: &str,
        withdrawn: Option<&str>,
    ) -> Result<()> {
        let pending = one(self.store.as_ref(), "workflow_change_pending", root)?;
        if pending
            .value
            .as_ref()
            .is_some_and(|row| row["id"].as_str() != withdrawn)
        {
            return Err(err("change_pending", "运行计划正在变更"));
        }
        commit.witness([version(&pending)])
    }

    /// The configuration an explicit change names has to be the one saved now.
    fn named_configuration<'a>(
        &self,
        state: &'a ProjectState,
        root: &WorkflowHeaderFacts,
        reference: &str,
    ) -> Result<&'a ConfigurationRecord> {
        crate::standards::project_configuration(state, &root.instance.project_id)
            .filter(|row| row.id == reference)
            .ok_or_else(|| {
                err(
                    "revision_conflict",
                    "这不是项目当前保存的配置，请刷新后重新核对",
                )
            })
    }

    /// `workflow.change.apply` with this operation, for a run nobody manages.
    pub(crate) fn apply_project_runtime(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
        reference: &str,
    ) -> Result<Value> {
        let owner = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([root.instance.owner_id, false]).to_string(),
        )?;
        require(
            !owner
                .value
                .as_ref()
                .is_some_and(|row| row["data"]["root_instance_id"] == root.record.id),
            "这个流程由团队主管调度，请通过恢复主管切换",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let mut commit = WorkflowCommit::new(self, "workflow.change.apply", c, context)?;
        commit.authorize(root)?;
        commit.witness([version(&owner), version(&root.header)])?;
        commit.require_no_change(&root.record.id)?;
        let configuration = self.named_configuration(&catalog.state, root, reference)?;
        let (saved, view) = self.project_runtime_view(&catalog.state, root, None, configuration)?;
        let hash = configuration_hash(&(change, &saved, root.record.revision));
        require(
            c.payload["preview_hash"] == context.review_hash(&hash),
            "预演已过期，请保留草稿并重新预演",
        )?;
        require(view.changed(), "运行环境已相同")?;
        if !view.refusals.is_empty() {
            return Err(refusal_error(&view.refusals));
        }
        let id = insert_change(&mut commit, &Subject::of(root), &saved, None)?;
        commit.finish(fingerprint, json!({"id":id,"status":"prepared"}))
    }

    /// The manager that runs this root, with the row that names it.
    fn root_manager(
        &self,
        root: &WorkflowHeaderFacts,
    ) -> Result<Option<(ResourceSnapshot, ConfigurationRecord, WorkflowController)>> {
        let owner = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([root.instance.owner_id, false]).to_string(),
        )?;
        let Some(id) = owner
            .value
            .as_ref()
            .filter(|row| row["data"]["root_instance_id"] == root.record.id)
            .and_then(|row| row["id"].as_str())
        else {
            return Ok(None);
        };
        self.manager_row(id).map(Some)
    }

    fn manager_row(
        &self,
        id: &str,
    ) -> Result<(ResourceSnapshot, ConfigurationRecord, WorkflowController)> {
        let selected = one(self.store.as_ref(), "governance", id)?;
        let row = restored(self, &selected)?;
        let controller = row.decode()?;
        Ok((selected, row, controller))
    }

    /// `workflow.change.apply` with this operation, sent by the manager of the run. A person
    /// saved the configuration; the manager only says when. The manager is stopped, switched
    /// with its steps and resumed in one commit, exactly as if a person had resumed it.
    pub(crate) fn adopt_runtime_as_manager(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
        manager: &str,
    ) -> Result<Value> {
        let reference = change
            .saved_runtime()
            .ok_or_else(|| err("invalid_params", "缺少项目配置"))?;
        require(
            root.instance.parent_execution_id.is_none(),
            "切换对整个流程生效，请填写根流程",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let mut commit = WorkflowCommit::new(self, "workflow.change.apply", c, context)?;
        commit.authorize(root)?;
        commit.witness([version(&root.header)])?;
        let (selected, row, controller) = self.manager_row(manager)?;
        let configuration = self.named_configuration(&catalog.state, root, reference)?;
        let source = self.plan_runtime_source(root)?;
        let agents = self.run_agents(root, Some(&controller))?;
        if !manager_may_follow(&catalog.state, &agents, &source, &controller, configuration) {
            return Err(err(
                "permission_denied",
                "项目当前配置的执行器和模型不是由人选定的，或者人已为本流程另作选择。由主管切换要等人保存新的岗位配置；现在就要切换时，由人接管后按项目当前配置恢复",
            ));
        }
        let (saved, view) =
            self.project_runtime_view(&catalog.state, root, Some(&controller), configuration)?;
        let hash = configuration_hash(&(change, &saved, root.record.revision));
        require(
            c.payload["preview_hash"] == context.review_hash(&hash),
            "预演已过期，请重新预演",
        )?;
        let waiting = unsettled(&view.waiting);
        if !waiting.is_empty() {
            return Err(unsettled_error(&waiting));
        }
        let mut result = self
            .begin_runtime_adoption(&mut commit, &selected, &row, &controller, &catalog, None)?
            .ok_or_else(|| err("blocked", "流程已在使用项目当前配置"))?;
        result["status"] = json!("prepared");
        result["guidance"] = json!(
            "平台停下本轮，把流程和主管一起切到项目当前配置，再以新配置唤醒主管。现在结束本轮，不要重复提交"
        );
        commit.finish(fingerprint, result)
    }

    /// The manager's offer to move the run to the configuration its project saved since, or
    /// what such a move still waits for.
    pub(crate) fn runtime_offer(
        &self,
        root: &WorkflowHeaderFacts,
        controller: &WorkflowController,
    ) -> Result<Option<std::result::Result<Value, Value>>> {
        let catalog = self.store.configuration_snapshot()?;
        let Some(configuration) =
            crate::standards::project_configuration(&catalog.state, &root.instance.project_id)
        else {
            return Ok(None);
        };
        let source = self.plan_runtime_source(root)?;
        if source["configuration_ref"] == configuration.id && source["temporary"] != true {
            return Ok(None);
        }
        let agents = self.run_agents(root, Some(controller))?;
        if !manager_may_follow(&catalog.state, &agents, &source, controller, configuration) {
            return Ok(None);
        }
        let (_, view) =
            self.project_runtime_view(&catalog.state, root, Some(controller), configuration)?;
        if !view.changed() {
            return Ok(None);
        }
        let later = |reason: String| {
            Ok(Some(Err(json!({"kind":"adopt_runtime",
                "instance_id":root.record.id,"reason":reason}))))
        };
        if !view.refusals.is_empty() {
            return later(refusal_error(&view.refusals).message);
        }
        let waiting = unsettled(&view.waiting);
        if !waiting.is_empty() {
            return later(unsettled_error(&waiting).message);
        }
        let failed = &controller.checkpoint[FAILED_SWITCH];
        if failed["configuration_ref"] == configuration.id {
            return later(format!(
                "上次改用项目当前配置没有成功：{}。项目保存新配置后再试",
                failed["message"].as_str().unwrap_or_default()
            ));
        }
        Ok(Some(Ok(json!({"kind":"adopt_runtime",
            "operation":"workflow.change.preview","instance_id":root.record.id,"optional":true,
            "why":"项目保存了新的岗位配置，本流程仍在使用旧的执行器或模型。在旧的不能用、步骤因此反复失败，或操作员要求时切换。只换执行器和模型，需求、标准、权限、计划和已有产物不变。预演成功后照抄回复中 next 的调用提交",
            "arguments":{"instance_id":root.record.id,
                "changeset":{"plan_revision_id":root.instance.active_plan_revision_id,
                    "operations":[{"type":"adopt_project_runtime","configuration_ref":configuration.id}]}},
            "fill":{"changeset.reason":"为什么现在切换"}}))))
    }

    /// The preview of `adopt_project_runtime`: nothing is redone, so no step is affected.
    pub(crate) fn preview_project_runtime(
        &self,
        root: &WorkflowHeaderFacts,
        change: &WorkflowChangeSet,
        reference: &str,
    ) -> Result<Value> {
        change.validate()?;
        require(
            change.plan_revision_id == root.instance.active_plan_revision_id,
            "计划已变化",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let configuration = self.named_configuration(&catalog.state, root, reference)?;
        let manager = self
            .root_manager(root)?
            .map(|(_, _, controller)| controller);
        let (saved, view) =
            self.project_runtime_view(&catalog.state, root, manager.as_ref(), configuration)?;
        let preview_hash = configuration_hash(&(change, &saved, root.record.revision));
        let orchestrator = manager.as_ref().map(|manager| manager.role_ref.as_str());
        let next = (manager.is_some()
            && view.changed()
            && view.refusals.is_empty()
            && unsettled(&view.waiting).is_empty())
        .then(|| {
            json!({"operation":"workflow.change.apply",
                "arguments":{"instance_id":root.record.id,
                    "plan_revision_id":root.instance.active_plan_revision_id,
                    "expected_revision":root.record.revision,
                    "control_version":root.instance.control_version,
                    "changeset":change,"preview_hash":preview_hash}})
        });
        Ok(
            json!({"affected":[],"affected_tickets":[],"must_stop":[],"changeset":change,
            "preview_hash":preview_hash,"next":next,
            "plan_revision_id":root.instance.active_plan_revision_id,
            "runtime":assessment_view(&catalog.state, &view, orchestrator)}),
        )
    }

    /// Drives one pending switch. A conflict with a concurrent write is tried again; every
    /// other error ends the switch and leaves the run on its frozen runtime.
    pub(crate) fn advance_runtime_adoption(&self, selected: &ResourceSnapshot) -> Result<()> {
        match self.try_runtime_adoption(selected) {
            Err(error) if error.retryable_conflict() || error.code == "resource_pending" => Ok(()),
            Err(error) if error.code == "storage" => Err(error),
            Err(error) => match self.fail_runtime_adoption(selected, &error) {
                Err(moved) if moved.retryable_conflict() => Ok(()),
                result => result,
            },
            Ok(()) => Ok(()),
        }
    }

    /// Advances the switch a resume command started and tells the caller where it stands.
    pub(crate) fn settle_runtime_adoption(&self, receipt: Value) -> Result<Value> {
        let Some(change_id) = receipt["runtime"]["change_id"].as_str() else {
            return Ok(receipt);
        };
        // A write next to the command can win the first attempts. The scheduler goes on
        // with whatever is still open after these.
        for _ in 0..3 {
            let selected = one(self.store.as_ref(), "governance", change_id)?;
            if !selected.value.as_ref().is_some_and(|row| {
                matches!(
                    row["data"]["status"].as_str(),
                    Some("prepared" | "waiting_quiescence")
                )
            }) {
                break;
            }
            self.advance_runtime_adoption(&selected)?;
        }
        let change = restored(self, &one(self.store.as_ref(), "governance", change_id)?)?;
        if change.data["status"] == "conflicted" {
            return Err(serde_json::from_value(change.data["error"].clone())
                .unwrap_or_else(|_| err("blocked", "按项目当前配置恢复失败")));
        }
        let controller = one(self.store.as_ref(), "governance", &text(&receipt, "id")?)?;
        Ok(
            json!({"id":receipt["id"],"controller":restored(self, &controller)?.data,
            "approval":null,"runtime":change_view(&change)}),
        )
    }

    fn try_runtime_adoption(&self, selected: &ResourceSnapshot) -> Result<()> {
        let change = restored(self, selected)?;
        let adoption = &change.data["adoption"];
        let saved: SavedRuntime = serde_json::from_value(adoption["saved"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let actor: WorkflowActor = serde_json::from_value(change.data["actor"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let by_manager = asked_by_manager(&change);
        require(
            matches!(actor, WorkflowActor::Human) || by_manager,
            "运行环境切换缺少实际决定者",
        )?;
        let catalog = self.store.configuration_snapshot()?;
        let command = Command {
            command_id: self
                .unspent_command_id(format!("workflow-change-activate:{}", change.id))?,
            target: Some(change.definition_id.clone()),
            expected_revision: None,
            payload: json!({"change_id":change.id}),
        };
        let context = InvocationContext::workflow(actor, self.store.project_id());
        let method = "runtime.workflow.change.activate";
        let mut commit = WorkflowCommit::new(self, method, &command, &context)?;
        commit.witness([
            version(selected),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
        ])?;
        let manager = self.switched_manager(&change)?;
        if adoption["planning"] == true {
            let manager = manager.ok_or_else(|| err("storage", "规划切换缺少主管"))?;
            return self
                .activate_planning_switch(commit, selected, change, &catalog, &saved, manager);
        }
        self.activate_root_switch(commit, selected, change, &catalog, &saved, manager)
    }

    fn switched_manager(&self, change: &ConfigurationRecord) -> Result<Option<SwitchedManager>> {
        let adoption = &change.data["adoption"];
        let Some(id) = adoption["controller_id"].as_str() else {
            return Ok(None);
        };
        let row = one(self.store.as_ref(), "governance", id)?;
        let source = restored(self, &row)?;
        let controller: WorkflowController = source.decode()?;
        require(
            controller.status == "paused"
                && json!(controller.epoch) == adoption["controller_epoch"]
                && controller.runtime_change.as_deref() == Some(change.id.as_str()),
            "主管已由其他操作接管",
        )?;
        Ok(Some(SwitchedManager {
            row,
            source,
            controller,
        }))
    }

    fn activate_root_switch(
        &self,
        mut commit: WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        change: ConfigurationRecord,
        catalog: &ConfigurationCatalogSnapshot,
        saved: &SavedRuntime,
        manager: Option<SwitchedManager>,
    ) -> Result<()> {
        let changes: WorkflowChangeSet = serde_json::from_value(change.data["changeset"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let root = WorkflowHeaderFacts::read(self, &change.definition_id)?;
        root.active()?;
        require(
            root.instance.active_plan_revision_id == changes.plan_revision_id
                && root.instance.control_version == change.data["control_version"],
            "变更的原计划或控制决定已变化",
        )?;
        let controller = manager.as_ref().map(|manager| &manager.controller);
        let view =
            self.assess_runtime_switch(&mut commit, &catalog.state, root, controller, saved)?;
        if !view.refusals.is_empty() {
            return Err(refusal_error(&view.refusals));
        }
        let mut data = change.data.clone();
        let orchestrator = controller.map(|controller| controller.role_ref.as_str());
        data["adoption"]["roles"] = json!(role_views(&catalog.state, &view.roles, orchestrator));
        if asked_by_manager(&change) {
            let waiting = unsettled(&view.waiting);
            if !waiting.is_empty() {
                return Err(unsettled_error(&waiting));
            }
        }
        if !view.waiting.is_empty() {
            return self.record_runtime_wait(selected, change, data, &view.waiting);
        }
        data["adoption"]["waiting_for"] = json!([]);
        let mut switched = None;
        for member in &view.members {
            let is_root = member.facts.record.id == change.definition_id;
            if !member.changed && !is_root {
                continue;
            }
            let next = self.switch_member(&mut commit, member, &change, saved, catalog)?;
            if is_root {
                let preview = self.runtime_preview(&member.facts, &changes, saved, &next.plan)?;
                data["preview"] = json!(preview);
                data["new_plan_revision_id"] = json!(next.active_plan_revision_id);
                switched = Some((&member.facts, next));
            }
        }
        let (root, next) = switched.ok_or_else(|| err("storage", "切换缺少根流程"))?;
        commit.decision(root, None, "change", &changes.reason)?;
        data["status"] = json!("applied");
        let id = change.id.clone();
        commit.replace_record(selected, change, data)?;
        let Some(manager) = manager else {
            let result = json!({"id":id,"status":"applied",
                "plan_revision_id":next.active_plan_revision_id});
            return commit.finish(&fingerprint(&id), result).map(|_| ());
        };
        self.resume_switched_manager(
            commit,
            &id,
            Some((&root.record.id, &next)),
            &catalog.state,
            manager,
        )
    }

    /// Restarts the manager in the commit that switches its runtime.
    pub(crate) fn resume_switched_manager(
        &self,
        mut commit: WorkflowCommit<'_>,
        change: &str,
        root: Option<(&str, &ConfiguredWorkflowInstance)>,
        state: &ProjectState,
        manager: SwitchedManager,
    ) -> Result<()> {
        let SwitchedManager {
            row,
            source,
            mut controller,
        } = manager;
        let payload = json!({});
        let (mut resumed, handoff) =
            self.prepare_controller_restart(&mut commit, &mut controller, root, state, &payload)?;
        resumed.runtime_change = None;
        let scope = source.scope.clone();
        self.prepare_controller_lease(&mut commit, &source.id, &resumed, true)?;
        commit.replace_record(&row, source, json!(resumed))?;
        let prepared = commit.prepare(
            &fingerprint(change),
            json!({"id":change,"status":"applied","epoch":resumed.epoch}),
        )?;
        if let Some((seal, body)) = handoff {
            self.seal_command_changes(prepared, seal, &body, scope)?;
        } else {
            self.store.commit_changes(&prepared)?;
        }
        Ok(())
    }

    /// Records what the switch still waits for, once per change of that list. There is no
    /// deadline: a step may be waiting for a person.
    pub(crate) fn record_runtime_wait(
        &self,
        selected: &ResourceSnapshot,
        change: ConfigurationRecord,
        mut data: Value,
        waiting: &[Value],
    ) -> Result<()> {
        data["status"] = json!("waiting_quiescence");
        data["adoption"]["waiting_for"] = json!(waiting);
        if data == change.data {
            return Ok(());
        }
        self.commit_runtime_change(selected, change, data, "quiesce", None, None)
    }

    fn fail_runtime_adoption(&self, selected: &ResourceSnapshot, error: &Error) -> Result<()> {
        let current = one(self.store.as_ref(), "governance", &selected.resource.id)?;
        if current.revision != selected.revision {
            return Ok(());
        }
        let change = restored(self, &current)?;
        let mut data = change.data.clone();
        data["status"] = json!("conflicted");
        data["error"] = json!(error);
        self.commit_runtime_change(&current, change, data, "conflict", Some(error), None)
    }

    fn commit_runtime_change(
        &self,
        selected: &ResourceSnapshot,
        change: ConfigurationRecord,
        data: Value,
        stage: &str,
        failed: Option<&Error>,
        stuck: Option<&Error>,
    ) -> Result<()> {
        let id = change.id.clone();
        let base = format!("workflow-change-{stage}:{id}:{}", selected.revision);
        let mut command = Command {
            command_id: base.clone(),
            target: Some(change.definition_id.clone()),
            expected_revision: Some(selected.revision),
            payload: json!({"change_id":id}),
        };
        let context = InvocationContext::workflow(
            WorkflowActor::Coordinator {
                source_id: id.clone(),
            },
            self.store.project_id(),
        );
        // The receipt of a coordinator carries its fingerprint, see `WorkflowCommit::prepare`.
        for attempt in 1_u32.. {
            let receipt = format!("{}:{}", command.command_id, configuration_hash(&command));
            if !self.sealed_command_conflicted(&receipt)? {
                break;
            }
            command.command_id = format!("{base}:{attempt}");
        }
        let method = format!("runtime.workflow.change.{stage}");
        let mut commit = WorkflowCommit::new(self, &method, &command, &context)?;
        commit.coordinator_origin =
            Some(json!({"kind":"runtime_coordinator","authorization_id":id}));
        let mut handoff = None;
        if let Some(error) = failed
            && let Some(manager) = change.data["adoption"]["controller_id"].as_str()
        {
            let (row, source, mut controller) = self.manager_row(manager)?;
            if controller.runtime_change.as_deref() == Some(id.as_str()) {
                controller.runtime_change = None;
                controller.reason = format!("按项目当前配置恢复失败：{}", error.message);
                if asked_by_manager(&change) {
                    // Its cancelled turn still ends. Until then nothing about it is decided.
                    if session_busy(&mut commit, controller.session_id.as_deref())? {
                        return Ok(());
                    }
                    if let Some(stuck) = stuck {
                        // Its Agent may be gone by now. Trying again changes nothing, so the
                        // run stays paused with the reason, and a person is told.
                        controller.reason = format!(
                            "{}。主管也不能按原模型恢复：{}",
                            controller.reason, stuck.message
                        );
                        let reason = controller.reason.clone();
                        self.notify_stalled_manager(
                            &mut commit,
                            &source,
                            &controller,
                            &id,
                            &reason,
                        )?;
                    } else {
                        // No person took the run over: its manager goes on as it was.
                        let resumed = self.resume_on_frozen(
                            &mut commit,
                            &change,
                            &source.id,
                            controller,
                            error,
                        );
                        match resumed {
                            Ok(resumed) => (controller, handoff) = resumed,
                            Err(moved) if moved.retryable_conflict() || moved.code == "storage" => {
                                return Err(moved);
                            }
                            // What this attempt prepared is dropped with its commit.
                            Err(blocked) => {
                                let stuck = Some(&blocked);
                                return self.commit_runtime_change(
                                    selected, change, data, stage, failed, stuck,
                                );
                            }
                        }
                    }
                }
                commit.replace_record(&row, source, json!(controller))?;
            }
        }
        let scope = change.scope.clone();
        commit.replace_record(selected, change, data)?;
        let prepared = commit.prepare(&configuration_hash(&command), json!({"id":id}))?;
        if let Some((seal, body)) = handoff {
            self.seal_command_changes(prepared, seal, &body, scope)?;
        } else {
            self.store.commit_changes(&prepared)?;
        }
        Ok(())
    }

    /// The manager whose own switch did not happen, active again on the frozen runtime. It
    /// keeps why, so that the same switch is not offered again unless waiting was the cause.
    fn resume_on_frozen(
        &self,
        commit: &mut WorkflowCommit<'_>,
        change: &ConfigurationRecord,
        id: &str,
        mut controller: WorkflowController,
        error: &Error,
    ) -> Result<(WorkflowController, Option<(ArtifactSeal, String)>)> {
        let root = WorkflowHeaderFacts::read(self, &change.definition_id)?;
        if root.active().is_err() {
            return Ok((controller, None));
        }
        let catalog = self.store.configuration_snapshot()?;
        commit.witness([
            version(&root.header),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
        ])?;
        let (mut next, handoff) = self.prepare_controller_restart(
            commit,
            &mut controller,
            Some((&root.record.id, &root.instance)),
            &catalog.state,
            &json!({}),
        )?;
        next.runtime_change = None;
        if error.code != UNSETTLED {
            crate::controller_progress::set(
                &mut next,
                FAILED_SWITCH,
                json!({"message":error.message,
                    "configuration_ref":change.data["adoption"]["saved"]["configuration_ref"]}),
            );
        }
        self.prepare_controller_lease(commit, id, &next, true)?;
        Ok((next, handoff))
    }

    /// Ends the switch a manager still waits for. A takeover or another choice wins.
    pub(crate) fn withdraw_runtime_adoption(
        &self,
        commit: &mut WorkflowCommit<'_>,
        controller: &mut WorkflowController,
    ) -> Result<Option<Id>> {
        let Some(id) = controller.runtime_change.take() else {
            return Ok(None);
        };
        let selected = one(self.store.as_ref(), "governance", &id)?;
        let change = restored(self, &selected)?;
        if matches!(
            change.data["status"].as_str(),
            Some("prepared" | "waiting_quiescence")
        ) {
            let mut data = change.data.clone();
            data["status"] = json!("withdrawn");
            commit.replace_record(&selected, change, data)?;
        }
        Ok(Some(id))
    }

    /// What a person sees before resuming: the saved selection against the frozen one for
    /// every role, what holds a switch back and what forbids it.
    pub(crate) fn controller_runtime_view(&self, id: &str) -> Result<Value> {
        let source = restored(self, &one(self.store.as_ref(), "governance", id)?)?;
        require(source.r#type == "workflow_controller", "不是经理控制器")?;
        let controller: WorkflowController = source.decode()?;
        let catalog = self.store.configuration_snapshot()?;
        let state = &catalog.state;
        let configuration = crate::standards::project_configuration(state, &controller.project_id);
        let mut view = json!({"controller_id":id,"status":controller.status,
            "root_instance_id":controller.root_instance_id,
            "project_configuration":configuration.map(|row| json!({"id":row.id,
                "version":row.version,"saved_at":row.created_at})),
            "changed":false,"roles":[],"refusals":[],"waiting_for":[],"sessions":[],"change":null});
        if let Some(change) = &controller.runtime_change {
            let change = restored(self, &one(self.store.as_ref(), "governance", change)?)?;
            view["change"] = change_view(&change);
        }
        if controller.workspace_only {
            return Ok(view);
        }
        let shown = if let Some(root) = &controller.root_instance_id {
            let root = WorkflowHeaderFacts::read(self, root)?;
            view["plan"] = self.plan_runtime_source(&root)?;
            let read = WorkflowHeaderFacts::read(self, &root.record.id)?;
            view["sessions"] = json!(self.used_runtimes(state, read, &controller)?);
            let Some(configuration) = configuration.filter(|_| root.active().is_ok()) else {
                return Ok(view);
            };
            let manager = Some(&controller);
            let (_, assessed) = self.project_runtime_view(state, &root, manager, configuration)?;
            assessment_view(state, &assessed, Some(&controller.role_ref))
        } else if let Some(switch) = self.planning_switch(&controller, state)? {
            json!({"changed":switch.changed,"refusals":switch.refusals,
                "roles":role_views(state, &switch.roles, Some(&controller.role_ref))})
        } else {
            return Ok(view);
        };
        for (key, value) in shown.as_object().into_iter().flatten() {
            view[key] = value.clone();
        }
        Ok(view)
    }
}

impl Subject {
    fn of(root: &WorkflowHeaderFacts) -> Self {
        Self {
            root: root.record.id.clone(),
            scope: root.record.scope.clone(),
            plan_revision: root.instance.active_plan_revision_id.clone(),
            control: json!(root.instance.control_version),
            planning: false,
        }
    }
}

fn asked_by_manager(change: &ConfigurationRecord) -> bool {
    change.data["actor"]["kind"] == "controller"
}

fn fingerprint(change: &str) -> String {
    configuration_hash(&("runtime-adoption/v1", change))
}

fn insert_change(
    commit: &mut WorkflowCommit<'_>,
    subject: &Subject,
    saved: &SavedRuntime,
    manager: Option<(&Id, u64)>,
) -> Result<Id> {
    let payload = &commit.command.payload;
    let reason = payload["changeset"]["reason"]
        .as_str()
        .or_else(|| payload["reason"].as_str())
        .filter(|reason| !reason.trim().is_empty())
        .unwrap_or(REASON);
    let changes = WorkflowChangeSet {
        plan_revision_id: subject.plan_revision.clone(),
        operations: vec![WorkflowChangeOperation::AdoptProjectRuntime {
            configuration_ref: saved.configuration_ref.clone(),
        }],
        reason: reason.into(),
    };
    let data = json!({"status":"prepared","changeset":changes,"actor":commit.context.actor(),
        "control_version":subject.control,"root_instance_id":subject.root,
        "origin_command":commit.command,
        "adoption":{"saved":saved,"planning":subject.planning,
            "controller_id":manager.map(|(id, _)| id),
            "controller_epoch":manager.map(|(_, epoch)| epoch),
            "roles":[],"waiting_for":[]}});
    commit.new_record(
        record(
            "workflow_change",
            subject.root.clone(),
            subject.scope.clone(),
            changes.reason.clone(),
            1,
            None,
            data,
            false,
        ),
        "workflow-change",
    )
}

fn change_view(change: &ConfigurationRecord) -> Value {
    let adoption = &change.data["adoption"];
    let status = match change.data["status"].as_str() {
        Some("prepared" | "waiting_quiescence") => "waiting",
        Some("applied") => "applied",
        Some("withdrawn") => "withdrawn",
        _ => "failed",
    };
    json!({"choice":"project","status":status,"change_id":change.id,
        "configuration_ref":adoption["saved"]["configuration_ref"],
        "plan_revision_id":change.data["new_plan_revision_id"],
        "roles":adoption["roles"],"waiting_for":adoption["waiting_for"],
        "error":change.data["error"]})
}
