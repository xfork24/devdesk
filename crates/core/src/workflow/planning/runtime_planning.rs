//! A runtime switch while the manager still plans and no workflow exists yet. The request
//! was admitted under one state of the project; only its runtime selection may have moved.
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
    /// The project saved another configuration since, and nothing else in it moved.
    movable: bool,
}

/// Whether two saved configurations agree on everything but who runs on which model.
fn only_runtime_differs(before: &Value, after: &Value) -> bool {
    let rest = |data: &Value| {
        let mut data = data.clone();
        if let Some(fields) = data.as_object_mut() {
            fields.remove("role_runtime_bindings");
            fields.remove("role_agent_bindings");
            fields.remove(crate::runtime_decisions::SAVED_BY);
        }
        data
    };
    rest(before) == rest(after)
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
        let movable = basis.is_some_and(|basis| only_runtime_differs(&basis.data, &current.data));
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
        if changed && !movable {
            refusals.push(json!({"name":"规划",
                "reason":"规划期间项目的其他配置也已变化，请取消规划后重新发起"}));
        }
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
            movable,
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

    /// Keeps the frozen runtime of a planning request although the project selects another
    /// one now, so that its plan is still accepted.
    pub(crate) fn keep_planning_runtime(
        &self,
        controller: &mut WorkflowController,
        state: &ProjectState,
    ) -> Result<()> {
        if let Some(switch) = self
            .planning_switch(controller, state)?
            .filter(|switch| switch.movable)
        {
            controller.planning = self.planning_with_runtime(controller, state, &switch.frozen)?;
        }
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
