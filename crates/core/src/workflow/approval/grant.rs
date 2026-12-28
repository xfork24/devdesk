//! The grant lives on the root workflow's own record. Work delegated to another project
//! holds no copy: it reads its delegator's grant every time, so one revocation ends the
//! authority everywhere at once.
use crate::{
    concurrency::*,
    platform_facts::one,
    workflow_commits::{WorkflowCommit, WorkflowHeaderFacts},
    workflow_resources::version,
    *,
};

/// A grant and the records a decision under it has to find unchanged.
pub(crate) struct GrantFacts {
    pub grant: ApprovalGrant,
    pub reads: Vec<ResourceVersion>,
}

fn ledger(key: &str) -> ResourceKey {
    ResourceKey::extension_state(crate::workflow_delegation::NAMESPACE, key)
}

impl Engine {
    /// The grant that covers this root, revoked or not: its own, or the one of the run
    /// that delegated the work to it.
    pub(crate) fn grant_facts(&self, root: &WorkflowHeaderFacts) -> Result<Option<GrantFacts>> {
        if self
            .domain_reader
            .as_ref()
            .is_some_and(|reader| !reader.allows_silent_approval())
        {
            return Ok(None);
        }
        if let Some(grant) = &root.instance.approval_grant {
            return Ok(Some(GrantFacts {
                grant: grant.clone(),
                reads: vec![version(&root.header)],
            }));
        }
        let Some(reader) = &self.domain_reader else {
            return Ok(None);
        };
        let Some(origin) = (match self.delegator(root)? {
            None => reader.service_caller(self, root)?,
            found => found,
        }) else {
            return Ok(None);
        };
        let granted = reader
            .approval_grant_origin(self, &origin)?
            .and_then(|grant| grant.inherited(origin));
        // The ledger rows change with every progress note of the ticket, so they are
        // read again at the end of a decision instead of pinning its commit.
        Ok(granted.map(|grant| GrantFacts {
            grant,
            reads: vec![version(&root.header)],
        }))
    }

    /// The run that delegated this root, from the ticket it was received under.
    fn delegator(&self, root: &WorkflowHeaderFacts) -> Result<Option<GrantOrigin>> {
        let read = |key: String| -> Result<Value> {
            let row = self.store.read_resources(&[ledger(&key)])?.remove(0);
            Ok(row.value.map_or(Value::Null, |row| row["value"].clone()))
        };
        let parent = read(format!("parent:{}", root.instance.owner_id))?;
        let Some(id) = parent["id"].as_str() else {
            return Ok(None);
        };
        let ticket = read(format!("in:{id}"))?;
        if matches!(ticket["status"].as_str(), Some("cancelled" | "rejected")) {
            return Ok(None);
        }
        Ok(ticket["source"]
            .as_str()
            .zip(ticket["root"].as_str())
            .map(|(project, source)| GrantOrigin {
                project_id: project.into(),
                root_instance_id: source.into(),
            }))
    }

    /// The grant of a root as any reader may see it, with its provenance.
    pub fn effective_approval_grant(&self, root: &str) -> Result<Option<ApprovalGrant>> {
        let member = WorkflowHeaderFacts::read(self, root)?;
        let facts = if member.record.id == member.instance.root_instance_id {
            self.grant_facts(&member)?
        } else {
            self.grant_facts(&WorkflowHeaderFacts::read(
                self,
                &member.instance.root_instance_id,
            )?)?
        };
        Ok(facts.map(|facts| facts.grant))
    }

    /// Whether the manager of this root may decide in a person's place right now.
    pub fn silent_run(&self, root: &str) -> Result<bool> {
        Ok(self
            .effective_approval_grant(root)?
            .is_some_and(|grant| grant.revoked_at.is_none() && grant.authorises(now())))
    }

    /// Whether a stored confirmation of `step` still carries the authority it claims.
    /// A person's signature stands by itself; a manager's decision stands on its grant.
    pub fn confirmation_stands(
        &self,
        root: &str,
        confirmation: &Value,
        step: &StepExecution,
    ) -> Result<bool> {
        if confirmation["actor"]["kind"] != "delegate" {
            return Ok(confirmation["actor"]["kind"] == "human");
        }
        Ok(self
            .effective_approval_grant(root)?
            .is_some_and(|grant| delegate_signature(confirmation, &grant, step)))
    }

    /// The same for a confirmation of an execution this root ran earlier.
    pub(crate) fn source_confirmation_stands(
        &self,
        root: &str,
        execution: &str,
        confirmation: &Value,
    ) -> Result<bool> {
        if confirmation["actor"]["kind"] == "human" {
            return Ok(true);
        }
        let member = WorkflowHeaderFacts::read(self, root)?;
        match member
            .instance
            .steps
            .iter()
            .find(|step| step.id == execution)
        {
            Some(step) => self.confirmation_stands(root, confirmation, step),
            None => Ok(false),
        }
    }

