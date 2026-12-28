//! Trusted invocation metadata is created at an application boundary, never decoded from RPC.
use crate::*;
/// The Host authenticates credentials. Core owns the project permission matrix.
/// Named approvers act on a frozen request only, never by direct step mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRole {
    Operator,
    Approver,
    Auditor,
    Service,
    ReleaseExecutor,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectGrant {
    pub project_id: Id,
    pub role: ProjectRole,
    pub version: u64,
}
impl ProjectGrant {
    pub fn permits(&self, method: &str) -> bool {
        if self.role == ProjectRole::ReleaseExecutor {
            return matches!(
                method,
                "query.workflow_improvement" | "workflow.improvement.release"
            );
        }
        match method {
            "query.workflow_instance" | "query.workflow_record" | "query.workflow_executions" => {
                true
            }
            "query.project_workflow_summary" => self.role != ProjectRole::Service,
            "query.agent_messages" | "query.workflow_improvement" => {
                matches!(self.role, ProjectRole::Operator | ProjectRole::Auditor)
            }
            "workflow.decision.request"
            | "agent.channel.configure"
            | "conversation.send"
            | "workflow.improvement.decide"
            | "workflow.improvement.experience"
            | "workflow.improvement.configure"
            | "workflow.improvement.rollback"
            | "workflow.improvement.release"
            | "workflow.pause"
            | "workflow.resume"
            | "workflow.step.dispatch" => self.role == ProjectRole::Operator,
            "workflow.decision.resolve"
            | "query.discussion_rules"
            | "conversation.confirm_rules" => self.role == ProjectRole::Approver,
            _ => false,
        }
    }
}
/// Assignments can only narrow the project grant. Several assignments
/// for one person preserve a single subject ID for independent decisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Membership {
    pub id: Id,
    pub organization_id: Id,
    pub team_id: Id,
    pub position_id: Id,
    pub source: Id,
    pub starts_at: u64,
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
}
impl Membership {
    pub fn active(&self, time: u64) -> bool {
        self.starts_at <= time && time < self.expires_at
    }
    pub fn validate(&self, grant: &ProjectGrant) -> Result<()> {
        require(
            [
                &self.id,
                &self.organization_id,
                &self.team_id,
                &self.position_id,
                &self.source,
            ]
            .into_iter()
            .all(|key| {
                !key.is_empty()
                    && key.len() <= 128
                    && key.trim() == key
                    && !key.chars().any(char::is_control)
            }) && self.starts_at < self.expires_at
                && self.actions.as_ref().is_none_or(|actions| {
                    actions.len() <= 64 && actions.iter().all(|method| grant.permits(method))
                }),
            "项目任职范围、岗位或任期无效",
        )
    }
}
impl ProjectGrant {
    pub fn effective(&self, membership: Option<&Membership>, method: &str, time: u64) -> bool {
        self.permits(method)
            && (method != "conversation.send"
                || membership
                    .and_then(|m| m.actions.as_ref())
                    .is_some_and(|actions| {
                        [
                            "agent.channel.configure",
                            "query.agent_messages",
                            "conversation.send",
                        ]
                        .iter()
                        .all(|required| actions.iter().any(|item| item == required))
                    }))
            && membership.is_none_or(|entry| {
                entry.active(time)
                    && entry
                        .actions
                        .as_ref()
                        .is_none_or(|a| a.iter().any(|s| s == method))
            })
    }
}
/// Whether two recorded operator identities name the same signer. The client
/// channel only says how a request arrived (workbench, script), so the same
/// person keeps ownership, idempotency and reviewer seats across clients.
pub fn same_operator(left: &Value, right: &Value) -> bool {
    let without_channel = |identity: &Value| {
        let mut identity = identity.clone();
        if let Some(fields) = identity.as_object_mut() {
            fields.remove("channel");
        }
        identity
    };
    without_channel(left) == without_channel(right)
}

