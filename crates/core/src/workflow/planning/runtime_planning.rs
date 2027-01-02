//! A manager that still plans, with no workflow yet, and a project configuration that moved
//! meanwhile. A person who resumes it has the request admitted under the one saved now.
use crate::{
    auto_planning::{planning_configuration, planning_digest, require_planner},
    concurrency::*,
    runtime_adoption::{SwitchedManager, refusal_error, role_refusal, role_views},
    runtime_members::{manager_wait, session_busy},
    runtime_targets::{
        RoleRuntime, RuntimeChoice, SavedRuntime, compare, orchestrator_problem, saved_runtime,
    },
    standards::{project_configuration, role_runtime_bindings},
    work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit,
    *,
};
use std::collections::BTreeMap;

/// The runtime a planning request would launch with, against the saved configuration.
pub(crate) struct PlanningSwitch {
    pub saved: SavedRuntime,
    pub roles: Vec<RoleRuntime>,
    pub refusals: Vec<Value>,
    pub changed: bool,
    /// The runtime of every role the request was made with.
    frozen: BTreeMap<Id, AgentRuntimeBinding>,
}

impl Engine {
    pub(crate) fn planning_switch(
        &self,
        controller: &WorkflowController,
        state: &ProjectState,
    ) -> Result<Option<PlanningSwitch>> {
        let Some(request) = &controller.planning else {
            return Ok(None);
        };
        let Some(current) = project_configuration(state, &controller.project_id) else {
            return Ok(None);
        };
        let owner = WorkOwnerFacts::read(self.store.as_ref(), &controller.owner_id)?;
        let basis = planning_configuration(state, &owner, request);
        let mut agents: BTreeMap<Id, Id> =
            serde_json::from_value(request["role_agent_bindings"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        agents.insert(
            controller.role_ref.clone(),
            controller.agent_revision_id.clone(),
        );
        let mut frozen = match request.get("role_runtime_bindings") {
            Some(bindings) => role_runtime_bindings(bindings)?,
            None => role_runtime_bindings(
                basis.map_or(&Value::Null, |row| &row.data["role_runtime_bindings"]),
            )?,
        };
        match &controller.role_runtime_binding {
            Some(binding) => frozen.insert(controller.role_ref.clone(), binding.clone()),
            None => frozen.remove(&controller.role_ref),
        };
        let saved = saved_runtime(state, current, &agents)?;
        let roles = compare(state, &agents, &frozen, &saved);
        let changed = roles.iter().any(RoleRuntime::changed);
        let mut refusals = vec![];
        for role in roles.iter().filter(|role| role.changed()) {
            if let Some(reason) = role_problem(state, controller, role) {
                refusals.push(role_refusal(state, &role.role_ref, &reason));
            }
        }
        Ok(Some(PlanningSwitch {
            saved,
            roles,
            refusals,
            changed,
            frozen,
        }))
    }

    /// The request with an explicit runtime, admitted under the configuration saved now.
    fn planning_with_runtime(
        &self,
        controller: &WorkflowController,
        state: &ProjectState,
        bindings: &BTreeMap<Id, AgentRuntimeBinding>,
    ) -> Result<Option<Value>> {
        let owner = WorkOwnerFacts::read(self.store.as_ref(), &controller.owner_id)?;
        Ok(controller.planning.clone().map(|mut request| {
            request["authority_digest"] = json!(planning_digest(state, &owner));
            request["role_runtime_bindings"] = json!(bindings);
            // Saving a configuration also moves the revision of a project that owns the
            // work. An entity keeps its own: a changed entity is another request.
            if owner.id == owner.project {
                request["expected_revision"] = json!(owner.owner.revision);
            }
            request
        }))
    }

    /// Admits a planning request under the configuration saved now, on the runtime it has. A
    /// person who resumes it or answers it goes on with the project as it is: nothing of the
    /// plan has run, and the plan is checked against the same configuration when it starts.
    pub(crate) fn readmit_planning(
        &self,
        controller: &mut WorkflowController,
        state: &ProjectState,
    ) -> Result<()> {
        let Some(request) = &controller.planning else {
            return Ok(());
        };
        let owner = WorkOwnerFacts::read(self.store.as_ref(), &controller.owner_id)?;
        if request["authority_digest"] == planning_digest(state, &owner) {
            return Ok(());
        }
        // A project that never saved a configuration has no runtime of its own to keep.
        let bindings = match self.planning_switch(controller, state)? {
            Some(switch) => switch.frozen,
            None => role_runtime_bindings(&request["role_runtime_bindings"])?,
        };
        controller.planning = self.planning_with_runtime(controller, state, &bindings)?;
        Ok(())
    }

    pub(crate) fn activate_planning_switch(
        &self,
        mut commit: WorkflowCommit<'_>,
        selected: &ResourceSnapshot,
        change: ConfigurationRecord,
        catalog: &ConfigurationCatalogSnapshot,
        saved: &SavedRuntime,
        mut manager: SwitchedManager,
    ) -> Result<()> {
        let state = &catalog.state;
        let controller = &mut manager.controller;
        let switch = self
            .planning_switch(controller, state)?
            .ok_or_else(|| err("blocked", "规划请求已结束"))?;
        require(
            switch.saved.configuration_ref == saved.configuration_ref,
            "等待期间项目配置又有变化，请重新选择恢复方式",
        )?;
        if !switch.refusals.is_empty() {
            return Err(refusal_error(&switch.refusals));
        }
        let mut data = change.data.clone();
        let orchestrator = controller.role_ref.clone();
        data["adoption"]["roles"] = json!(role_views(state, &switch.roles, Some(&orchestrator)));
        if session_busy(&mut commit, controller.session_id.as_deref())? {
            return self.record_runtime_wait(selected, change, data, &[manager_wait()]);
        }
        let mut bindings = switch.frozen.clone();
        for role in switch.roles.iter().filter(|role| role.changed()) {
            if let Some(choice) = &role.to {
                bindings.insert(role.role_ref.clone(), choice.binding());
            }
        }
        controller.planning = self.planning_with_runtime(controller, state, &bindings)?;
        controller.role_runtime_binding = bindings.get(&orchestrator).cloned();
        data["adoption"]["waiting_for"] = json!([]);
        data["status"] = json!("applied");
        let id = change.id.clone();
        commit.replace_record(selected, change, data)?;
        self.resume_switched_manager(commit, &id, None, state, manager)
    }
}

fn role_problem(
    state: &ProjectState,
    controller: &WorkflowController,
    role: &RoleRuntime,
) -> Option<String> {
    if let Some(problem) = &role.problem {
        return Some(format!("项目当前配置无法解析：{problem}"));
    }
    let choice = role.to.as_ref()?;
    match composed(state, controller, role, choice) {
        Err(error) => Some(error.message),
        Ok(_) if role.role_ref != controller.role_ref => None,
        Ok(next) => orchestrator_problem(state, choice).or_else(|| {
            require_planner(state, &next, Some(&controller.policy))
                .err()
                .map(|error| error.message)
        }),
    }
}

fn composed(
    state: &ProjectState,
    controller: &WorkflowController,
    role: &RoleRuntime,
    choice: &RuntimeChoice,
) -> Result<AgentComposition> {
    let next = state.resolve_agent_with_runtime(&role.agent_ref, Some(&choice.binding()))?;
    let scope = Scope::project(&controller.project_id);
    crate::governance::validate_composition(state, &next, &scope)?;
    Ok(next)
}
