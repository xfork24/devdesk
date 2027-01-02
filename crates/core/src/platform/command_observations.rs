//! The original record of a command an author ran, for the independent review of that author's
//! report. A record belongs to the session that ran the command, and the reviewer has another
//! one: it reads here exactly what a report among its own inputs names, and nothing beside it.
use crate::{concurrency::ReadSet, workflow_resources::WorkflowResources, *};

pub(crate) const ID_PREFIX: &str = "command-observation:";

/// The steps whose reports `step` was given and whose own commands it may check. Only an
/// independent reader gets them, and only from a step that writes: what another reader found
/// stays in the report that reader chose to hand over.
fn authors<'a>(
    instance: &'a ConfiguredWorkflowInstance,
    step: &'a StepDefinition,
) -> impl Iterator<Item = (&'a String, &'a StepDefinition)> {
    let independent = step.access.writable_paths.is_empty();
    step.inputs
        .iter()
        .filter(move |(port, _)| {
            independent
                && (!step.access.workspace_input_internal
                    || step.access.workspace_input.as_ref() != Some(*port))
        })
        .filter_map(|(port, binding)| {
            let InputBinding::Source { source } = binding else {
                return None;
            };
            let author = instance.plan.document.steps.iter().find(|s| {
                s.key == source.step
                    && matches!(s.executor, StepExecutor::Agent { .. })
                    && !s.access.writable_paths.is_empty()
            })?;
            Some((port, author))
        })
}

pub(crate) fn available(instance: &ConfiguredWorkflowInstance, step: &StepDefinition) -> bool {
    authors(instance, step).next().is_some()
}

pub(crate) fn guidance() -> Value {
    json!({"tool":"workflow.outputs.read","arguments":{"ids":["command-observation:<64 hex digits>"],"offset":0,"max_bytes":65536},
        "instructions":"When a report among your inputs names a command observation by its 64-digit key, read the platform's own record of that command here: the command, its directory, exit code and full sanitized output. Follow next_offset to the end. Read it before you call the evidence missing. It is what the author's session ran, not a platform test receipt."})
}

/// A page of one record. `params` is the request as it was made.
pub(crate) fn read(
    engine: &Engine,
    resources: &WorkflowResources,
    step: &StepDefinition,
    id: &str,
    params: &Value,
    budget: usize,
    reads: &mut ReadSet,
) -> Result<Value> {
    let key = id.strip_prefix(ID_PREFIX).unwrap_or_default();
    require(
        key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "原始命令记录的编号是 64 位十六进制数，写成 command-observation:<编号>",
    )?;
    require(
        params["pointer"].as_str().unwrap_or("").is_empty(),
        "原始命令记录整份分页读取，不另传 pointer",
    )?;
    let (instance, execution) = (&resources.instance, &resources.execution);
    let named = authors(instance, step)
        .filter(|(port, _)| {
            execution
                .inputs
                .get(*port)
                .is_some_and(|value| value.to_string().contains(key))
        })
        .map(|(_, author)| author)
        .collect::<Vec<_>>();
    if named.is_empty() {
        return Err(err(
            "permission_denied",
            "只能读取当前输入里由编写步骤的报告写明编号的原始命令记录。请核对编号；报告没有写明时，按缺少原始证据处理",
        ));
    }
    for author in named {
        let Some(produced) = instance.steps.iter().find(|e| e.step == author.key) else {
            continue;
        };
        for session in
            crate::step_sessions::harness_sessions(engine, &instance.project_id, produced, reads)?
        {
            let Some(record) =
                engine
                    .harness
                    .command_observation(&instance.project_id, &session, key)?
            else {
                continue;
            };
            let mut page = params.clone();
            page["max_bytes"] = json!(budget);
            let mut chunk = crate::orchestration::read_chunk(&record, &page)?;
            chunk["id"] = json!(id);
            chunk["step"] = json!(author.key);
            return Ok(chunk);
        }
    }
    Err(err(
        "not_found",
        "平台没有保存这个编号的命令记录。请核对编号；报告写错时按缺少原始证据处理",
    ))
}