    /// Records the grant a person gave with their request. A repeated call changes
    /// nothing, and never brings a revoked grant back.
    pub fn grant_approval(
        &self,
        root: &str,
        grant: ApprovalGrant,
        command_id: &str,
        context: &InvocationContext,
    ) -> Result<ApprovalGrant> {
        require_person(context)?;
        require(
            same_operator(&grant.granted_by, &json!(context.operator_identity()))
                && grant.revoked_at.is_none()
                && grant.revoked_by.is_none()
                && grant.inherited_from.is_none()
                && grant.authorises(now()),
            "静默授权必须由提交人本人给出，且尚未撤销",
        )?;
        self.change_grant(
            root,
            "workflow.approval.grant",
            command_id,
            context,
            |held| {
                if let Some(held) = held {
                    require(
                        held.request_id == grant.request_id,
                        "本流程已有另一份申请的静默授权",
                    )?;
                    return Ok(held.clone());
                }
                Ok(grant.clone())
            },
        )
    }

    /// Ends the grant. Decisions already taken stand; the run goes on as interactive.
    pub fn revoke_approval(
        &self,
        root: &str,
        command_id: &str,
        context: &InvocationContext,
    ) -> Result<ApprovalGrant> {
        require_person(context)?;
        self.change_grant(
            root,
            "workflow.approval.revoke",
            command_id,
            context,
            |held| {
                let Some(held) = held else {
                    let inherited = self
                        .effective_approval_grant(root)?
                        .and_then(|grant| grant.inherited_from);
                    return Err(match inherited {
                        Some(origin) => err(
                            "approval_grant_inherited",
                            format!(
                                "静默授权来自委托方项目 {} 的流程 {}，请在那里撤销",
                                origin.project_id, origin.root_instance_id
                            ),
                        ),
                        None => err("approval_grant_missing", "本流程没有静默授权"),
                    });
                };
                if held.revoked_at.is_some() {
                    return Ok(held.clone());
                }
                Ok(ApprovalGrant {
                    // A decision taken in this very millisecond came first and stands.
                    revoked_at: Some(now() + 1),
                    revoked_by: Some(json!(context.operator_identity())),
                    ..held.clone()
                })
            },
        )
    }

    fn change_grant(
        &self,
        root: &str,
        method: &str,
        command_id: &str,
        context: &InvocationContext,
        next: impl Fn(Option<&ApprovalGrant>) -> Result<ApprovalGrant>,
    ) -> Result<ApprovalGrant> {
        const ATTEMPTS: usize = 8;
        for attempt in 1.. {
            match self.change_grant_once(root, method, command_id, context, &next) {
                Err(error) if error.retryable_conflict() && attempt < ATTEMPTS => {}
                result => return result,
            }
        }
        unreachable!("the final attempt returns")
    }

    fn change_grant_once(
        &self,
        root: &str,
        method: &str,
        command_id: &str,
        context: &InvocationContext,
        next: &impl Fn(Option<&ApprovalGrant>) -> Result<ApprovalGrant>,
    ) -> Result<ApprovalGrant> {
        let facts = WorkflowHeaderFacts::read(self, root)?;
        require(
            facts.record.id == facts.instance.root_instance_id,
            "静默授权只记在根流程上",
        )?;
        let held = facts.instance.approval_grant.as_ref();
        let grant = next(held)?;
        if held == Some(&grant) {
            return Ok(grant);
        }
        facts.active()?;
        let command = Command {
            command_id: command_id.into(),
            target: Some(root.into()),
            expected_revision: Some(facts.record.revision),
            payload: json!({}),
        };
        let mut commit = WorkflowCommit::new(self, method, &command, context)?;
        let instance = ConfiguredWorkflowInstance {
            approval_grant: Some(grant.clone()),
            ..facts.instance.as_ref().clone()
        };
        commit.header(&facts, &instance)?;
        let revoked = grant.revoked_at.is_some();
        commit.decision(
            &facts,
            None,
            if revoked {
                "approval.revoke"
            } else {
                "approval.grant"
            },
            if revoked {
                "撤销静默授权，之后由人决定"
            } else {
                "提交人选择静默，授权主管按验收意见决定"
            },
        )?;
        commit.finish(&configuration_hash(&(method, root)), json!({"id":root}))?;
        Ok(grant)
    }
}

fn require_person(context: &InvocationContext) -> Result<()> {
    if context.can_sign_human_decision() {
        return Ok(());
    }
    Err(err(
        "permission_denied",
        "静默授权只能由操作员本人给出或撤销",
    ))
}

/// Reads the inbox of a manager; its version also guards against a newer message.
pub(super) fn unread(engine: &Engine, controller: &str) -> Result<(ResourceVersion, bool)> {
    let inbox = one(
        engine.store.as_ref(),
        "controller_pending_inputs",
        controller,
    )?;
    let waiting = inbox
        .value
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|rows| !rows.is_empty());
    Ok((version(&inbox), waiting))
}