#[derive(Debug, Clone, Serialize)]
pub struct OperatorIdentity {
    pub subject_id: Id,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant: Option<ProjectGrant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub membership: Option<Membership>,
    /// Which client sent the request (workbench, script, api). Attribution only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvocationContext {
    actor: WorkflowActor,
    // Request replay hashes the historical serialization of InvocationContext.
    // Audit records include newly verified identity separately.
    #[serde(skip)]
    operator: Option<OperatorIdentity>,
    #[serde(skip)]
    pub(crate) reviewers: Option<Vec<Value>>,
    #[serde(skip)]
    domain_frame: Option<Id>,
    // Host review views are personal. The internal improvement ledger still
    // stores a common candidate digest for automation and audit.
    #[serde(skip)]
    personal_preview: bool,
    // Only session assembly can designate an implicit instance. Include it
    // in replay hashes while preserving all pre-existing command hashes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) managed_instance: bool,
    project_id: Option<Id>,
    #[serde(skip_serializing_if = "crate::concurrency::ReadSet::is_empty")]
    original_authority: crate::concurrency::ReadSet,
}
impl InvocationContext {
    pub(crate) fn configuration_authority(
        &self,
        engine: &Engine,
        method: &str,
    ) -> Result<crate::concurrency::ReadSet> {
        use crate::concurrency::*;
        let store = engine.store.as_ref();
        self.require_scope(store.project_id().as_deref())?;
        match &self.actor {
            WorkflowActor::Human => Ok(self.original_authority.clone()),
            WorkflowActor::Controller {
                controller_id,
                session_id,
                turn_id,
                epoch,
            } => {
                let keys = [
                    ResourceKey::new("governance", controller_id),
                    ResourceKey::new("tool_turn", turn_id),
                    ResourceKey::new("session_live_workers", session_id),
                    ResourceKey::new(
                        "controller_lease_active",
                        json!([controller_id, epoch]).to_string(),
                    ),
                    ResourceKey::new("session", session_id),
                ];
                let rows = store.read_resources(&keys)?;
                require(
                    rows.len() == 5 && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
                    "配置调用原授权读取不完整",
                )?;
                let record = ConfigurationRecord::from_storage(
                    rows[0]
                        .value
                        .clone()
                        .ok_or_else(|| err("not_found", "配置调用控制器缺失"))?,
                )?;
                require(
                    record.r#type == "workflow_controller" && record.id == *controller_id,
                    "配置调用的控制器身份不符",
                )?;
                let controller: WorkflowController = record.decode()?;
                require(
                    controller.session_id.as_ref() == Some(session_id)
                        && controller.epoch == *epoch
                        && controller.status == "active"
                        && Some(controller.project_id.as_str()) == store.project_id().as_deref(),
                    "配置调用控制器授权已失效",
                )?;
                controller
                    .policy
                    .permits(crate::manager_workspace::manager_operation(method))?;
                require(
                    !controller
                        .policy
                        .human_operations
                        .contains(crate::manager_workspace::manager_operation(method)),
                    "配置策略要求实际 Human 决定",
                )?;
                if method.starts_with("configuration.transfer.") {
                    controller.policy.permits("configuration.global.write")?;
                }
                require(rows[3].revision == 1, "配置调用经理租约已失效")?;
                let catalog = store.configuration_snapshot()?;
                if crate::manager_workspace::manager_operation(method) == "project.read" {
                    crate::configuration::admitted_controller_role(&catalog.state, &controller)?;
                } else {
                    let domain = engine.project_orchestrator_role(&controller.project_id)?;
                    crate::configuration::team_manager_role_with_domain(
                        &catalog.state,
                        &controller.role_ref,
                        domain
                            .as_deref()
                            .map(|role| (controller.project_id.as_str(), role)),
                    )?;
                }
                let raw_session = rows[4]
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "配置调用原会话缺失"))?;
                let session: Session =
                    serde_json::from_value(store.restore_runtime_value(raw_session)?)
                        .map_err(|e| err("storage", e.to_string()))?;
                if let Some(instance) = session
                    .runtime_binding
                    .as_ref()
                    .and_then(|b| b.agent_configuration.as_ref())
                    .and_then(|a| catalog.record(&a.agent_instance_id))
                {
                    require(
                        !configuration_retired(&catalog.state, instance)
                            && catalog.is_head(instance),
                        "经理实例已换绑或移除，需要后继会话",
                    )?;
                }
                require(
                    rows[1].value.as_ref().is_some_and(|t| {
                        t["session_id"] == *session_id
                            && t["status"] == "running"
                            && t["cancel_requested"] == false
                    }),
                    "配置调用轮次已停止",
                )?;
                let workers = rows[2]
                    .value
                    .as_ref()
                    .and_then(Value::as_array)
                    .ok_or_else(|| err("storage", "配置调用缺少原生 worker"))?;
                let native = workers
                    .iter()
                    .filter(|w| w["kind"] == "harness")
                    .collect::<Vec<_>>();
                require(native.len() == 1, "配置调用缺少唯一原生 worker")?;
                let key = ResourceKey::new("tool_worker", text(native[0], "operation_id")?);
                let lease = store
                    .read_resources(std::slice::from_ref(&key))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| err("storage", "原生 worker 租约缺失"))?;
                require(lease.revision == 1, "配置调用原生 worker 已被撤销")?;
                ReadSet::new(
                    rows.iter()
                        .map(|r| ResourceVersion {
                            resource: r.resource.clone(),
                            revision: r.revision,
                        })
                        .chain([
                            ResourceVersion {
                                resource: key,
                                revision: lease.revision,
                            },
                            ResourceVersion {
                                resource: ResourceKey::new("catalog_clock", "configuration"),
                                revision: catalog.revision,
                            },
                        ])
                        .collect(),
                )?
                .merge(self.original_authority.versions().iter().cloned())
            }
            _ => Err(err("permission_denied", "此执行来源没有配置发布权限")),
        }
    }
    pub fn human(project_id: Option<Id>) -> Self {
        Self {
            actor: WorkflowActor::Human,
            operator: None,
            reviewers: None,
            domain_frame: None,
            personal_preview: false,
            managed_instance: false,
            project_id: project_id.filter(|id| id != GLOBAL_DISCUSSION_NAMESPACE),
            original_authority: Default::default(),
        }
    }
    pub(crate) fn local_engine(project_id: Option<Id>) -> Self {
        Self::operator(project_id, "local-engine".into(), "local_engine")
    }
    pub fn project_principal(subject_id: Id, grant: ProjectGrant) -> Result<Self> {
        Self::project_member(subject_id, grant, None)
    }
    pub fn project_member(
        subject_id: Id,
        grant: ProjectGrant,
        membership: Option<Membership>,
    ) -> Result<Self> {
        if let Some(member) = &membership {
            member.validate(&grant)?;
        }
        if subject_id.trim().is_empty()
            || grant.version == 0
            || grant.project_id.trim().is_empty()
            || grant.project_id == GLOBAL_DISCUSSION_NAMESPACE
        {
            return Err(err("permission_denied", "项目身份或授权版本无效"));
        }
        let mut context = Self::human(Some(grant.project_id.clone()));
        context.operator = Some(OperatorIdentity {
            subject_id,
            source: "local_principal".into(),
            grant: Some(grant),
            membership,
            channel: None,
        });
        Ok(context)
    }
    pub fn operator(project_id: Option<Id>, subject_id: Id, source: &str) -> Self {
        let mut context = Self::human(project_id);
        context.operator = Some(OperatorIdentity {
            subject_id,
            source: source.to_owned(),
            grant: None,
            membership: None,
            channel: None,
        });
        context
    }
    pub fn domain_frame(project_id: Option<Id>, domain_id: Id) -> Self {
        let mut context = Self::human(project_id);
        context.domain_frame = Some(domain_id);
        context
    }
    /// Records which client sent an operator's request. Attribution only, never authority.
    pub fn with_channel(mut self, channel: Option<String>) -> Self {
        if let Some(operator) = self.operator.as_mut() {
            operator.channel = channel;
        }
        self
    }
    /// Host-only snapshot of currently eligible project signers. Never loaded from a command.
    pub fn with_reviewers(mut self, reviewers: Option<Vec<Value>>) -> Self {
        self.reviewers = reviewers;
        self
    }
    /// Hash the authority established by the Host, never a caller-supplied signer.
    /// The local Engine has no separate authenticated user.
    pub fn review_hash(&self, hash: &str) -> String {
        if let Some(op) = self
            .operator_identity()
            .filter(|op| op.source != "local_engine")
        {
            let mut who = json!(op);
            if let Some(fields) = who.as_object_mut() {
                fields.remove("channel");
            }
            return configuration_hash(&("review/v1", hash, who, &self.project_id));
        }
        if let Some(frame) = &self.domain_frame {
            return configuration_hash(&("frame/v1", hash, frame, &self.project_id));
        }
        hash.into()
    }

    pub(crate) fn checked_configuration_review(
        &self,
        c: &Command,
        preview: &Value,
    ) -> Result<Value> {
        if c.payload.get("preview_hash").is_none() && c.payload["mode"] != "reviewed" {
            return Ok(json!({"mode":"immediate"}));
        }
        let expected = self.review_hash(preview["preview_hash"].as_str().unwrap_or_default());
        if c.payload["preview_hash"] != expected {
            return Err(err(
                "preview_stale",
                "审阅人、候选或影响范围已变化，请保留草稿并重新预览",
            ));
        }
        Ok(json!({"mode":"reviewed","preview_hash":expected,"affected":preview["affected"]}))
    }

    pub fn with_personal_preview(mut self) -> Self {
        self.personal_preview = true;
        self
    }
    pub(crate) fn approval_digest(&self, digest: &str) -> String {
        if self.personal_preview {
            self.review_hash(digest)
        } else {
            digest.into()
        }
    }

    pub fn operator_identity(&self) -> Option<&OperatorIdentity> {
        self.operator.as_ref()
    }
    pub fn can_sign_human_decision(&self) -> bool {
        matches!(self.actor, WorkflowActor::Human)
            && self.domain_frame.is_none()
            && self.operator.as_ref().is_some_and(|op| {
                !op.subject_id.trim().is_empty()
                    && op
                        .grant
                        .as_ref()
                        .is_none_or(|grant| grant.role == ProjectRole::Approver)
            })
    }
    pub(crate) fn authorize_method(&self, method: &str, project: Option<&str>) -> Result<()> {
        if let Some(grant) = self.operator.as_ref().and_then(|op| op.grant.as_ref()) {
            self.require_scope(project)?;
            if !grant.effective(
                self.operator.as_ref().and_then(|o| o.membership.as_ref()),
                method,
                now(),
            ) {
                return Err(err("permission_denied", "当前项目角色无此权限"));
            }
        } else if Self::requires_operator(method)
            && matches!(self.actor, WorkflowActor::Human)
            && !self.can_sign_human_decision()
        {
            return Err(err("permission_denied", "此操作需要操作员授权"));
        }
        Ok(())
    }
    pub(crate) fn decision_binding(&self, pending: &ConfigurationRecord) -> Result<Value> {
        let requester = &pending.data["operator"];
        let signer = self
            .operator_identity()
            .filter(|_| self.can_sign_human_decision())
            .ok_or_else(|| err("permission_denied", "缺少签署主体"))?;
        let same_subject = requester["subject_id"] == signer.subject_id;
        let independent = !requester["grant"].is_null() || signer.grant.is_some();
        if independent
            && (same_subject
                || signer.grant.is_none()
                || (pending.data["actor"]["kind"] == "human"
                    && !requester["subject_id"].is_string()))
        {
            return Err(err(
                "permission_denied",
                "当前决定需要其他已授权的项目审批者",
            ));
        }
        Ok(json!({
            "project_id": self.project_id, "request_id": pending.id, "request_revision": pending.revision,
            "request_digest": configuration_hash(&pending.data["request"]), "requester": requester,
            "same_subject": same_subject, "independent_required": independent,
        }))
    }
    /// An isolated contribution can initiate a scoped request, while the Host
    /// requires a trusted operator for signing, reconciliation and configuration.
    pub fn requires_operator(method: &str) -> bool {
        matches!(
            method,
            "credentials.configure"
                | "workflow.delegation.answer"
                | "workflow.delegation.cancel"
                | "workflow.delegation.resume"
                | "workflow.delegation.review"
                | "workflow.release.feedback"
                | "workflow.release.holdout"
                | "workflow.release.reconcile"
                | "workflow.release.withdraw"
                | "workflow.approval.revoke"
                | "workflow.delegation.accept"
                | "workflow.delegation.reject"
                | "workflow.delegation.publish"
                | "settings.update"
                | "interaction.answer"
                | "tool.call.approve"
                | "tool.call.cancel"
                | "tool.call.reconcile"
                | "orchestration.takeover"
                | "domain.project.remove"
                | "domain.entity.purge"
                | "service.history.purge"
                | "role.revise"
                | "conversation.confirm_rules"
                | "proposal.adopt"
                | "proposal.reject"
                | "integration.project.bind"
                | "project.configuration.update"
                | "work.configuration.update"
                | "workflow.step.accept"
                | "workflow.step.approve"
                | "workflow.step.confirm"
                | "workflow.step.human_review"
                | "workflow.step.reconcile"
                | "workflow.step.input"
                | "workflow.step.retry"
                | "workflow.step.rework"
                | "workflow.execution.stop"
                | "workflow.change.apply"
                | "workflow.complete"
                | "workflow.cancel"
                | "workflow.driver.select"
                | "workflow.decision.request"
                | "workflow.decision.resolve"
                | "workflow.decision.reconcile"
                | "workflow.execution.reconcile"
                | "workflow.change.reconcile"
                | "workflow.workspace.reconcile"
                | "workflow.publish"
                | "agent.channel.configure"
                | "workflow.improvement.decide"
                | "workflow.improvement.experience"
                | "workflow.improvement.configure"
                | "workflow.improvement.rollback"
                | "workflow.improvement.release"
                | "workflow.segment.dispatch"
        )
    }
    pub fn workflow(actor: WorkflowActor, project_id: Option<Id>) -> Self {
        Self {
            actor,
            operator: None,
            reviewers: None,
            domain_frame: None,
            personal_preview: false,
            managed_instance: false,
            project_id,
            original_authority: Default::default(),
        }
    }
    pub(crate) fn with_authority(mut self, reads: crate::concurrency::ReadSet) -> Result<Self> {
        self.original_authority = self
            .original_authority
            .merge(reads.versions().iter().cloned())?;
        Ok(self)
    }
    pub(crate) fn original_authority(&self) -> &crate::concurrency::ReadSet {
        &self.original_authority
    }
    pub fn actor(&self) -> &WorkflowActor {
        &self.actor
    }
    pub(crate) fn require_scope(&self, project: Option<&str>) -> Result<()> {
        if self.project_id.as_deref() != project {
            return Err(err("invalid_scope", "调用上下文与存储作用域不一致"));
        }
        Ok(())
    }
    pub fn require_project(&self, project: &str) -> Result<()> {
        if self.project_id.as_deref() != Some(project) {
            return Err(err("invalid_scope", "调用上下文与 Project 不一致"));
        }
        Ok(())
    }
    pub fn prepare_record(
        &self,
        method: &str,
        command: &Command,
    ) -> crate::concurrency::ResourceChange {
        let mut data = json!({"context":self,"target":command.target,"request_digest":command_fingerprint(method,command)});
        if let Some(operator) = self.operator_identity() {
            data["operator"] = json!(operator);
        }
        if let Some(domain) = &self.domain_frame {
            data["domain_frame"] = json!(domain);
        }
        let mut row = crate::governance::record(
            "command_context",
            command.command_id.clone(),
            self.project_id
                .as_ref()
                .map_or(Scope::global(), Scope::project),
            method.into(),
            1,
            None,
            data,
            true,
        );
        row.id = format!(
            "command-context:{}",
            configuration_hash(&command.command_id)
        );
        crate::concurrency::ResourceChange {
            resource: crate::concurrency::ResourceKey::new("governance", &row.id),
            value: row.to_storage(),
        }
    }
}

#[cfg(test)]
mod same_operator_tests {
    use super::same_operator;
    use serde_json::json;

    #[test]
    fn the_same_person_through_another_client_is_the_same_operator() {
        let workbench =
            json!({"subject_id":"bob","source":"local_principal","channel":"workbench"});
        let script = json!({"subject_id":"bob","source":"local_principal","channel":"script"});
        let older = json!({"subject_id":"bob","source":"local_principal"});
        assert!(same_operator(&workbench, &script));
        assert!(same_operator(&workbench, &older));
        let other = json!({"subject_id":"alice","source":"local_principal","channel":"workbench"});
        assert!(!same_operator(&workbench, &other));
    }
}
