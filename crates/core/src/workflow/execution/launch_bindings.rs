//! Agent choices of a launch that names its workflow. A project keeps the agent
//! revisions it saved; a workflow of an upgraded package may need skills that only
//! the package's later revisions of the same agents carry.
use crate::*;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// `saved` over `defaults`, except that a saved revision which lacks a skill this
/// workflow requires gives way to the later revision of the same agent in `defaults`.
/// Another agent, or a later revision, is the project's own choice and stays: the
/// launch then reports what is missing.
pub(crate) fn launch_bindings(
    engine: &Engine,
    catalog: &ProjectState,
    workflow: Option<&str>,
    scope: &Scope,
    defaults: &Map<String, Value>,
    saved: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let mut bindings = defaults.clone();
    bindings.extend(saved.clone());
    let Some(workflow) = workflow.and_then(|id| catalog.configuration(id).ok()) else {
        return Ok(bindings);
    };
    let mut outdated: BTreeMap<String, Value> = saved
        .iter()
        .filter_map(|(role, agent)| {
            let default = defaults.get(role)?;
            later_revision(catalog, agent, default).then(|| (role.clone(), default.clone()))
        })
        .collect();
    while !outdated.is_empty() {
        let chosen: BTreeMap<Id, Id> = serde_json::from_value(Value::Object(bindings.clone()))
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let Err(error) =
            engine.compile_configured_workflow(catalog, workflow, scope, Some(&chosen))
        else {
            break;
        };
        let Some(lacking) = error
            .context
            .iter()
            .find(|item| item.operation == "missing_required_skill")
            .map(|item| item.details["agent"].clone())
        else {
            break;
        };
        let roles: Vec<String> = outdated
            .keys()
            .filter(|role| bindings[role.as_str()] == lacking)
            .cloned()
            .collect();
        if roles.is_empty() {
            break;
        }
        for role in roles {
            if let Some(agent) = outdated.remove(&role) {
                bindings.insert(role, agent);
            }
        }
    }
    Ok(bindings)
}

fn later_revision(catalog: &ProjectState, saved: &Value, default: &Value) -> bool {
    let agent = |value: &Value| catalog.configuration(value.as_str()?).ok();
    agent(saved)
        .zip(agent(default))
        .is_some_and(|(saved, default)| {
            saved.definition_id == default.definition_id && saved.version < default.version
        })
}
