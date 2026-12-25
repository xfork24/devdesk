//! One decision taken on a person's behalf. Everything it rests on is read again and
//! pinned to the same commit: the grant, the opinion, the output, the manager's own
//! authority, unread messages and the workflow's newest event.
use super::{SilentOutlook, grant::unread};
use crate::{
    governance::record,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_facts::FactSelection,
    workflow_resources::{WorkflowResources, version},
    *,
};

const METHOD: &str = "workflow.decision.accept";
/// Another commit may land while the opinion is computed. Loop fuel, not a limit.
const ATTEMPTS: usize = 3;

impl Engine {
    pub(crate) fn native_delegate_decision(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        for attempt in 1.. {
            match self.delegate_decision_once(c, fingerprint, context) {
                Err(error) if error.retryable_conflict() && attempt < ATTEMPTS => {}
                result => return result,
            }
        }
        unreachable!("the final attempt returns")
    }

    fn delegate_decision_once(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let WorkflowActor::Controller { controller_id, .. } = context.actor() else {
            return Err(err(
                "permission_denied",
                "只有本流程的主管可以按静默授权作出决定",
            ));
        };
        let member = WorkflowHeaderFacts::read(
            self,
            c.target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少流程目标"))?,
        )?;
        let mut commit = WorkflowCommit::new(self, METHOD, c, context)?;
        commit.witness([version(&member.header)])?;
        commit.authorize(&member)?;
        member.active()?;
        commit.require_no_change(&member.record.id)?;
        let resources = member.step(self, &text(&c.payload, "execution_id")?)?;
        member.guard_request(c, Some(&resources.step))?;
        commit.witness(resources.reads.versions().iter().cloned())?;
        let execution = &resources.execution;
        require(
            c.payload["input_digest"] == execution.input_digest
                && c.payload["outputs"] == json!(execution.outputs),
            "决定必须绑定原执行、原输入和原产物",
        )?;
        let root = &member.instance.root_instance_id;
        let reason = text(&c.payload, "reason")?;
        let controller = one(self.store.as_ref(), "governance", controller_id)?;
        let controller: WorkflowController =
            crate::platform_facts::restored(self, &controller)?.decode()?;
        let driver = one(self.store.as_ref(), "workflow_driver_root", root)?;
        commit.witness([version(&driver)])?;
        let delegated = if let Some(owner) = driver.value.as_ref() {
            let coverage =
                self.segment_coverage(&member, owner, controller_id, controller.epoch)?;
            commit.witness([version(&coverage)])?;
            coverage
                .value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|nodes| nodes.iter().any(|node| node == &execution.node_id))
        } else {
            false
        };
        let receipt = |id: &Value| {
            json!({"id":member.record.id,"accepted":true,"confirmation_id":id,
                "decision_status":"confirmed","execution_id":execution.id,
                "acceptance_owner":if delegated {"segment"} else {"controller"},
                "next_action":if delegated {"wait_for_segment"} else {"refresh_possible_actions"}})
        };
        if let Some(existing) = self.existing_confirmation(&mut commit, &resources)? {
            require(
                existing["data"]["actor"]["controller_id"] == json!(controller_id),
                "该确切执行与产物已有确认",
            )?;
            let mut replay = receipt(&existing["id"]);
            replay["already_decided"] = json!(true);
            return Ok(replay);
        }
        // Taken before the grant is read: a revocation seen later is later.
        let at = now();
        let grant = self.live_grant(&mut commit, &member)?;
        let (inbox, waiting) = unread(self, controller_id)?;
        let head = one(self.store.as_ref(), "workflow_root_event", root)?;
        commit.witness([inbox, version(&head)])?;
        if waiting {
            return Err(err(
                "unread_messages",
                "操作员有未读的新消息，先用 workflow.controller.wait 读取，再核对是否仍要作此决定",
            ));
        }
        self.require_decidable(&member, &resources)?;
        let opinion = match self.silent_outlook(&member, &resources, true)? {
            SilentOutlook::Ready { opinion } => opinion,
            SilentOutlook::Interactive => return Err(inactive()),
            SilentOutlook::Pending(reason) => return Err(err("decision_not_ready", reason)),
            SilentOutlook::Person(reason) => return Err(err("person_required", reason)),
        };
        if c.payload["opinion_digest"] != configuration_hash(&opinion_basis(&opinion)) {
            return Err(err(
                "opinion_changed",
                "验收意见在你读取之后已变化，本次未决定。重新读取 workflow.inspect，按新意见处理",
            ));
        }
        self.require_rules(&mut commit, &resources, &opinion, &grant)?;
        let actor = delegate(context.actor(), &controller, &grant);
        let id = self.record_decision(&mut commit, &member, &resources, &opinion, &actor, at)?;
        commit.withdraw_decided_requests(&resources)?;
        if execution.time_budget.is_some() {
            self.close_execution_human_wait(&mut commit, &resources)?;
        }
        commit.decision(&member, Some(execution), "confirm", &reason)?;
        // The delegator's record is in another store. Look once more, right before.
        if grant.inherited_from.is_some() && !self.silent_run(root)? {
            return Err(inactive());
        }
        commit.finish(fingerprint, receipt(&json!(id)))
    }

    /// The grant this decision rests on, pinned to the commit.
    fn live_grant(
        &self,
        commit: &mut WorkflowCommit<'_>,
        member: &WorkflowHeaderFacts,
    ) -> Result<ApprovalGrant> {
        let root = &member.instance.root_instance_id;
        let facts = if *root == member.record.id {
            self.grant_facts(member)?
        } else {
            self.grant_facts(&WorkflowHeaderFacts::read(self, root)?)?
        }
        .ok_or_else(inactive)?;
        commit.witness(facts.reads)?;
        if facts.grant.revoked_at.is_some() || !facts.grant.authorises(now()) {
            return Err(inactive());
        }
        Ok(facts.grant)
    }

    /// The step waits for nothing but the decision: no recovery, no counter-evidence.
    fn require_decidable(
        &self,
        member: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
    ) -> Result<()> {
        let ready = self.native_step_readiness(member, resources)?;
        if ready["recovery"].is_object() || ready["contradicts_review"].is_object() {
            return Err(err(
                "technical_recovery_pending",
                format!(
                    "当前结果须先处理返工或反证，再作决定：{}",
                    ready["recovery"]["reason"]
                        .as_str()
                        .unwrap_or("评审之后出现了反证")
                ),
            ));
        }
        require(
            ready["completion_satisfied"] == true
                && ready["actions"]["accept"]["code"] == "human_confirmation",
            ready["actions"]["accept"]["reason"]
                .as_str()
                .unwrap_or("本步骤不在等待决定"),
        )
    }

    /// The same content rules a person's signature has to pass.
    fn require_rules(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        opinion: &Value,
        grant: &ApprovalGrant,
    ) -> Result<()> {
        let document = &resources.instance.plan.document;
        crate::discussion_rules::require_current(document)?;
        require(
            self.exact_human_review_rejection(commit, resources)?
                .is_none(),
            "本轮评审产物已被人工退回，需返工后重新审批",
        )?;
        let step = document
            .steps
            .iter()
            .find(|step| step.key == resources.execution.step)
            .ok_or_else(|| err("storage", "确认步骤定义缺失"))?;
        let mut selection = FactSelection::default();
        selection.rule(&step.completion);
        let facts = resources.selected_facts(self.store.as_ref(), &selection)?;
        commit.witness(facts.reads.versions().iter().cloned())?;
        require(
            step.completion.evaluate(&facts.facts),
            "完成条件未满足，不能作为审批通过",
        )?;
        let payload = commit.command.payload.clone();
        if let Some(domain) = &self.domain_reader {
            commit.witness(domain.confirmation_reads(self, resources, &payload)?)?;
        }
        let delegated = delegated_fact(opinion, &grant.granted_by);
        self.verify_confirmation(commit, resources, &payload["reason"], Some(&delegated))
    }

    fn record_decision(
        &self,
        commit: &mut WorkflowCommit<'_>,
        member: &WorkflowHeaderFacts,
        resources: &WorkflowResources,
        opinion: &Value,
        actor: &Value,
        at: u64,
    ) -> Result<Id> {
        let execution = &resources.execution;
        let reason = commit.command.payload["reason"].clone();
        let id = commit.new_record(
            record(
                "workflow_confirmation",
                execution.id.clone(),
                member.record.scope.clone(),
                "主管受托决定".into(),
                1,
                None,
                json!({"execution_id":execution.id,"actor":actor,"operator":null,"at":at,
                    "input_digest":execution.input_digest,"outputs":execution.outputs,
                    "reason":reason,"override_completion":false,"manual_approval":false,
                    "opinion":opinion}),
                true,
            ),
            "workflow-confirmation",
        )?;
        // The history of decisions lists this one next to the ones people took.
        let request = json!({"operation":"workflow.step.confirm",
            "arguments":{"plan_revision_id":member.instance.active_plan_revision_id,
                "step":execution.step,"execution_id":execution.id,
                "input_digest":execution.input_digest,"outputs":execution.outputs},
            "interaction":{"acceptance_opinion":opinion}});
        commit.new_record(
            record(
                "workflow_pending_decision",
                member.record.id.clone(),
                member.record.scope.clone(),
                "主管受托决定".into(),
                1,
                None,
                json!({"status":"approved","actor":commit.context.actor(),
                    "plan_revision_id":member.instance.active_plan_revision_id,
                    "request":request,"confirmation_ref":id,"reason":reason,
                    "decided_by":{"kind":"delegate","agent":actor["agent_instance"],
                        "on_behalf_of":actor["on_behalf_of"]["subject_id"]}}),
                false,
            ),
            "workflow-delegate-decision",
        )?;
        Ok(id)
    }
}

fn inactive() -> Error {
    err(
        "approval_grant_inactive",
        "本流程没有有效的静默授权，或授权已撤销。改用 workflow.decision.request 请人决定",
    )
}

/// What a verifier learns about a decision nobody signed in person.
pub(crate) fn delegated_fact(opinion: &Value, on_behalf_of: &Value) -> Value {
    json!({"on_behalf_of":on_behalf_of["subject_id"],"conclusion":opinion["conclusion"],
        "deferred":opinion["deferred"]})
}

fn delegate(
    actor: &WorkflowActor,
    controller: &WorkflowController,
    grant: &ApprovalGrant,
) -> Value {
    let mut signed = json!(actor);
    signed["kind"] = json!("delegate");
    signed["agent_instance"] = json!(controller.agent_revision_id);
    signed["agent_revision_id"] = json!(controller.agent_revision_id);
    signed["on_behalf_of"] = grant.granted_by.clone();
    signed["grant"] = json!({"request_id":grant.request_id,"granted_at":grant.granted_at,
        "inherited_from":grant.inherited_from});
    signed
}
