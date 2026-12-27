//! One step, taken out of its run, as a workflow of its own and a first case for it.
//!
//! The paired evaluation already runs an old and a new method on frozen inputs. What a finding
//! lacks is the case: this rebuilds it from the frozen record, so a change can be tried on the
//! step that went wrong without running the whole workflow again. Only an agent step that
//! depends on nothing but its inputs qualifies; for any other the reason is given instead.
use super::*;
use crate::discussion_rules::{READ_HARNESS, READ_SANDBOX};
use devdesk_domain::{InputBinding, PortDefinition, PortSource, StepAccess, StepExecution};

const INPUT: &str = "$input";
/// A comparison also needs a similar material and work that went well. The record of one
/// finding holds neither, so they are named as missing and never made up.
const STILL_NEEDED: [&str; 2] = ["另一份同类材料", "原来通过的任务"];

/// Why a step cannot run on its frozen inputs alone.
fn obstacle(step: &StepDefinition, inputs: &BTreeMap<String, Value>) -> Option<&'static str> {
    if !matches!(step.executor, StepExecutor::Agent { .. }) {
        return Some("这一步不由模型执行，改好后直接复跑同一个检查即可");
    }
    // The compiled step lists what its frozen permissions let it write. A step that could
    // write may have depended on files, whether or not it says so.
    let access = &step.access;
    if access.workspace_input.is_some()
        || access.working_directory.is_some()
        || !access.writable_paths.is_empty()
    {
        return Some("这一步要读写工作区，冻结输入不足以还原当时的环境");
    }
    if access.delivery_input_references {
        return Some("这一步按引用读取其他产物，冻结输入不足以还原当时的内容");
    }
    if step
        .inputs
        .values()
        .any(|binding| matches!(binding, InputBinding::Material { .. }))
    {
        return Some("这一步读取原始材料，单靠冻结输入无法还原");
    }
    step.inputs
        .keys()
        .any(|port| !inputs.contains_key(port))
        .then_some("这一步没有执行到，缺少冻结输入")
}

/// The delivery a binding passes on whole, if it does.
fn delivery<'a>(
    document: &'a WorkflowDefinition,
    source: &PortSource,
) -> Option<&'a PortDefinition> {
    if !source.pointer.is_empty() {
        return None;
    }
    if source.step == INPUT {
        return document.inputs.get(&source.port);
    }
    let from = document.steps.iter().find(|s| s.key == source.step)?;
    from.outputs.get(&source.port)
}

/// A reusable trial has no original input to fill an untyped projection. Only
/// whole, contract-bearing deliveries and immutable constants can be lifted.
/// Unlike the read-only replay view, do not discard any decision or condition.
pub(super) fn isolated(
    document: &WorkflowDefinition,
    step: &StepDefinition,
) -> Option<WorkflowDefinition> {
    // Publishing a read-only stage normalizes the implicit input root to ".".
    let mut access = step.access.clone();
    if access.read_only_paths == ["."] {
        access.read_only_paths.clear();
    }
    if access != StepAccess::default()
        || step.condition != Default::default()
        || step.completion != Default::default()
        || step.confirmation != Default::default()
        || step.harness_permission_ref.as_deref() != Some(READ_HARNESS)
        || step.sandbox_permission_ref.as_deref() != Some(READ_SANDBOX)
    {
        return None;
    }
    let mut inputs = BTreeMap::new();
    for (key, binding) in &step.inputs {
        let value = match binding {
            InputBinding::Source { source }
                if delivery(document, source)?.provided_by.is_none() =>
            {
                Value::Null
            }
            InputBinding::Constant { value } => value.clone(),
            _ => return None,
        };
        inputs.insert(key.clone(), value);
    }
    if obstacle(step, &inputs).is_some() {
        return None;
    }
    let (mut trial, _) = alone(document, step, &inputs);
    if trial.inputs.is_empty() || trial.stages.len() != 1 {
        return None;
    }
    trial.stages[0].node_id.clear();
    trial.stages[0].dispatch = None;
    Some(trial)
}

