//! A retry can read the exact draft left by its predecessor. Drafts carry
//! neither workflow output provenance nor authority to satisfy a check.
use crate::{
    concurrency::ReadSet,
    governance::record,
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    workflow_resources::{WorkflowResources, version},
    *,
};
use std::collections::BTreeMap;

pub(crate) const KIND: &str = "workflow_retry_draft";
pub(crate) const ID_PREFIX: &str = "workflow-retry-draft:";

pub(crate) fn freeze(
    engine: &Engine,
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    previous: &StepExecution,
    previous_step: &StepDefinition,
    next: &mut StepExecution,
    step: &StepDefinition,
) -> Result<()> {
    let instance = &resources.instance;
    let (Some(session), Some(turn)) = (&previous.session_id, &previous.turn_id) else {
        return Ok(());
    };
    if previous.node_id != next.node_id
        || previous.workflow_instance_id != next.workflow_instance_id
        || !matches!(step.executor, StepExecutor::Agent { .. })
    {
        return Ok(());
    }
    // A role without the read tool gets the draft itself instead of a call it cannot make.
    let reads_outputs = instance.plan.definitions.values().any(|row| {
        row.r#type == "tool"
            && row.data["qualified_name"] == "workflow.outputs.read"
            && step.access.tool_refs.contains(&row.id)
    });

    let ports = step
        .outputs
        .iter()
        .filter(|(name, port)| {
            !previous.outputs.contains_key(*name)
                && previous_step
                    .outputs
                    .get(*name)
                    .is_some_and(|old| old.delivery_ref == port.delivery_ref)
        })
        .collect::<Vec<_>>();
    if ports.is_empty() {
        return Ok(());
    }
    let calls = one(
        engine.store.as_ref(),
        "retry_draft_lint_calls",
        &previous.id,
    )?;
    commit.witness([version(&calls)])?;
    let mut checked = BTreeMap::new();
    for raw in calls
        .value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let request = &raw["data"]["request"];
        let caller = &request["caller"];
        if request["project_id"] != instance.project_id
            || request["owner_id"] != instance.owner_id
            || request["instance_id"] != previous.workflow_instance_id
            || caller["execution_id"] != previous.id
            || caller["session_id"] != *session
            || caller["turn_id"] != *turn
        {
            continue;
        }
        let call = one(engine.store.as_ref(), "governance", &text(raw, "id")?)?;
        let row = restored(engine, &call)?;
        commit.witness([version(&call)])?;
        let args = &row.data["request"]["arguments"];
        let receipt = &row.data["receipt"];
        let (Some(delivery), Some(value)) = (
            args["delivery_ref"].as_str(),
            args.get("value").filter(|v| !v.is_null()),
        ) else {
            continue;
        };
        // A lint call names a Delivery, so do not guess a port if it was reused.
        if previous_step
            .outputs
            .values()
            .filter(|p| p.delivery_ref == delivery)
            .count()
            != 1
            || receipt["structure_valid"] != true
            || receipt["delivery_ref"] != delivery
            || receipt["value_digest"] != configuration_hash(value)
        {
            continue;
        }
        checked
            .entry(delivery.to_owned())
            .or_insert((value.clone(), row.id));
    }

    let mut submitted = None;
    let mut unparsed = None;
    if ports
        .iter()
        .any(|(_, port)| !checked.contains_key(&port.delivery_ref))
    {
        let observation = one(engine.store.as_ref(), "workflow_turn_observation", turn)?;
        commit.witness([version(&observation)])?;
        if let Some(raw) = &observation.value
            && raw["turn"]["status"] == "completed"
            && raw["turn"]["session_id"] == *session
            && raw["turn"]["project_id"] == instance.project_id
            && raw["task_source"]["data"]["source"]["execution_id"] == previous.id
            && raw["task_source"]["data"]["source"]["instance_id"] == previous.workflow_instance_id
            && let Some(reply) = raw["assistant"].as_str()
        {
            match crate::agent_output::agent_output_envelope(reply) {
                Ok(output) => submitted = Some(output.value),
                Err(_) if !reply.trim().is_empty() => unparsed = Some(reply.to_owned()),
                Err(_) => {}
            }
        }
    }

    let corrects = instance.plan.definitions.values().any(|row| {
        row.r#type == "tool"
            && row.data["qualified_name"] == "spec.lint"
            && step.access.tool_refs.contains(&row.id)
    });
    let mut drafts = Vec::new();
    for (port, delivery) in ports {
        let reference = &delivery.delivery_ref;
        if let Some(unread) = crate::agent_output::unread_draft(engine, previous, reference)? {
            drafts.push(
                json!({"name":"上一轮未能解析的草稿","filename":format!("{port}.txt"),
                "delivery_ref":reference,"previous_execution_id":previous.id,
                "text":unread.text,"error":unread.error}),
            );
        }
        // The last draft it had checked, also when that one was not yet right.
        let remembered = crate::agent_output::linted_draft(engine, previous, reference)?;
        let valid = checked.get(reference);
        let (value, lint) = if let Some(value) = &remembered
            && valid.is_none_or(|(checked, _)| checked != value)
        {
            (value, None)
        } else if let Some((value, call)) = valid {
            (value, Some(call))
        } else if let Some(value) = submitted
            .as_ref()
            .and_then(|output| output["outputs"].get(port))
        {
            (value, None)
        } else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let Some(definition) = instance.plan.definitions.get(&delivery.delivery_ref) else {
            continue;
        };
        let extension = if definition.data["format"] == "markdown" {
            "md"
        } else {
            "json"
        };
        let basename = definition
            .definition_id
            .rsplit_once(".delivery-")
            .map_or(port.as_str(), |(_, name)| name);
        let name = format!("{}（上一轮草稿）", definition.name);
        let id = format!("{ID_PREFIX}{}:{port}", next.id);
        let manifest = commit.delivery_manifest(
            &id,
            &instance.plan,
            Some(previous_step),
            definition,
            value,
            "draft",
        )?;
        let mut row = record(
            KIND,
            next.id.clone(),
            resources.record.scope.clone(),
            name.clone(),
            1,
            None,
            json!({"execution_id":next.id,"instance_id":next.workflow_instance_id,
                "root_instance_id":instance.root_instance_id,"node_id":next.node_id,"port":port,
                "previous_execution_id":previous.id,"source_turn_id":turn,"delivery":manifest,"failure":previous.failure,
                "source_session_id":session,"source_lint_call_id":lint,
                "filename":format!("{basename}.{extension}"),"delivery_ref":delivery.delivery_ref,
                "value_digest":configuration_hash(value),"value":value}),
            true,
        );
        row.id = id.clone();
        commit.insert_record(&row)?;
        let mut draft = json!({"id":id,"name":name,"filename":row.data["filename"],
            "delivery_ref":row.data["delivery_ref"],"value_digest":row.data["value_digest"],"delivery":row.data["delivery"],
            "previous_execution_id":previous.id});
        if reads_outputs {
            draft["read_tool"] = json!("workflow.outputs.read");
            draft["arguments"] = json!({"instance_id":next.workflow_instance_id,
                "ids":[id],"pointer":"","offset":0,"max_bytes":65536});
        } else {
            draft["value"] = value.clone();
        }
        if corrects && value.is_object() {
            // What the new attempt reads is also what its first correction applies to.
            crate::agent_output::base_draft(engine, next, reference, value)?;
            draft["correction"] =
                json!("spec.lint 已带上这份草稿。用 edits 只写要改的字段，不必整份重写");
        }
        drafts.push(draft);
    }
    // Nothing could be taken apart: the words themselves are still the finished work.
    if let Some(reply) = unparsed.filter(|_| drafts.is_empty()) {
        drafts.push(
            json!({"name":"上一轮未能解析的回复","filename":"上一轮回复.txt",
            "previous_execution_id":previous.id,"text":reply}),
        );
    }
    if !drafts.is_empty() {
        next.runtime_context["retry_drafts"] = json!(drafts);
    }
    Ok(())
}

