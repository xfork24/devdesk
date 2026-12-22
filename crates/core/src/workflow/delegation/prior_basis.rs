//! A returning analyst can inspect the specific approved basis they helped
//! prepare, only while its change request is still pending. This never grants
//! access to a target workflow, a signed decision itself or hidden materials.
use super::*;
use crate::{
    ConfiguredWorkflowInstance,
    platform_facts::{one, restored},
};
use devdesk_domain::{StepDefinition, StepExecution};

fn matching_basis<'a>(
    ticket: &'a Value,
    project: &str,
    root: &str,
    owner: &str,
    output: &str,
) -> Option<&'a Value> {
    let basis = &ticket["source_basis"];
    (ticket["source"] == project
        && ticket["root"] == root
        && ticket["owner"] == owner
        && ticket["status"] == "cancelled"
        && ticket["change_request"]["intent"] == "change_requirements"
        && basis["output_id"] == output
        && basis["digest"].is_string()
        && basis["confirmation_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()))
    .then_some(basis)
}

fn visible(value: &Value, project: &str) -> bool {
    match value {
        Value::Object(map) => {
            map.get("project_id").is_none_or(|p| p == project)
                && !map
                    .get("purpose")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.starts_with("holdout:"))
                && (!map.contains_key("material_id")
                    || (value["project_id"] == project && value["purpose"].is_string()))
                && map.values().all(|v| visible(v, project))
        }
        Value::Array(items) => items.iter().all(|v| visible(v, project)),
        _ => true,
    }
}

fn participated(manifest: &Value, step: &str) -> bool {
    manifest["targets"].as_array().is_some_and(|targets| {
        targets.iter().any(|t| {
            t["origin_ref"].is_string()
                && t["binding"]["type"] == "source"
                && t["binding"]["source"]["step"] == step
        })
    })
}

pub(crate) fn previous_basis(
    engine: &Engine,
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    execution: &StepExecution,
    id: &str,
    pointer: &str,
) -> Result<Option<ReadSet>> {
    let root = &instance.root_instance_id;
    let project = &instance.project_id;
    let authorized = |name: &str| {
        step.access.tool_refs.iter().any(|reference| {
            instance
                .plan
                .definitions
                .get(reference)
                .is_some_and(|d| d.data["qualified_name"] == name)
        })
    };
    if !pointer.is_empty()
        || execution.rework.is_none()
        || execution.workflow_instance_id != *root
        || instance.parent_execution_id.is_some()
        || !authorized("query.workflow_delegation")
        || !authorized("workflow.outputs.read")
    {
        return Ok(None);
    }
    let (witness, pending) = pending_tickets(engine, root)?;
    let Some(basis) = pending
        .iter()
        .find_map(|t| matching_basis(t, project, root, &instance.owner_id, id))
    else {
        return Ok(None);
    };
    let (row, content, reads) = engine.workflow_material_source(project, root, id, "")?;
    if row.r#type != "workflow_output"
        || basis["digest"] != configuration_hash(&content)
        || !visible(&content, project)
    {
        return Ok(None);
    }
    let source = row.definition_id.as_str();
    let approval = one(
        engine.store.as_ref(),
        "governance",
        basis["confirmation_id"].as_str().unwrap(),
    )?;
    let inputs = one(
        engine.store.as_ref(),
        "governance",
        &format!("workflow-inputs:{source}"),
    )?;
    let signed = restored(engine, &approval)?;
    let manifest = restored(engine, &inputs)?;
    if row.data["execution_id"] != source
        || signed.r#type != "workflow_confirmation"
        || !signed.immutable
        || signed.scope != row.scope
        || signed.data["execution_id"] != source
        || !engine.source_confirmation_stands(root, source, &signed.data)?
        || !signed.data["outputs"]
            .as_object()
            .is_some_and(|p| p.values().any(|v| v == id))
        || manifest.r#type != "workflow_input_manifest"
        || !manifest.immutable
        || manifest.scope != row.scope
        || manifest.data["execution_id"] != source
        || !participated(&manifest.data, &execution.step)
    {
        return Ok(None);
    }
    Ok(Some(
        reads
            .merge(witness)?
            .merge([version(&approval), version(&inputs)])?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prior_approval_is_specific_to_a_pending_change_and_its_original_source() {
        let original = json!({"owner":"o","root":"r","source":"p","status":"cancelled",
            "change_request":{"intent":"change_requirements"},
            "source_basis":{"output_id":"out","digest":"hash","confirmation_id":"signed"}});
        let permitted = |ticket: &Value| matching_basis(ticket, "p", "r", "o", "out").is_some();
        assert!(permitted(&original));
        for path in [
            "/owner",
            "/source",
            "/root",
            "/status",
            "/change_request/intent",
            "/source_basis/output_id",
            "/source_basis/confirmation_id",
            "/source_basis/digest",
        ] {
            let mut altered = original.clone();
            *altered.pointer_mut(path).unwrap() = Value::Null;
            assert!(!permitted(&altered), "{path}");
        }
        let inputs = json!({"targets":[{"origin_ref":"draft","binding":{"type":"source","source":{"step":"analysis"}}}]});
        assert!(participated(&inputs, "analysis"));
        assert!(!participated(&inputs, "other"));
    }

    #[test]
    fn source_basis_refuses_nested_holdout_and_foreign_materials() {
        let mut data = json!({"answers":[{"evidence":[{"material_id":"sheet","purpose":"input","project_id":"p"}]}]});
        assert!(visible(&data, "p"));
        assert!(!visible(&data, "other"));
        data["answers"][0]["evidence"][0]["purpose"] = json!("holdout:answer");
        assert!(!visible(&data, "p"));
        data["answers"][0]["evidence"][0]["purpose"] = Value::Null;
        assert!(!visible(&data, "p"));
    }
}