/// The step alone. A whole delivery becomes an input, so other cases can fill it; a part of
/// one is kept as it was, because no contract describes it.
fn alone(
    document: &WorkflowDefinition,
    step: &StepDefinition,
    inputs: &BTreeMap<String, Value>,
) -> (WorkflowDefinition, BTreeMap<String, Value>) {
    let mut only = step.clone();
    let mut ports = BTreeMap::new();
    let mut case = BTreeMap::new();
    only.node_id = Id::default();
    only.dependencies.clear();
    only.condition = Default::default();
    only.completion = Default::default();
    only.access = StepAccess::default();
    only.confirmation = Default::default();
    // Read only whatever the project allows its ordinary runs: a trial changes nothing.
    only.harness_permission_ref = Some(READ_HARNESS.into());
    only.sandbox_permission_ref = Some(READ_SANDBOX.into());
    for (port, binding) in &mut only.inputs {
        let frozen = inputs[port].clone();
        let whole = match binding {
            InputBinding::Source { source } => delivery(document, source),
            _ => None,
        };
        *binding = match whole {
            Some(contract) => {
                ports.insert(
                    port.clone(),
                    PortDefinition {
                        provided_by: None,
                        ..contract.clone()
                    },
                );
                case.insert(port.clone(), frozen);
                InputBinding::Source {
                    source: PortSource {
                        step: INPUT.into(),
                        port: port.clone(),
                        pointer: String::new(),
                    },
                }
            }
            None => InputBinding::Constant { value: frozen },
        };
    }
    let single = WorkflowDefinition {
        orchestrator_role_ref: None,
        operation_evidence: BTreeMap::new(),
        rework_policies: BTreeMap::new(),
        review_policies: BTreeMap::new(),
        action_requirements: BTreeMap::new(),
        stages: document
            .stages
            .iter()
            .filter(|stage| stage.key == step.stage)
            .cloned()
            .collect(),
        steps: vec![only],
        inputs: ports,
        outputs: BTreeMap::new(),
        completion: Default::default(),
        scheduling: Default::default(),
        schema_version: document.schema_version,
    };
    (single, case)
}

impl Engine {
    /// `id` is a finding or a step execution. The other cases come from other executions.
    pub(super) fn replay_view(&self, project: &str, id: &str) -> Result<Value> {
        let no = |reason: &str| Ok(json!({"replayable":false,"reason":reason}));
        let Some(step) = self.replayed_step(project, id)? else {
            return no("没有找到这个问题所在的步骤记录");
        };
        let run = WorkflowHeaderFacts::read(self, &step.workflow_instance_id)?;
        require(run.instance.project_id == project, "步骤不属于当前项目")?;
        let plan = &run.instance.plan;
        let Some(definition) = plan.document.steps.iter().find(|s| s.key == step.step) else {
            return no("当时的流程修订里没有这一步");
        };
        if let Some(reason) = obstacle(definition, &step.inputs) {
            return no(reason);
        }
        // What a tool answered then is not part of the frozen inputs.
        if let Some(session) = &step.session_id {
            let used: Vec<String> = self
                .store
                .session_tool_use(session)?
                .into_iter()
                .map(|(tool, _, _)| tool)
                .collect();
            if !used.is_empty() {
                return no(&format!(
                    "这一步当时用过工具（{}），冻结输入不足以还原工具的结果",
                    used.join("、")
                ));
            }
        }
        let (document, inputs) = alone(&plan.document, definition, &step.inputs);
        Ok(json!({"replayable":true,"execution_id":step.id,
            "workflow_ref":plan.workflow_revision_id,"step":step.step,
            "agent_ref":step.agent_revision_id,"passed":step.status == StepExecutionStatus::Completed,
            "document":document,"case":{"key":"original","inputs":inputs},
            "still_needed":STILL_NEEDED}))
    }