pub(crate) fn read(
    engine: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    id: &str,
    budget: usize,
    reads: &mut ReadSet,
) -> Result<Value> {
    let execution = &resources.execution;
    require(
        execution.retry_of.is_some()
            && request.arguments["pointer"]
                .as_str()
                .unwrap_or("")
                .is_empty()
            && execution.runtime_context["retry_drafts"]
                .as_array()
                .is_some_and(|drafts| drafts.iter().any(|draft| draft["id"] == id)),
        "只能读取本次重试显式绑定的上一轮草稿",
    )?;
    let selected = one(engine.store.as_ref(), "governance", id)?;
    let row = restored(engine, &selected)?;
    require(
        row.r#type == KIND
            && row.immutable
            && row.scope.project_id() == Some(request.project_id.as_str())
            && row.definition_id == execution.id
            && row.data["execution_id"] == execution.id
            && row.data["previous_execution_id"] == json!(execution.retry_of)
            && row.data["instance_id"] == execution.workflow_instance_id
            && row.data["root_instance_id"] == resources.instance.root_instance_id
            && row.data["node_id"] == execution.node_id
            && row.data["value_digest"] == configuration_hash(&row.data["value"]),
        "草稿与原流程实例、步骤或重试执行不符",
    )?;
    *reads = reads.merge([version(&selected)])?;
    let mut args = request.arguments.clone();
    args["max_bytes"] = json!(budget);
    let mut chunk = crate::orchestration::read_chunk(&row.data["value"], &args)?;
    chunk["id"] = json!(id);
    chunk["filename"] = row.data["filename"].clone();
    chunk["read_only"] = json!(true);
    Ok(chunk)
}
