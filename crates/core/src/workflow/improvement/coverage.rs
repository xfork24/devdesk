//! Project-local preflight. Do not expose holdout inputs, operator identities or
//! service credentials in the coverage view. No probe or command is run here.
use super::*;

impl Engine {
    pub(super) fn improvement_coverage(
        &self,
        project: &str,
        effective: &ProjectState,
        selection: &ConfigurationRecord,
        roots: &[Id],
    ) -> Result<Vec<Value>> {
        let scope = Scope::project(project);
        let (_, policies) = self.policies(project)?;
        let mut rows = vec![];
        for (row, policy) in policies {
            if policy.diagnosis.is_some() {
                continue;
            }
            let check = || -> Result<()> {
                require(policy.enabled, "策略已停用")?;
                require(!policy.matching.expired(now()), "委托已过期")?;
                require(
                    policy.selection_ref.as_ref() == Some(&selection.id)
                        && roots.contains(&policy.baseline_ref),
                    "保存的入口或配置已变更",
                )?;
                if policy.matching.auto_route {
                    require(
                        selection.data["orchestration"]["mode"] == "agent-auto",
                        "源码自动立项要求全自动调度",
                    )?;
                }
                if let Some(platform) = &policy.platform {
                    platform.binding(self, project)?;
                }
                policy.require_skill_binding(effective, selection, policy.skill_agent())?;
                policy.validate(self, effective, &scope)?;
                if policy.platform.is_some() {
                    require(
                        policy.release().is_some(),
                        "仅授权源码交付，尚无制品发布委托",
                    )?;
                    require(policy.requires_human_decision(), "旧发布策略未绑定切换审批")?;
                }
                require(policy.evaluation.is_some(), "尚无配对评价与独立评审")?;
                Ok(())
            };
            let reason = match check() {
                Err(error) if error.retryable_conflict() || error.code.starts_with("storage") => {
                    return Err(error);
                }
                Err(error) => Some(error.message),
                Ok(()) => None,
            };
            let sampling = if policy.collecting() {
                self.sampling_progress(&row)?
            } else {
                Value::Null
            };
            rows.push(json!({"policy_id":policy.policy_id,"revision":row.revision,"sampling":sampling,
                "asset":policy.asset(),"root":policy.baseline_ref,"enabled":policy.enabled,
                "automatic_source":policy.matching.auto_route,
                "step":policy.failure_step,"requires_decision":policy.requires_human_decision(),
                "evaluation_flow":policy.skill.as_ref().and_then(|s|s.evaluation_workflow_ref.as_ref()),
                "release_configured":policy.release().is_some(),
                "case_count":policy.verification_cases.len(),"reason":reason}));
        }
        Ok(rows)
    }
}
