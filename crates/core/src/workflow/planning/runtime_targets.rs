//! The harness and model a run would use if it followed the configuration its project has
//! saved now. Pure selection over the catalog: nothing here reads runtime state or writes.
//! Agents, skills, specifications and permissions always stay the frozen ones.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuntimeChoice {
    pub harness_ref: Id,
    pub model_ref: Id,
}
impl RuntimeChoice {
    pub fn binding(&self) -> AgentRuntimeBinding {
        AgentRuntimeBinding {
            harness_ref: Some(self.harness_ref.clone()),
            model_ref: Some(self.model_ref.clone()),
        }
    }
    pub fn view(&self, state: &ProjectState) -> Value {
        let name = |id: &str| state.configuration(id).map(|row| row.name.clone()).ok();
        json!({"harness_ref":self.harness_ref,"harness_name":name(&self.harness_ref),
            "model_ref":self.model_ref,"model_name":name(&self.model_ref)})
    }
}

/// What one saved project configuration selects for the roles of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedRuntime {
    pub configuration_ref: Id,
    pub roles: BTreeMap<Id, RuntimeChoice>,
    /// Roles whose saved selection cannot be resolved, with the reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub problems: BTreeMap<Id, String>,
}

/// The entry a configuration has for a role: the exact revision, or the newest revision of
/// the same role when the project moved on after the run was frozen.
pub(crate) fn saved_key<'a>(configuration: &'a Value, role: &str) -> Option<&'a str> {
    let keys = || {
        ["role_agent_bindings", "role_runtime_bindings"]
            .into_iter()
            .filter_map(|field| configuration[field].as_object())
            .flat_map(|map| map.keys())
            .map(String::as_str)
    };
    if let Some(exact) = keys().find(|key| *key == role) {
        return Some(exact);
    }
    let (identity, _) = parse_source_reference(role).ok()?;
    keys()
        .filter_map(|key| {
            let (candidate, version) = parse_source_reference(key).ok()?;
            (candidate == identity).then_some((version, key))
        })
        .max()
        .map(|(_, key)| key)
}

/// Resolves every role of `agents` that `configuration` selects. A role it does not
/// mention is absent from the result and keeps its frozen runtime.
pub(crate) fn saved_runtime(
    state: &ProjectState,
    configuration: &ConfigurationRecord,
    agents: &BTreeMap<Id, Id>,
) -> Result<SavedRuntime> {
    let data = &configuration.data;
    let bindings = crate::standards::role_runtime_bindings(&data["role_runtime_bindings"])?;
    let mut saved = SavedRuntime {
        configuration_ref: configuration.id.clone(),
        roles: BTreeMap::new(),
        problems: BTreeMap::new(),
    };
    for (role, frozen_agent) in agents {
        let Some(key) = saved_key(data, role) else {
            continue;
        };
        let agent = data["role_agent_bindings"][key]
            .as_str()
            .unwrap_or(frozen_agent);
        match state.resolve_agent_with_runtime(agent, bindings.get(key)) {
            Ok(composition) => {
                saved.roles.insert(
                    role.clone(),
                    RuntimeChoice {
                        harness_ref: composition.harness_ref,
                        model_ref: composition.model_ref,
                    },
                );
            }
            Err(error) => {
                saved.problems.insert(role.clone(), error.message);
            }
        }
    }
    Ok(saved)
}

/// One role of one frozen plan against the saved selection.
#[derive(Debug, Clone)]
pub(crate) struct RoleRuntime {
    pub role_ref: Id,
    pub agent_ref: Id,
    pub from: Option<RuntimeChoice>,
    /// None when the saved configuration does not select this role.
    pub to: Option<RuntimeChoice>,
    pub problem: Option<String>,
}
impl RoleRuntime {
    pub fn changed(&self) -> bool {
        self.problem.is_some() || self.to.is_some() && self.to != self.from
    }
    pub fn view(&self, state: &ProjectState, orchestrator: Option<&str>) -> Value {
        json!({"role_ref":self.role_ref,
            "role_name":state.configuration(&self.role_ref).map(|row| row.name.clone()).ok(),
            "agent_ref":self.agent_ref,"orchestrator":orchestrator == Some(self.role_ref.as_str()),
            "from":self.from.as_ref().map(|choice| choice.view(state)),
            "to":self.to.as_ref().or(self.from.as_ref()).map(|choice| choice.view(state)),
            "configured":self.to.is_some() || self.problem.is_some(),
            "changed":self.changed(),"problem":self.problem})
    }
}

pub(crate) fn compare(
    state: &ProjectState,
    agents: &BTreeMap<Id, Id>,
    frozen: &BTreeMap<Id, AgentRuntimeBinding>,
    saved: &SavedRuntime,
) -> Vec<RoleRuntime> {
    agents
        .iter()
        .map(|(role, agent)| RoleRuntime {
            role_ref: role.clone(),
            agent_ref: agent.clone(),
            from: state
                .resolve_agent_with_runtime(agent, frozen.get(role))
                .ok()
                .map(|composition| RuntimeChoice {
                    harness_ref: composition.harness_ref,
                    model_ref: composition.model_ref,
                }),
            to: saved.roles.get(role).cloned(),
            problem: saved.problems.get(role).cloned(),
        })
        .collect()
}

/// The selection a frozen plan was compiled under, with its permission choices pinned.
pub(crate) fn plan_state(
    catalog: &ProjectState,
    plan: &ConfiguredWorkflowPlan,
) -> Result<ProjectState> {
    let mut state = crate::standards::selection_state(
        catalog,
        &crate::frozen_views::selection_configuration(&plan.execution_selection),
    );
    crate::frozen_views::pin_permission_defaults(&mut state, &plan.permission_locks)?;
    Ok(state)
}

