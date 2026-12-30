//! Lets a project receive findings of other projects without anybody naming revisions.
//!
//! The policy is derived from the workflow the project selected, the fixed improvement agent of
//! the platform and the two improvement workflows of its domain package.
//! It is checked with the rules every policy has to meet. Saving it, which is the grant, stays
//! a command of an operator.
use super::*;

/// One such policy per project. An operator may write others under other names.
pub(super) const RECEIVER: &str = "finding-repairs";
/// Who proposes a repair of the platform. It never follows the runtime of a project.
const REPAIR_DUTY: &str = "source_repair";
/// Every composition of that manager the platform ships. Before it was fixed, a policy took
/// the one its project had bound.
const REPAIR_FAMILY: &str = "builtin-devdesk-agent-administrator";

/// The one candidate there is. Choosing between several is not for the platform to guess.
fn only<T>(mut found: Vec<T>, none: &str, many: &str) -> Result<T> {
    require(found.len() < 2, many)?;
    found
        .pop()
        .ok_or_else(|| err("configuration_required", none))
}

/// The package a source belongs to, by its name: `package.source`.
pub(super) fn package(record: &ConfigurationRecord) -> Option<&str> {
    record.definition_id.rsplit_once('.').map(|(name, _)| name)
}

/// The type of work an improvement proposal registers for delivery.
fn registered_type(workflow: &WorkflowDefinition) -> Option<Id> {
    let step = workflow.steps.iter().find(|step| step.key == "register")?;
    let StepExecutor::Tool { arguments, .. } = &step.executor else {
        return None;
    };
    match arguments.get("type_ref") {
        Some(InputBinding::Constant { value }) => value.as_str().map(str::to_owned),
        _ => None,
    }
}

fn worked_by(workflow: &WorkflowDefinition, role: &str) -> bool {
    workflow.steps.iter().any(|step| {
        matches!(&step.executor, StepExecutor::Agent { role_ref }
            if role_ref.as_deref() == Some(role))
    })
}

impl ImprovementPolicy {
    /// Whether the policy still names the manager a project had bound before the platform
    /// fixed its own. An operator has to confirm the change before work starts by itself.
    pub(super) fn proposer_outdated(&self) -> Result<bool> {
        let own = platform_agent(REPAIR_DUTY)?;
        let named = self.proposer_ref.rsplit_once(':');
        Ok(self.proposer_ref.starts_with(REPAIR_FAMILY)
            && named.is_none_or(|(identity, _)| identity != own))
    }

    /// The sources a policy names follow the project. Its limits, cases and release stay, and
    /// so does an agent somebody chose instead of the platform's own.
    fn brought_up_to_date(self, derived: Self) -> Self {
        let chosen = !self.proposer_ref.starts_with(REPAIR_FAMILY);
        let (proposer_ref, required_skill_refs) = if chosen {
            (self.proposer_ref, self.required_skill_refs)
        } else {
            (derived.proposer_ref, derived.required_skill_refs)
        };
        let release = self.platform.and_then(|target| target.release);
        Self {
            baseline_ref: derived.baseline_ref,
            selection_ref: derived.selection_ref,
            proposer_ref,
            required_skill_refs,
            proposal_workflow_ref: derived.proposal_workflow_ref,
            feedback_workflow_ref: derived.feedback_workflow_ref,
            platform: derived
                .platform
                .map(|target| PlatformTarget { release, ..target }),
            ..self
        }
    }
}

