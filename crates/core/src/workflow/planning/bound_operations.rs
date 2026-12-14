//! An entity whose submitted result is produced directly from its input by
//! a named tool must keep the admitted operation, even on a fixed graph.
//! Checking the tool name alone would miss changes to its literal arguments.
use super::*;
use crate::domain_entities::{DomainWorkflowBinding, workflow_binding_key};

fn same_operation(before: &StepDefinition, after: &StepDefinition) -> bool {
    let mut allowed = before.clone();
    // Scheduling, presentation and tighter ordering remain editable. The
    // ordinary change compiler still validates permissions and time limits.
    allowed.budget = after.budget.clone();
    allowed.name.clone_from(&after.name);
    allowed.stage.clone_from(&after.stage);
    allowed.dependencies.clone_from(&after.dependencies);
    before
        .dependencies
        .iter()
        .all(|d| after.dependencies.contains(d))
        && allowed == *after
}

fn reads_owner(step: &StepDefinition, input: &str) -> bool {
    let StepExecutor::Tool { arguments, .. } = &step.executor else {
        return false;
    };
    arguments.values().chain(step.inputs.values()).any(|binding|
        matches!(binding,InputBinding::Source{source} if source.step=="$input" && source.port==input)
    )
}

pub(super) fn preserve(
    engine: &Engine,
    facts: &mut ChangeFacts,
    root: &WorkflowHeaderFacts,
    preview: &NativePreview,
) -> Result<()> {
    let original = &root.instance.plan.document;
    if root.instance.parent_execution_id.is_some()
        || !original.outputs.values().any(|source| {
            original
                .steps
                .iter()
                .any(|s| s.key == source.step && matches!(s.executor, StepExecutor::Tool { .. }))
        })
    {
        return Ok(());
    }
    let Some(frozen) = facts.row(engine, "governance", &workflow_binding_key(&root.record.id))?
    else {
        return Ok(());
    };
    require(
        frozen.r#type == "domain_workflow_binding"
            && frozen.definition_id == root.record.id
            && frozen.immutable,
        "领域提交绑定与原执行不符",
    )?;
    let contract: DomainWorkflowBinding = serde_json::from_str(&text(&frozen.data, "contract")?)
        .map_err(|e| err("storage", e.to_string()))?;
    let next = &preview.plan.document;
    let mut protected = false;
    for port in contract.outputs.keys() {
        let Some(source) = original.outputs.get(port) else {
            continue;
        };
        let Some(step) = original
            .steps
            .iter()
            .find(|s| s.key == source.step && reads_owner(s, &contract.input))
        else {
            continue;
        };
        protected = true;
        require(
            next.outputs.get(port) == Some(source)
                && next
                    .steps
                    .iter()
                    .any(|candidate| same_operation(step, candidate))
                && !preview.bypassed.contains(&step.key)
                && !preview.waivers.iter().any(|(id, _)| id == &step.node_id)
                && next.inputs.get(&contract.input) == original.inputs.get(&contract.input)
                && preview.inputs.get(&contract.input) == root.instance.inputs.get(&contract.input),
            "当前领域批次已绑定原输入、必经工具操作和交付来源。更换规则或原件请创建修订批次",
        )?;
    }
    if protected {
        for step in &next.steps {
            if matches!(
                step.executor,
                StepExecutor::Tool { .. } | StepExecutor::Workflow { .. }
            ) {
                require(
                    original
                        .steps
                        .iter()
                        .any(|s| s.node_id == step.node_id && s.executor == step.executor),
                    "领域批次不能新增或更换未登记的工具动作与子流程",
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_operation_keeps_inputs_and_allows_existing_schedule_authority() {
        let before: StepDefinition = serde_json::from_value(json!({
            "key":"make","name":"Produce","stage":"work","node_id":"bound",
            "dependencies":["checked"],"executor":{"type":"tool","tool_ref":"convert:1",
                "arguments":{"source":{"type":"source","source":{"step":"$input","port":"batch"}},
                "option":{"type":"constant","value":"full"}}}
        }))
        .unwrap();
        assert!(reads_owner(&before, "batch"));
        assert!(!reads_owner(&before, "other"));
        let mut after = before.clone();
        after.budget.timeout_seconds += 60;
        after.name = "New label".into();
        after.dependencies.push("another".into());
        assert!(same_operation(&before, &after));
        after.dependencies.remove(0);
        assert!(!same_operation(&before, &after));
        let mut changed = before.clone();
        let StepExecutor::Tool { arguments, .. } = &mut changed.executor else {
            unreachable!()
        };
        arguments.remove("option");
        assert!(!same_operation(&before, &changed));
    }
}
