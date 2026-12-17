//! Template defaults are resolved from the active database catalog.
use crate::*;

/// Resolve a default selection against the current published catalog before adoption.
pub fn resolve_configuration_defaults(
    state: &ProjectState,
    value: &Value,
    project: Option<&str>,
) -> Value {
    let scope = project.map(Scope::project).unwrap_or_else(Scope::global);
    let latest = |reference: &str| {
        let identity = reference
            .rsplit_once(':')
            .and_then(|(identity, version)| version.parse::<u64>().ok().map(|_| identity));
        identity
            .and_then(|identity| {
                state
                    .governance
                    .iter()
                    .filter(|record| {
                        record.definition_id == identity
                            && record.is_definition()
                            && record.immutable
                            && record.scope.visible_from(&scope)
                            && template_record_current(state, record)
                            && !template_record_disabled(state, record)
                            && !configuration_retired(state, record)
                    })
                    .max_by_key(|record| record.version)
                    .map(|record| record.id.clone())
            })
            .unwrap_or_else(|| reference.to_owned())
    };
    let mut result = value.clone();
    for key in [
        "standard_ref",
        "workflow_ref",
        "task_workflow_ref",
        "model_ref",
        "harness_ref",
        "sandbox_ref",
        "capability_ref",
        "harness_permission_ref",
        "sandbox_permission_ref",
        "orchestrator_role_ref",
    ] {
        if let Some(reference) = value[key].as_str() {
            result[key] = json!(latest(reference));
        }
    }
    if let Some(bindings) = value["role_agent_bindings"].as_object() {
        result["role_agent_bindings"] = Value::Object(
            bindings
                .iter()
                .map(|(role, agent)| {
                    (
                        latest(role),
                        agent
                            .as_str()
                            .map_or_else(|| agent.clone(), |agent| json!(latest(agent))),
                    )
                })
                .collect(),
        );
    }
    result
}

pub(crate) fn role_deleted(s: &ProjectState, role: &ConfigurationRecord) -> bool {
    s.governance
        .iter()
        .any(|r| r.r#type == "role_retirement" && r.definition_id == role.definition_id)
}

impl Engine {
    pub(crate) fn package_default(&self, project: &str, key: &str) -> Result<Option<Value>> {
        match self.domain_reader.as_ref() {
            Some(reader) => reader.project_default(project, key),
            None => Ok(None),
        }
    }

    pub(crate) fn release_orchestration(&self, project: Option<&str>) -> Result<Value> {
        if let Some(project) = project
            && let Some(choice) = self.package_default(project, "orchestration")?
        {
            return Ok(choice);
        }
        Ok(json!(OrchestrationSelection::default()))
    }

    pub fn configuration_defaults(&self, project: Option<&str>) -> Result<Value> {
        self.configuration_defaults_view(project, true)
    }
    pub fn configuration_default_selection(&self, project: Option<&str>) -> Result<Value> {
        self.configuration_defaults_view(project, false)
    }
    fn configuration_defaults_view(&self, project: Option<&str>, full: bool) -> Result<Value> {
        let s = self.store.configuration_snapshot()?.state.as_ref().clone();
        let mut defaults = current_template_defaults(&s)
            .ok_or_else(|| err("configuration_required", "模板目录尚未初始化"))?;
        if let Some(project) = project {
            for key in [
                "standard_ref",
                "workflow_ref",
                "task_workflow_ref",
                "role_agent_bindings",
                "orchestration",
                "orchestrator_role_ref",
                "model_ref",
                "harness_ref",
                "sandbox_ref",
                "capability_ref",
                "harness_permission_ref",
                "sandbox_permission_ref",
            ] {
                if let Some(value) = self.package_default(project, key)? {
                    defaults[key] = value;
                }
            }
        }
        defaults = resolve_configuration_defaults(&s, &defaults, project);
        let scope = project.map(Scope::project).unwrap_or(Scope::global());
        for agent in defaults["role_agent_bindings"]
            .as_object()
            .into_iter()
            .flat_map(|rows| rows.values())
        {
            let r =
                crate::governance::reference(&s, agent.as_str().unwrap_or(""), "agent", &scope)?;
            crate::governance::validate_composition(&s, &s.resolve_agent(&r.id)?, &scope)?;
        }
        if let Some(workflow) = defaults["workflow_ref"].as_str() {
            crate::governance::reference(&s, workflow, "workflow", &scope)?;
        }
        defaults["orchestration"] = self.release_orchestration(project)?;
        defaults["manager_turn_timeout_minutes"] =
            json!(crate::workflow_driving::DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES);
        if full {
            defaults["records"] = json!(
                crate::templates::pinned_template_records(&s, Some(&defaults))
                    .into_iter()
                    .filter(|r| configuration_visible(&s, r, project))
                    .collect::<Vec<_>>()
            );
            defaults["sandboxes"] = json!(
                s.sandboxes
                    .iter()
                    .filter(|b| json!(b.id) == defaults["sandbox_ref"])
                    .collect::<Vec<_>>()
            );
            defaults["materializations"] = json!(
                s.governance
                    .iter()
                    .filter(|r| r.r#type == "harness_materialization"
                        && json!(r.definition_id) == defaults["harness_ref"])
                    .collect::<Vec<_>>()
            );
        }
        defaults["catalog_generation"] = json!(template_catalog_generation(&s));
        Ok(defaults)
    }

    /// Save package defaults on an explicit launch when the project has no selection yet.
    pub fn ensure_project_configuration(&self) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        let current = || {
            self.query(
                "query.project_configuration",
                &json!({"project_id":project,"view":"selection"}),
                1,
            )
        };
        if let Some(selected) = current()?.get("configuration").filter(|v| !v.is_null()) {
            return Ok(selected.clone());
        }
        let mut defaults = self.configuration_default_selection(Some(&project))?;
        defaults["source_configuration_id"] = Value::Null;
        let metadata = self.store.project_metadata()?;
        let result = self.execute(
            "project.configuration.update",
            Command {
                command_id: format!(
                    "project-defaults:{}",
                    configuration_hash(&(&project, metadata.revision, &defaults))
                ),
                target: Some(project.clone()),
                expected_revision: Some(metadata.revision),
                payload: defaults,
            },
        );
        match result {
            Err(error) if error.code == "revision_conflict" => current()?["configuration"]
                .as_object()
                .map(|record| json!(record))
                .ok_or(error),
            result => result,
        }
    }
}