impl Engine {
    /// `ready` when the saved policy names what the project uses now. Otherwise `policy` is what
    /// an operator has to save, or `reason` says why this project cannot receive findings.
    ///
    /// What an operator set in a saved policy stays theirs: only the sources it names are
    /// brought up to date, and one that was switched off is never offered again.
    pub(super) fn receiver_view(&self, project: &str) -> Result<Value> {
        let stored = one(
            self.store.as_ref(),
            "governance",
            &policy_key(project, RECEIVER),
        )?;
        let title = self.store.project_metadata()?.title;
        let mut view = json!({"policy_id":RECEIVER,"revision":stored.revision,"ready":false,
            "title":title});
        let saved = match &stored.value {
            Some(_) => {
                let mut saved: ImprovementPolicy = restored(self, &stored)?.decode()?;
                view["auto_route"] = json!(saved.enabled && saved.matching.auto_route);
                view["release_configured"] = json!(saved.release().is_some());
                view["source_scope"] = json!(saved.source_scope());
                view["rpc_discovery"] = json!(
                    saved
                        .delegation
                        .as_ref()
                        .is_some_and(|d| d["source_scope"] == "handler_rpc_discovery")
                );
                saved.delegation = None;
                if saved.enabled && saved.matching.auto_route {
                    let mut stop = json!(saved);
                    stop["enabled"] = json!(false);
                    stop["matching"]["auto_route"] = json!(false);
                    if let Some(target) = stop["platform"].as_object_mut() {
                        target.remove("package_digest");
                    }
                    view["disable_policy"] = stop;
                }
                Some(saved)
            }
            None => None,
        };
        if saved.as_ref().is_some_and(|saved| !saved.enabled) {
            view["reason"] = json!("该项目已停用接收问题的策略，请先在它的改进策略里启用");
            return Ok(view);
        }
        let (derived, mode) = match self.receiving_policy(project) {
            Ok(policy) => policy,
            Err(error) if error.retryable_conflict() || error.code.starts_with("storage") => {
                return Err(error);
            }
            Err(error) => {
                view["reason"] = json!(error.message);
                return Ok(view);
            }
        };
        view["wait"] = {
            let snapshot = self.store.configuration_snapshot()?;
            let (agent, workflow) = (&derived.proposer_ref, &derived.proposal_workflow_ref);
            json!(self.agent_wait(&snapshot.state, agent, workflow)?)
        };
        view["selection_ref"] = json!(derived.selection_ref);
        view["orchestration"] = mode;
        view["authorized_selection_ref"] =
            json!(saved.as_ref().and_then(|p| p.selection_ref.as_ref()));
        let policy = match saved {
            Some(saved) => {
                let current = saved.clone().brought_up_to_date(derived);
                view["ready"] = json!(
                    json!(saved) == json!(current)
                        && !self.rsi_preferences(project)?.repaired_elsewhere(project)
                );
                current
            }
            None => derived,
        };
        let mut policy = json!(policy);
        // What the platform records itself when the policy is saved.
        policy
            .as_object_mut()
            .expect("policy")
            .remove("selection_ref");
        policy["platform"]
            .as_object_mut()
            .expect("platform")
            .remove("package_digest");
        view["policy"] = policy;
        Ok(view)
    }

    pub(super) fn receiving_policy(&self, project: &str) -> Result<(ImprovementPolicy, Value)> {
        let snapshot = self.store.configuration_snapshot()?;
        let state = &snapshot.state;
        let current = adoption::current(state, project)?;
        let baseline = adoption::selected_workflow(current)?;
        let effective = adoption::effective(state, current, &baseline)?;
        let usable = |kind: &'static str| {
            snapshot.records(kind).filter(|row| {
                snapshot.is_head(row)
                    && !configuration_retired(state, row)
                    && configuration_visible(state, row, Some(project))
            })
        };
        let own = platform_agent(REPAIR_DUTY)?;
        let repairer = usable("agent")
            .find(|row| row.definition_id == own)
            .ok_or_else(|| err("configuration_required", "平台的改进 Agent 不可用"))?;
        let composition = state.resolve_agent(&repairer.id)?;
        let role = composition
            .role_ref
            .as_deref()
            .ok_or_else(|| err("configuration_required", "平台的改进 Agent 缺少角色"))?;
        let workflows = usable("workflow")
            .filter(|row| row.id != baseline)
            .map(|row| Ok((row, state.resolve_workflow_source(row)?)))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|(_, workflow)| worked_by(workflow, role))
            .collect::<Vec<_>>();

        let mut proposals = vec![];
        for (row, workflow) in &workflows {
            let Some(entity_type_ref) = registered_type(workflow) else {
                continue;
            };
            let target = PlatformTarget {
                entity_type_ref,
                package_digest: None,
                delivery_workflow_ref: baseline.clone(),
                release: None,
            };
            match target.binding(self, project) {
                Ok(binding) => proposals.push((
                    *row,
                    PlatformTarget {
                        package_digest: Some(binding.digest),
                        ..target
                    },
                )),
                // Work of another package, or not delivered by this project's workflow.
                Err(error) if error.code == "configuration_required" => {}
                Err(error) => return Err(error),
            }
        }
        let (proposal, target) = only(
            proposals,
            "本项目当前的流程不能承接平台改进，请选择用于开发平台源码的项目",
            "本项目有多个可用的平台改进提案流程，请在高级选项里指定",
        )?;
        let feedback = only(
            workflows
                .iter()
                .filter(|(row, workflow)| {
                    row.id != proposal.id
                        && package(row) == package(proposal)
                        && workflow.inputs.contains_key("feedback")
                })
                .map(|(row, _)| row.id.clone())
                .collect(),
            "缺少平台改进的反馈流程",
            "本项目有多个可用的平台改进反馈流程，请在高级选项里指定",
        )?;
        let policy: ImprovementPolicy = serde_json::from_value(json!({
            "enabled":true, "policy_id":RECEIVER, "matching":{"sources":["finding"]},
            "baseline_ref":baseline, "selection_ref":current.id,
            "proposer_ref":repairer.id, "required_skill_refs":composition.skills,
            "proposal_workflow_ref":proposal.id, "feedback_workflow_ref":feedback,
            "platform":target, "max_attempts":1, "verification_cases":[],
        }))
        .map_err(|e| err("internal", e.to_string()))?;
        policy.validate(self, &effective, &Scope::project(project))?;
        policy.require_improvement_capability(state, &policy.proposer_ref)?;
        Ok((policy, current.data["orchestration"]["mode"].clone()))
    }
}