/// Whether the harness of the manager can run a manager at all.
pub(crate) fn orchestrator_problem(state: &ProjectState, choice: &RuntimeChoice) -> Option<String> {
    let provider = state
        .configuration(&choice.harness_ref)
        .ok()
        .and_then(|row| row.data["provider"].as_str().map(str::to_owned))
        .unwrap_or_default();
    (!driver_supports(&provider, "orchestration"))
        .then(|| "此 Harness 尚不支持团队主管使用的编排工具".into())
}

/// `plan` with the changed roles on their saved runtime. Every reason that forbids it is
/// returned with its role, so a person sees all of them at once.
pub(crate) fn switched_plan(
    state: &ProjectState,
    scope: &Scope,
    plan: &ConfiguredWorkflowPlan,
    roles: &[RoleRuntime],
) -> Result<(ConfiguredWorkflowPlan, Vec<(Id, String)>)> {
    let mut next = plan.clone();
    let mut refused = Vec::new();
    let mut switched = BTreeMap::new();
    for role in roles.iter().filter(|role| role.changed()) {
        if let Some(problem) = &role.problem {
            refused.push((
                role.role_ref.clone(),
                format!("项目当前配置无法解析：{problem}"),
            ));
            continue;
        }
        let Some(choice) = &role.to else { continue };
        match compose(state, scope, plan, role, choice) {
            Ok(composition) => {
                for id in [&choice.harness_ref, &choice.model_ref]
                    .into_iter()
                    .chain(composition.tools.iter())
                {
                    next.definitions
                        .insert(id.clone(), state.configuration(id)?.clone());
                }
                next.role_runtime_bindings
                    .insert(role.role_ref.clone(), choice.binding());
                switched.insert(role.role_ref.as_str(), choice.harness_ref.as_str());
            }
            Err(error) => refused.push((role.role_ref.clone(), error.message)),
        }
    }
    // A plan also holds the locks of the child workflows it may still start.
    let mut documents = vec![(plan.workflow_revision_id.clone(), plan.document.clone())];
    for row in plan
        .definitions
        .values()
        .filter(|row| row.r#type == "workflow" && row.id != plan.workflow_revision_id)
    {
        documents.push((row.id.clone(), state.resolve_workflow_source(row)?));
    }
    let mut denied = BTreeSet::new();
    for (workflow, document) in &documents {
        for step in &document.steps {
            let Some((role, harness)) = matches!(step.executor, StepExecutor::Agent { .. })
                .then(|| document.role(step))
                .flatten()
                .and_then(|role| switched.get_key_value(role))
            else {
                continue;
            };
            let Some(lock) = next
                .permission_locks
                .get_mut(&format!("{workflow}:{}", step.key))
            else {
                continue;
            };
            let resolved = step_permission_selection(state, step)
                .and_then(|selection| resolve_scoped_permission_lock(state, harness, &selection));
            match resolved {
                Ok(bound)
                    if bound.harness.profile == lock.harness.profile
                        && bound.sandbox == lock.sandbox =>
                {
                    lock.harness = bound.harness;
                }
                Ok(_) => {
                    denied.insert((
                        role.to_string(),
                        format!("步骤 {} 在新 Harness 上的权限档或沙箱不同", step.name),
                    ));
                }
                Err(error) => {
                    denied.insert((
                        role.to_string(),
                        format!("步骤 {} 的权限无法解析：{}", step.name, error.message),
                    ));
                }
            }
        }
    }
    refused.extend(denied);
    Ok((next, refused))
}

fn compose(
    state: &ProjectState,
    scope: &Scope,
    plan: &ConfiguredWorkflowPlan,
    role: &RoleRuntime,
    choice: &RuntimeChoice,
) -> Result<AgentComposition> {
    let next = state.resolve_agent_with_runtime(&role.agent_ref, Some(&choice.binding()))?;
    crate::governance::validate_composition(state, &next, scope)?;
    let before = state.resolve_agent_with_runtime(
        &role.agent_ref,
        plan.role_runtime_bindings.get(&role.role_ref),
    )?;
    require(
        before.skills == next.skills && before.spec_refs == next.spec_refs,
        "切换后岗位的技能或规格会改变",
    )?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_follows_its_exact_entry_and_otherwise_the_newest_revision_of_the_same_role() {
        let configuration = json!({
            "role_agent_bindings":{"review:1":"a:1","review:3":"a:3","build:2":"b:1"},
            "role_runtime_bindings":{"check:4":{"model_ref":"m:1"}}
        });
        assert_eq!(saved_key(&configuration, "review:1"), Some("review:1"));
        assert_eq!(saved_key(&configuration, "review:2"), Some("review:3"));
        assert_eq!(saved_key(&configuration, "check:1"), Some("check:4"));
        assert_eq!(saved_key(&configuration, "other:1"), None);
    }

    #[test]
    fn a_role_the_project_does_not_select_keeps_its_runtime() {
        let choice = RuntimeChoice {
            harness_ref: "h:1".into(),
            model_ref: "m:1".into(),
        };
        let role = |to: Option<RuntimeChoice>, problem: Option<&str>| RoleRuntime {
            role_ref: "r:1".into(),
            agent_ref: "a:1".into(),
            from: Some(choice.clone()),
            to,
            problem: problem.map(str::to_owned),
        };
        assert!(!role(None, None).changed());
        assert!(!role(Some(choice.clone()), None).changed());
        assert!(role(None, Some("missing")).changed());
        let mut other = choice.clone();
        other.model_ref = "m:2".into();
        assert!(role(Some(other), None).changed());
    }
}
