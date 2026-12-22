//! What one step may read, how, and which reference goes where. Everything here
//! is taken from the task the kernel renders for this very execution, so the
//! guide cannot name an input the step lacks or omit one it has.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// The platform tools this step holds, by the name the provider calls.
fn tools(instance: &ConfiguredWorkflowInstance, step: &StepDefinition) -> BTreeMap<String, String> {
    step.access
        .tool_refs
        .iter()
        .filter_map(|id| instance.plan.definitions.get(id))
        .filter_map(|record| record.decode::<ToolDefinition>().ok())
        .map(|tool| (tool.qualified_name.clone(), tool.call_name()))
        .collect()
}

pub(super) fn guide(
    instance: &ConfiguredWorkflowInstance,
    step: &StepDefinition,
    execution: &StepExecution,
) -> Result<Value> {
    // The guide is part of this context; rendering must not depend on the last one.
    let mut current = execution.clone();
    current.runtime_context = Value::Null;
    let rendered = render_source_task(instance, step, &current, None)?;
    let rendered: Value =
        serde_json::from_str(&rendered).map_err(|e| err("serialization", e.to_string()))?;
    Ok(describe(
        &rendered,
        &execution.inputs,
        &tools(instance, step),
        step,
    ))
}

/// Material files named anywhere inside an input value: those the step may
/// inspect, and the sealed ones only the platform may use.
fn materials<'a>(value: &'a Value, open: &mut BTreeSet<&'a str>, sealed: &mut BTreeSet<&'a str>) {
    match value {
        Value::Object(fields) => {
            if let Some(id) = value["material_id"].as_str() {
                let kept_apart = value["purpose"]
                    .as_str()
                    .is_some_and(|purpose| purpose.starts_with("holdout:"));
                if kept_apart {
                    sealed.insert(id);
                } else {
                    open.insert(id);
                }
            }
            for child in fields.values() {
                materials(child, open, sealed);
            }
        }
        Value::Array(items) => {
            for child in items {
                materials(child, open, sealed);
            }
        }
        _ => {}
    }
}

fn describe(
    rendered: &Value,
    frozen: &BTreeMap<String, Value>,
    tools: &BTreeMap<String, String>,
    step: &StepDefinition,
) -> Value {
    let reader = tools.get("workflow.outputs.read");
    let inspector = tools.get("material.process");
    let mounted = step.access.workspace_input.as_deref();
    let mut any_material = false;
    let inputs: serde_json::Map<String, Value> = rendered["input_sources"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, source)| {
            let value = &rendered["inputs"][name];
            let mut entry = json!({"evidence_source_ref":source["evidence_source_ref"]});
            if source["source_output_id"].is_string() {
                entry["output_id"] = source["source_output_id"].clone();
            }
            entry["read"] = if value.is_null() {
                json!({"method":"absent","meaning":"This optional input was not supplied."})
            } else if value["complete"] == false && value["read_tool"].is_string() {
                json!({"method":"paged","tool":value["read_tool"],"arguments":value["arguments"]})
            } else {
                json!({"method":"inline","at":format!("inputs.{name}")})
            };
            let (mut open, mut sealed) = (BTreeSet::new(), BTreeSet::new());
            if let Some(value) = frozen.get(name) {
                materials(value, &mut open, &mut sealed);
            }
            if !open.is_empty() {
                any_material = true;
                entry["materials"] = match inspector {
                    Some(tool) => json!({"method":"material_inspection","tool":tool,"material_ids":open}),
                    None => json!({"method":"unavailable","material_ids":open,
                        "meaning":"This step has no material tool. Use only what the input text says about these files."}),
                };
            }
            if !sealed.is_empty() {
                entry["sealed_material_ids"] = json!(sealed);
            }
            if mounted == Some(name.as_str()) {
                entry["mounted_as_workspace"] = json!(true);
            }
            (name.clone(), entry)
        })
        .collect();
    let mut references = json!({
        "evidence_source_ref":"execution-input:<execution>:<input>. Goes into source_ref of a review location. It is an ids value for reading only where an input above shows it in read.arguments, and then without pointer.",
    });
    if let Some(tool) = reader {
        references["output_id"] = json!(format!(
            "Identifies one produced output. Goes into ids of {tool}. Never into pointer, and never replaced by an execution id, a step name or a material id."
        ));
        references["pointer"] = json!(
            "A JSON pointer into the value being read, for example /summary. Copy the pointer an input shows; otherwise leave it empty. It never holds an id."
        );
    }
    if any_material && let Some(tool) = inspector {
        references["material_id"] = json!(format!(
            "Identifies an uploaded file. Goes into materials of {tool} together with its sha256, copied from the input. It is not an output id and cannot be paged as one."
        ));
    }
    let rework: BTreeSet<&str> = rendered["rework"]["outputs"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, id)| id)
        .chain([
            &rendered["rework"]["assessment"]["producer_output_id"],
            &rendered["rework"]["assessment"]["report_output_id"],
        ])
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .collect();
    let mut guide = json!({
        "inputs":inputs,
        "references":references,
        "scope":"These inputs, plus anything this context hands you with its own read arguments, are everything this step may read. Outputs of other steps, other workflows and other projects are refused; ids seen in step_session.steps are orientation only unless listed under read_inputs. If a needed fact is missing, report it instead of trying further ids.",
    });
    if mounted.is_some() && step.access.workspace_input_internal {
        guide["workspace"] = json!(
            "The platform mounted this step's workspace. Read its files with your file tools; its reference is not an input."
        );
    }
    if !rework.is_empty() && reader.is_some() {
        guide["rework_output_ids"] = json!(rework);
    }
    if inputs_have_sealed(&guide) {
        guide["sealed_materials"] = json!(
            "Files listed as sealed are kept apart for independent acceptance. The platform refuses them as analysis input; do not try to open them."
        );
    }
    guide
}

fn inputs_have_sealed(guide: &Value) -> bool {
    guide["inputs"]
        .as_object()
        .into_iter()
        .flatten()
        .any(|(_, entry)| entry["sealed_material_ids"].is_array())
}

#[cfg(test)]
#[path = "step_inputs_tests.rs"]
mod tests;
