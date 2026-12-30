//! A manager can compose a delivery using the operations of the approved package.
//! A free-form node has only a result port and cannot represent all tool mappings,
//! bound child collections or the evidence required by a package's publication gate.
use super::*;

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum SubmittedPlan {
    Free(AgentPlanProposal),
    Delivery(DeliveryPlan),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeliveryPlan {
    from_delivery: bool,
    reason: String,
    nodes: Vec<Operation>,
    result: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    key: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    task: Option<String>,
}

impl SubmittedPlan {
    pub(super) fn parse(value: &Value) -> Result<Self> {
        if value.get("from_delivery").is_some() {
            serde_json::from_value(value.clone())
                .map(Self::Delivery)
                .map_err(|error| err(
                        "invalid_workflow",
                        format!(
                            "交付计划格式不对：{error}。按交付包规划时 inputs.plan 须为 {{from_delivery: true, reason, nodes: [{{key, task?, dependencies?}}], result}}"
                        ),
                    ))
        } else {
            AgentPlanProposal::parse(value).map(Self::Free)
        }
    }
}

impl DeliveryPlan {
    pub(super) fn compose(
        &self,
        base: &WorkflowDefinition,
        contract: &ComposeContract,
        roles: &BTreeMap<Id, Id>,
    ) -> Result<WorkflowDefinition> {
        require(
            self.from_delivery && !self.reason.trim().is_empty(),
            "请明确选择交付操作并说明规划依据",
        )?;
        let mut problems = Problems::default();
        let producer = base.outputs.get("result").map(|out| out.step.as_str());
        problems.check(require(
            producer == Some(self.result.as_str()),
            format!(
                "交付计划必须使用授权的 result 节点 {}，实际为 {}",
                producer.unwrap_or_default(),
                self.result
            ),
        ));
        let mut nodes = BTreeMap::new();
        for node in &self.nodes {
            problems.check(require(
                nodes.insert(node.key.as_str(), node).is_none(),
                format!("交付节点重复：{}", node.key),
            ));
        }
        // Every operation of the package has to be listed: name all that are not.
        for step in &base.steps {
            if !nodes.contains_key(step.key.as_str()) {
                problems.add(err(
                    "invalid_workflow",
                    format!("交付计划缺少节点 {}", step.key),
                ));
            }
        }
        problems.settle()?;
        let mut document = base.clone();
        let mut tailored = false;
        for step in &mut document.steps {
            let node = nodes
                .remove(step.key.as_str())
                .ok_or_else(|| err("invalid_workflow", format!("交付计划缺少节点 {}", step.key)))?;
            let allowed = match &step.executor {
                StepExecutor::Agent { role_ref } => {
                    role_ref.as_ref().is_some_and(|r| roles.contains_key(r))
                }
                StepExecutor::Tool { tool_ref, .. } => contract.allowed_tools.contains(tool_ref),
                StepExecutor::Workflow { workflow_ref, .. } => {
                    contract.allowed_workflows.contains(workflow_ref)
                }
                StepExecutor::Control => true,
            };
            require(allowed, format!("交付节点 {} 不在冻结授权中", step.key))?;
            if let Some(task) = &node.task {
                require(
                    matches!(step.executor, StepExecutor::Agent { .. }) && !task.trim().is_empty(),
                    format!("只有 Agent 节点可追加非空任务：{}", step.key),
                )?;
                let instructions = step.task_instructions.get_or_insert_with(String::new);
                instructions.push_str("\n\n");
                instructions.push_str(task);
                tailored = true;
            }
            for dep in &node.dependencies {
                if !step.dependencies.contains(dep) {
                    step.dependencies.push(dep.clone());
                }
            }
            step.node_id.clear();
        }
        for stage in &mut document.stages {
            stage.node_id.clear();
        }
        require(
            nodes.is_empty(),
            format!("未授权的交付节点：{:?}", nodes.keys()),
        )?;
        require(tailored, "请为 Agent 节点规划本次目标的具体任务")?;
        document.validate()?;
        Ok(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_plans_tasks_without_losing_tool_ports_or_gates() {
        let base: WorkflowDefinition = serde_json::from_value(json!({
            "schema_version":6, "orchestrator_role_ref":"lead:1",
            "stages":[{"key":"s","name":"S"}],
            "steps":[
                {"key":"author","stage":"s","name":"Author","executor":{"type":"agent","role_ref":"author:1"},
                 "task_instructions":"Preserve the contract","outputs":{"result":{"delivery_ref":"text:1"}}},
                {"key":"checkpoint","stage":"s","name":"Snapshot","dependencies":["author"],
                 "executor":{"type":"tool","tool_ref":"checkpoint:1","output_mapping":{"result":"","diff":"/changes/diff"}},
                 "confirmation":"human","outputs":{"result":{"delivery_ref":"snapshot:1"},"diff":{"delivery_ref":"diff:1"}}}
            ],
            "outputs":{"result":{"step":"checkpoint","port":"result"}}
        })).unwrap();
        let graph = json!({"from_delivery":true,"reason":"Verify delivery","nodes":[
            {"key":"author","task":"Cover the detailed catalog"},{"key":"checkpoint"}],"result":"checkpoint"});
        let contract = ComposeContract {
            allowed_tools: BTreeSet::from(["checkpoint:1".into()]),
            ..Default::default()
        };
        let roles = BTreeMap::from([("author:1".into(), "agent:1".into())]);
        let compile = |value: &Value| -> Result<WorkflowDefinition> {
            let SubmittedPlan::Delivery(plan) = SubmittedPlan::parse(value)? else {
                panic!()
            };
            plan.compose(&base, &contract, &roles)
        };
        let compiled = compile(&graph).unwrap();
        validate_delivery_plan(&base, &compiled).unwrap();
        assert_eq!(compiled.steps[1], base.steps[1]);
        assert_eq!(
            compiled.steps[0].task_instructions.as_deref(),
            Some("Preserve the contract\n\nCover the detailed catalog")
        );
        for edit in 0..7 {
            let mut changed = graph.clone();
            match edit {
                0 => changed["nodes"][1]["confirmation"] = json!("automatic"),
                1 => changed["nodes"][1]["tool_ref"] = json!("other:1"),
                2 => changed["nodes"][1]["key"] = json!("author"),
                3 => changed["nodes"][0]["dependencies"] = json!(["checkpoint"]),
                4 => changed["result"] = json!("author"),
                5 => changed["nodes"][0]["task"] = json!(""),
                _ => {
                    changed["nodes"].as_array_mut().unwrap().pop();
                }
            };
            assert!(compile(&changed).is_err(), "edit {edit}");
        }
    }
}
