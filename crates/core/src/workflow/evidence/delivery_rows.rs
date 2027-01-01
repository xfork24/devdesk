//! The rows a delivery type declares, checked against what the delivering step really received
//! and what it delivered in the round before. Self-check and submission read the same answer.
use crate::{
    concurrency::ReadSet,
    platform_facts::{one, restored},
    workflow_resources::version,
    *,
};

/// A delivery type without its revision.
fn identity(reference: &str) -> &str {
    reference.rsplit_once(':').map_or(reference, |(id, _)| id)
}

impl Engine {
    pub(crate) fn delivery_row_problems(
        &self,
        instance: &ConfiguredWorkflowInstance,
        step: &StepDefinition,
        execution: &StepExecution,
        delivery: &ConfigurationRecord,
        value: &Value,
    ) -> Result<(Vec<String>, ReadSet)> {
        let definition: DeliveryTypeDefinition = delivery.decode()?;
        let mut reads = ReadSet::default();
        if definition.coverage.is_empty() {
            return Ok((vec![], reads));
        }
        let mut context = RowContext::default();
        for (name, binding) in &step.inputs {
            if let InputBinding::Source { source } = binding
                && source.pointer.is_empty()
                && let Some(port) = instance.plan.document.bound_port(source)
                && let Some(input) = execution.inputs.get(name)
            {
                context
                    .inputs
                    .entry(identity(&port.delivery_ref))
                    .or_default()
                    .push(input);
            }
        }
        let mut previous = None;
        for (port, output) in execution.rework.iter().flat_map(|rework| &rework.outputs) {
            if step
                .outputs
                .get(port)
                .is_none_or(|port| port.delivery_ref != delivery.id)
            {
                continue;
            }
            let selected = one(self.store.as_ref(), "governance", output)?;
            reads = reads.merge([version(&selected)])?;
            let row = restored(self, &selected)?;
            require(
                row.r#type == "workflow_output" && row.immutable,
                "上一轮交付不是封存产物",
            )?;
            previous = Some(row);
        }
        context.previous = previous.as_ref().map(|row| &row.data["value"]);
        let problems = definition
            .coverage
            .iter()
            .flat_map(|rule| rule.problems(value, &context))
            .collect();
        Ok((problems, reads))
    }
}