    fn replayed_step(&self, project: &str, id: &str) -> Result<Option<StepExecution>> {
        let mut candidates = vec![id.to_owned()];
        if id.starts_with(&format!("{}:", observer::FINDING)) {
            let row = restored(self, &one(self.store.as_ref(), "governance", id)?)?;
            require(
                row.r#type == observer::FINDING && row.scope == Scope::project(project),
                "发现的问题不属于当前项目",
            )?;
            candidates.clear();
            let mut next = row.data["latest"].as_str().map(str::to_owned);
            while let Some(key) = next.take().filter(|_| candidates.is_empty()) {
                let signal = restored(self, &one(self.store.as_ref(), "governance", &key)?)?;
                next = signal.data["previous"].as_str().map(str::to_owned);
                if let Ok(source) = ResourceKey::deserialize(&signal.data["source"]) {
                    candidates = self.work_of(&source)?;
                }
            }
        }
        for id in candidates {
            if let Some(value) = self.executed_step(&id)? {
                return serde_json::from_value(value)
                    .map(Some)
                    .map_err(|e| err("storage", e.to_string()));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_trial_requires_whole_inputs_and_explicit_read_only_permissions() {
        let doc = document();
        let mut step = doc.steps[1].clone();
        step.harness_permission_ref = Some(READ_HARNESS.into());
        step.sandbox_permission_ref = Some(READ_SANDBOX.into());
        assert!(
            isolated(&doc, &step).is_none(),
            "pointer has no independent contract"
        );
        step.inputs.remove("title");
        let trial = isolated(&doc, &step).unwrap();
        assert_eq!(trial.inputs["plan"].delivery_ref, "plan:2");
        assert_eq!(trial.steps[0].task_instructions, step.task_instructions);
        assert!(trial.steps[0].dependencies.is_empty());
        step.access.workspace_input = Some("plan".into());
        assert!(isolated(&doc, &step).is_none());
        step.access = Default::default();
        step.sandbox_permission_ref = None;
        assert!(isolated(&doc, &step).is_none());
    }

    fn document() -> WorkflowDefinition {
        serde_json::from_value(json!({"schema_version":6,
            "stages":[{"key":"a","name":"A"},{"key":"b","name":"B"}],
            "inputs":{"request":{"delivery_ref":"request:1"}},
            "steps":[
              {"key":"plan","name":"Plan","stage":"a","executor":{"type":"agent","role_ref":"r:1"},
               "outputs":{"plan":{"delivery_ref":"plan:2"}}},
              {"key":"review","name":"Review","stage":"b","dependencies":["plan"],
               "task_instructions":"核对","executor":{"type":"agent","role_ref":"r:1"},
               "inputs":{
                 "plan":{"type":"source","source":{"step":"plan","port":"plan"}},
                 "title":{"type":"source","source":{"step":"$input","port":"request","pointer":"/title"}}},
               "outputs":{"report":{"delivery_ref":"report:1"}}}]}))
        .unwrap()
    }

    #[test]
    fn a_step_keeps_its_task_and_its_frozen_inputs_and_loses_the_rest_of_the_run() {
        let document = document();
        let inputs = BTreeMap::from([
            ("plan".to_owned(), json!({"items":[1]})),
            ("title".to_owned(), json!("标题")),
        ]);
        let step = &document.steps[1];
        assert_eq!(obstacle(step, &inputs), None);
        let (single, case) = alone(&document, step, &inputs);
        assert_eq!(single.steps.len(), 1);
        let only = &single.steps[0];
        assert_eq!(only.task_instructions.as_deref(), Some("核对"));
        assert!(only.dependencies.is_empty());
        assert_eq!(only.harness_permission_ref.as_deref(), Some(READ_HARNESS));
        assert_eq!(single.inputs["plan"].delivery_ref, "plan:2");
        assert_eq!(case["plan"], json!({"items":[1]}));
        assert!(!case.contains_key("title"));
        assert_eq!(
            only.inputs["title"],
            InputBinding::Constant {
                value: json!("标题")
            }
        );
        assert_eq!(single.stages.len(), 1);
    }

    #[test]
    fn a_step_that_needs_more_than_its_inputs_says_why() {
        let inputs = BTreeMap::from([("plan".into(), json!(1)), ("title".into(), json!(1))]);
        let base = document().steps.remove(1);
        let mut writes = base.clone();
        writes.access.writable_paths = vec!["src".into()];
        assert!(obstacle(&writes, &inputs).unwrap().contains("工作区"));
        let mut tool = base.clone();
        tool.executor = StepExecutor::Control;
        assert!(obstacle(&tool, &inputs).unwrap().contains("复跑"));
        assert!(
            obstacle(&base, &BTreeMap::new())
                .unwrap()
                .contains("冻结输入")
        );
    }
}
