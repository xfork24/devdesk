//! A planner proposes a graph. Only the trusted compiler supplies executors and authority.
use crate::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub const DYNAMIC_COMPOSE_MAX_NODES: usize = 24;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ComposeContract {
    #[serde(default)]
    pub inputs: BTreeMap<String, PortDefinition>,
    #[serde(default)]
    pub required_outputs: BTreeMap<String, Id>,
    #[serde(default)]
    pub allowed_tools: BTreeSet<Id>,
    #[serde(default)]
    pub allowed_workflows: BTreeSet<Id>,
    #[serde(default)]
    pub allowed_harness_permissions: BTreeSet<Id>,
    #[serde(default)]
    pub allowed_sandbox_permissions: BTreeSet<Id>,
    #[serde(default)]
    pub default_harness_permission: Option<Id>,
    #[serde(default)]
    pub default_sandbox_permission: Option<Id>,
    #[serde(default)]
    pub tool_default_deliveries: BTreeMap<Id, Id>,
    #[serde(default)]
    pub workflow_default_deliveries: BTreeMap<Id, Id>,
    #[serde(default)]
    pub default_tool_delivery: Option<Id>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentPlanProposal {
    pub reason: String,
    pub nodes: Vec<ProposedNode>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedNode {
    pub key: String,
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub role_ref: Option<Id>,
    #[serde(default)]
    pub tool_ref: Option<Id>,
    #[serde(default)]
    pub workflow_ref: Option<Id>,
    #[serde(default)]
    pub inputs: BTreeMap<String, Value>,
    #[serde(default)]
    pub delivery_ref: Option<Id>,
    #[serde(default)]
    pub confirmation: Option<String>,
    #[serde(default)]
    pub harness_permission_ref: Option<Id>,
    #[serde(default)]
    pub sandbox_permission_ref: Option<Id>,
    #[serde(default)]
    pub required_skill_refs: Vec<Id>,
    #[serde(default)]
    pub workspace_input: Option<String>,
}

impl AgentPlanProposal {
    fn checked(&self, limit: usize) -> Result<BTreeSet<&str>> {
        require(
            !self.reason.trim().is_empty() && self.reason.len() <= 2048,
            "计划需要简短的规划依据",
        )?;
        require(
            !self.nodes.is_empty() && self.nodes.len() <= limit,
            "计划节点数超出授权预算",
        )?;
        let keys = self
            .nodes
            .iter()
            .map(|n| n.key.as_str())
            .collect::<BTreeSet<_>>();
        require(keys.len() == self.nodes.len(), "计划节点重复")?;
        for node in &self.nodes {
            let deps = node.dependencies.iter().collect::<BTreeSet<_>>();
            require(
                deps.len() == node.dependencies.len()
                    && deps.len() <= limit
                    && deps.iter().all(|k| keys.contains(k.as_str())),
                "计划依赖重复或不存在",
            )?;
            if let Some(task) = &node.task {
                require(
                    !task.trim().is_empty() && task.len() <= 4096,
                    "计划任务为空或超过预算",
                )?;
            }
        }
        Ok(keys)
    }

    /// An installed Standard is an obligation set. A proposal can add ordering and
    /// task context but cannot substitute nodes, change guards or remove edges.
    pub fn refine(&self, mut base: WorkflowDefinition) -> Result<WorkflowDefinition> {
        if base.has_phases() {
            return self.refine_phases(base);
        }
        let keys = self.checked(base.steps.len())?;
        require(
            self.result.is_none() && self.outputs.is_empty() && keys.len() == base.steps.len(),
            "必须完整覆盖原流程的交付、审核与签署",
        )?;
        let mut has_agent = false;
        let mut elaborated = false;
        for step in &mut base.steps {
            has_agent |= matches!(step.executor, StepExecutor::Agent { .. });
            let node = self
                .nodes
                .iter()
                .find(|n| n.key == step.key)
                .ok_or_else(|| err("invalid_workflow", format!("遗漏必需步骤 {}", step.key)))?;
            require(
                node.role_ref.is_none()
                    && node.tool_ref.is_none()
                    && node.workflow_ref.is_none()
                    && node.workspace_input.is_none()
                    && step
                        .dependencies
                        .iter()
                        .all(|d| node.dependencies.contains(d)),
                format!("不可替换执行角色或撤销依赖 {}", step.key),
            )?;
            step.dependencies.clone_from(&node.dependencies);
            if let Some(task) = &node.task {
                require(
                    matches!(step.executor, StepExecutor::Agent { .. }),
                    "只能补充 Agent 执行任务",
                )?;
                elaborated = true;
                let text = step
                    .task_instructions
                    .as_mut()
                    .ok_or_else(|| err("invalid_workflow", "只能补充 Agent 执行任务"))?;
                text.push_str("\n\n本次目标补充\n");
                text.push_str(task);
            }
        }
        require(
            !has_agent || elaborated,
            "请为本次目标细化至少一个 Agent 任务",
        )?;
        base.validate()?;
        Ok(base)
    }

    fn refine_phases(&self, mut base: WorkflowDefinition) -> Result<WorkflowDefinition> {
        base.validate()?;
        let keys = self.checked(base.stages.len())?;
        require(
            self.result.is_none() && self.outputs.is_empty() && keys.len() == base.stages.len(),
            "必须覆盖所有阶段和验收",
        )?;
        let mut elaborated = false;
        let mut has_agent = false;
        for stage in &base.stages {
            let contract = stage
                .dispatch
                .as_ref()
                .ok_or_else(|| err("invalid_workflow", "阶段合同缺失"))?;
            let item = self
                .nodes
                .iter()
                .find(|n| n.key == stage.key)
                .ok_or_else(|| err("invalid_workflow", format!("遗漏阶段 {}", stage.key)))?;
            let required = base.phase_dependencies(&stage.key);
            require(
                item.role_ref.is_none()
                    && item.tool_ref.is_none()
                    && item.workflow_ref.is_none()
                    && item.workspace_input.is_none()
                    && required.iter().all(|k| item.dependencies.contains(k)),
                "不能替换阶段主责或移除前置条件",
            )?;
            // Extra ordering edges bind the entire predecessor phase. Keep
            // every original operation, provenance link and review untouched.
            let extra: Vec<_> = base
                .steps
                .iter()
                .filter(|s| !required.contains(&s.stage) && item.dependencies.contains(&s.stage))
                .map(|s| s.key.clone())
                .collect();
            for operation in base.steps.iter_mut().filter(|s| s.stage == stage.key) {
                operation.dependencies.extend(extra.clone());
                if operation.key != contract.primary {
                    continue;
                }
                let agent = matches!(operation.executor, StepExecutor::Agent { .. });
                has_agent |= agent;
                if let Some(task) = &item.task {
                    require(agent, "只有主责 Agent 能接受阶段任务补充")?;
                    let prompt = operation
                        .task_instructions
                        .as_mut()
                        .ok_or_else(|| err("invalid_workflow", "阶段缺少主责任务"))?;
                    prompt.push_str("\n\n本次阶段任务补充\n");
                    prompt.push_str(task);
                    elaborated = true;
                }
            }
        }
        require(!has_agent || elaborated, "请为本次目标细化至少一个主责阶段")?;
        base.validate()?;
        Ok(base)
    }

    /// A project without a workflow may request a bounded graph of text deliveries.
    /// Every node must contribute to the final output. No arbitrary tools or paths.
    pub fn compose(
        &self,
        planner: &str,
        roles: &BTreeMap<Id, Id>,
        delivery: &str,
    ) -> Result<WorkflowDefinition> {
        self.compose_with_contract(planner, roles, delivery, &ComposeContract::default())
    }

    /// Dynamically composes a workflow graph constrained by the authorized role,
    /// tool, child-workflow, and permission whitelists plus domain I/O contracts.
    pub fn compose_with_contract(
        &self,
        planner: &str,
        roles: &BTreeMap<Id, Id>,
        default_delivery: &str,
        contract: &ComposeContract,
    ) -> Result<WorkflowDefinition> {
        let keys = self.checked(DYNAMIC_COMPOSE_MAX_NODES)?;
        let mut output_bindings = self.outputs.clone();
        if let Some(result_key) = &self.result {
            if let Some(existing) = output_bindings.get("result") {
                require(existing == result_key, "result 与 outputs.result 冲突")?;
            } else {
                output_bindings.insert("result".into(), result_key.clone());
            }
        }
        if contract.required_outputs.is_empty() {
            require(
                output_bindings
                    .get("result")
                    .is_some_and(|key| keys.contains(key.as_str())),
                "必须选择明确的最终交付节点",
            )?;
        } else {
            for port in contract.required_outputs.keys() {
                require(
                    output_bindings
                        .get(port)
                        .is_some_and(|key| keys.contains(key.as_str())),
                    format!("缺少领域输出端口 {port} 对应的交付节点"),
                )?;
            }
            for (port, key) in &output_bindings {
                require(
                    keys.contains(key.as_str()),
                    format!("输出端口 {port} 指向不存在的节点 {key}"),
                )?;
            }
        }

        // Map node key -> required delivery_ref if bound to a required domain output port.
        let mut node_required_delivery: BTreeMap<&str, &str> = BTreeMap::new();
        for (port, expected_delivery) in &contract.required_outputs {
            let target_key = output_bindings[port].as_str();
            if let Some(prev) = node_required_delivery.get(target_key) {
                require(
                    *prev == expected_delivery.as_str(),
                    format!("同一节点 {target_key} 不能绑定不兼容的输出交付类型"),
                )?;
            } else {
                node_required_delivery.insert(target_key, expected_delivery.as_str());
            }
        }

        let mut steps = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            require(
                !(node.tool_ref.is_some() && node.workflow_ref.is_some()),
                format!("节点 {} 不能同时指定 tool_ref 和 workflow_ref", node.key),
            )?;
            let confirmation = match node.confirmation.as_deref() {
                None | Some("automatic") => "automatic",
                Some("human") => "human",
                Some(_) => {
                    return Err(err(
                        "invalid_workflow",
                        format!("节点 {} 的 confirmation 仅支持 automatic 或 human", node.key),
                    ));
                }
            };
            let delivery = if let Some(required) = node_required_delivery.get(node.key.as_str()) {
                if let Some(given) = &node.delivery_ref {
                    require(
                        given == required,
                        format!(
                            "节点 {} 的交付类型 {} 与领域输出契约 {} 不匹配",
                            node.key, given, required
                        ),
                    )?;
                }
                (*required).to_owned()
            } else if let Some(given) = &node.delivery_ref {
                given.clone()
            } else if let Some(tool_ref) = &node.tool_ref {
                contract
                    .tool_default_deliveries
                    .get(tool_ref)
                    .or(contract.default_tool_delivery.as_ref())
                    .cloned()
                    .unwrap_or_else(|| default_delivery.to_owned())
            } else if let Some(workflow_ref) = &node.workflow_ref {
                contract
                    .workflow_default_deliveries
                    .get(workflow_ref)
                    .cloned()
                    .unwrap_or_else(|| default_delivery.to_owned())
            } else {
                default_delivery.to_owned()
            };

            let mut step_inputs: BTreeMap<String, Value> = node.inputs.clone();
            if node.tool_ref.is_none() {
                for dep in &node.dependencies {
                    step_inputs.entry(dep.clone()).or_insert_with(|| {
                        json!({"type": "source", "source": {"step": dep, "port": "result"}})
                    });
                }
                if node.dependencies.is_empty() {
                    for input_name in contract.inputs.keys() {
                        step_inputs.entry(input_name.clone()).or_insert_with(|| {
                            json!({"type": "source", "source": {"step": "$input", "port": input_name}})
                        });
                    }
                }
            }

            if let Some(tool_ref) = &node.tool_ref {
                require(
                    node.workspace_input.is_none(),
                    format!("工具节点 {} 不支持 workspace_input", node.key),
                )?;
                require(
                    contract.allowed_tools.contains(tool_ref),
                    format!("工具 {tool_ref} 不在项目授权白名单中"),
                )?;
                let mut step = json!({
                    "stage": "delivery",
                    "key": node.key,
                    "name": node.key,
                    "executor": {
                        "type": "tool",
                        "tool_ref": tool_ref,
                        "arguments": step_inputs,
                    },
                    "dependencies": node.dependencies,
                    "confirmation": confirmation,
                    "outputs": {"result": {"delivery_ref": delivery}},
                });
                if let Some(role) = &node.role_ref {
                    require(roles.contains_key(role), "工具节点责任角色不在冻结授权中")?;
                    step["responsible_role_ref"] = json!(role);
                }
                steps.push(step);
            } else if let Some(workflow_ref) = &node.workflow_ref {
                require(
                    node.workspace_input.is_none(),
                    format!("子工作流节点 {} 不支持 workspace_input", node.key),
                )?;
                require(
                    contract.allowed_workflows.contains(workflow_ref),
                    format!("子工作流 {workflow_ref} 不在项目授权白名单中"),
                )?;
                steps.push(json!({
                    "stage": "delivery",
                    "key": node.key,
                    "name": node.key,
                    "executor": {
                        "type": "workflow",
                        "workflow_ref": workflow_ref,
                    },
                    "dependencies": node.dependencies,
                    "inputs": step_inputs,
                    "confirmation": confirmation,
                    "outputs": {"result": {"delivery_ref": delivery}},
                }));
            } else {
                let role = node
                    .role_ref
                    .as_ref()
                    .filter(|r| roles.contains_key(*r))
                    .ok_or_else(|| err("permission_denied", "执行角色不在冻结授权中"))?;
                let harness_perm = match &node.harness_permission_ref {
                    Some(perm) => {
                        require(
                            contract.allowed_harness_permissions.contains(perm),
                            format!("Harness 权限 {perm} 不在项目白名单中"),
                        )?;
                        Some(perm.clone())
                    }
                    None => contract.default_harness_permission.clone(),
                };
                let sandbox_perm = match &node.sandbox_permission_ref {
                    Some(perm) => {
                        require(
                            contract.allowed_sandbox_permissions.contains(perm),
                            format!("Sandbox 权限 {perm} 不在项目白名单中"),
                        )?;
                        Some(perm.clone())
                    }
                    None => contract.default_sandbox_permission.clone(),
                };
                let mut step = json!({
                    "stage": "delivery",
                    "key": node.key,
                    "name": node.key,
                    "executor": {"type": "agent", "role_ref": role},
                    "task_instructions": node.task,
                    "dependencies": node.dependencies,
                    "inputs": step_inputs,
                    "confirmation": confirmation,
                    "required_skill_refs": node.required_skill_refs,
                    "outputs": {"result": {"delivery_ref": delivery}},
                });
                if let Some(perm) = harness_perm {
                    step["harness_permission_ref"] = json!(perm);
                }
                if let Some(perm) = sandbox_perm {
                    step["sandbox_permission_ref"] = json!(perm);
                }
                if let Some(workspace_input) = &node.workspace_input {
                    require(
                        step_inputs.contains_key(workspace_input),
                        format!(
                            "节点 {} 的 workspace_input `{workspace_input}` 必须是已声明的输入端口或依赖节点名",
                            node.key
                        ),
                    )?;
                    step["access"] = json!({"workspace_input": workspace_input});
                }
                steps.push(step);
            }
        }

        let workflow_outputs: BTreeMap<String, Value> = output_bindings
            .iter()
            .map(|(port, step)| (port.clone(), json!({"step": step, "port": "result"})))
            .collect();
        let workflow: WorkflowDefinition = serde_json::from_value(json!({
            "schema_version": 6,
            "orchestrator_role_ref": planner,
            "inputs": contract.inputs,
            "stages": [{"key": "delivery", "name": "目标交付"}],
            "steps": steps,
            "outputs": workflow_outputs,
        }))
        .map_err(|e| err("invalid_workflow", e.to_string()))?;
        workflow.validate()?;

        let mut reachable = BTreeSet::new();
        for target_key in output_bindings.values() {
            let terminal = workflow
                .steps
                .iter()
                .find(|s| s.key == *target_key)
                .expect("validated output key");
            reachable.insert(terminal.key.as_str());
            reachable.extend(workflow.ancestors(terminal));
        }
        require(reachable.len() == keys.len(), "存在与最终交付无关的节点")?;
        Ok(workflow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles() -> BTreeMap<Id, Id> {
        BTreeMap::from([
            ("role-dev:1".into(), "agent-dev:1".into()),
            ("role-qa:1".into(), "agent-qa:1".into()),
        ])
    }

    fn domain_contract() -> ComposeContract {
        let mut inputs = BTreeMap::new();
        inputs.insert(
            "feature".into(),
            PortDefinition {
                delivery_ref: "software-development.delivery-feature-request:2".into(),
                required: true,
                content_checks: false,
                provided_by: None,
            },
        );
        ComposeContract {
            inputs,
            required_outputs: BTreeMap::from([(
                "result".into(),
                "software-development.delivery-merge-sync:2".into(),
            )]),
            allowed_tools: BTreeSet::from([
                "engineering-tool-delivery-merge:2".into(),
                "engineering-tool-repository-prepare:1".into(),
            ]),
            allowed_workflows: BTreeSet::from(["workflow-task-development:18".into()]),
            allowed_harness_permissions: BTreeSet::from([
                "perm-harness-read:1".into(),
                "perm-harness-write:1".into(),
            ]),
            allowed_sandbox_permissions: BTreeSet::from([
                "perm-sandbox-read:1".into(),
                "perm-sandbox-write:1".into(),
            ]),
            default_harness_permission: Some("perm-harness-write:1".into()),
            default_sandbox_permission: Some("perm-sandbox-write:1".into()),
            tool_default_deliveries: BTreeMap::from([(
                "engineering-tool-delivery-merge:2".into(),
                "software-development.delivery-merge-sync:2".into(),
            )]),
            workflow_default_deliveries: BTreeMap::from([(
                "workflow-task-development:18".into(),
                "software-development.delivery-task-result:1".into(),
            )]),
            default_tool_delivery: Some("runtime-tool-delivery-test:1".into()),
        }
    }

    #[test]
    fn compose_with_contract_assigns_executor_compatible_default_deliveries() {
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "混合工具、子流程与 Agent 节点",
            "nodes": [
                {
                    "key": "prepare_repo",
                    "dependencies": [],
                    "tool_ref": "engineering-tool-repository-prepare:1"
                },
                {
                    "key": "subflow",
                    "dependencies": ["prepare_repo"],
                    "workflow_ref": "workflow-task-development:18"
                },
                {
                    "key": "review",
                    "dependencies": ["subflow"],
                    "role_ref": "role-dev:1",
                    "task": "整理交付结果"
                },
                {
                    "key": "merge",
                    "dependencies": ["review"],
                    "tool_ref": "engineering-tool-delivery-merge:2",
                    "role_ref": "role-dev:1"
                }
            ],
            "result": "merge"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap();
        assert_eq!(
            workflow.steps[0].outputs["result"].delivery_ref,
            "runtime-tool-delivery-test:1"
        );
        assert_eq!(
            workflow.steps[1].outputs["result"].delivery_ref,
            "software-development.delivery-task-result:1"
        );
        assert_eq!(
            workflow.steps[2].outputs["result"].delivery_ref,
            "builtin-devdesk-delivery-text:1"
        );
        assert_eq!(
            workflow.steps[3].outputs["result"].delivery_ref,
            "software-development.delivery-merge-sync:2"
        );
    }

    #[test]
    fn compose_with_contract_supports_mixed_nodes_and_domain_io() {
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态编排实现与合入",
            "nodes": [
                {
                    "key": "implement",
                    "dependencies": [],
                    "role_ref": "role-dev:1",
                    "task": "实现需求并验证",
                    "harness_permission_ref": "perm-harness-write:1",
                    "sandbox_permission_ref": "perm-sandbox-write:1"
                },
                {
                    "key": "merge",
                    "dependencies": ["implement"],
                    "tool_ref": "engineering-tool-delivery-merge:2",
                    "role_ref": "role-dev:1",
                    "inputs": {
                        "publication": {"type": "source", "source": {"step": "implement", "port": "result"}}
                    }
                }
            ],
            "result": "merge"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap();
        assert!(workflow.inputs.contains_key("feature"));
        assert_eq!(workflow.steps.len(), 2);
        assert!(workflow.steps[0].inputs.contains_key("feature"));
        assert_eq!(
            workflow.steps[0].harness_permission_ref.as_deref(),
            Some("perm-harness-write:1")
        );
        assert_eq!(
            workflow.steps[1].outputs["result"].delivery_ref,
            "software-development.delivery-merge-sync:2"
        );
    }

    #[test]
    fn compose_with_contract_rejects_unwhitelisted_tool_and_permission() {
        let bad_tool: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "尝试使用未授权工具",
            "nodes": [
                {"key": "bad", "dependencies": [], "tool_ref": "evil-tool:1"}
            ],
            "result": "bad"
        }))
        .unwrap();
        let err = bad_tool
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap_err();
        assert!(err.message.contains("白名单"));

        let bad_perm: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "尝试越权",
            "nodes": [
                {
                    "key": "step1",
                    "dependencies": [],
                    "role_ref": "role-dev:1",
                    "task": "write",
                    "harness_permission_ref": "perm-root:1"
                }
            ],
            "result": "step1"
        }))
        .unwrap();
        let err = bad_perm
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap_err();
        assert!(err.message.contains("白名单"));
    }

    #[test]
    fn compose_with_contract_rejects_mismatched_domain_output() {
        let missing_output: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "缺少领域输出绑定",
            "nodes": [
                {"key": "step1", "dependencies": [], "role_ref": "role-dev:1", "task": "do work"}
            ]
        }))
        .unwrap();
        let err = missing_output
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap_err();
        assert!(err.message.contains("领域输出端口"));
    }

    #[test]
    fn compose_with_contract_wires_workspace_input_for_agent_steps() {
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "共享仓库工作区并交由下游验证",
            "nodes": [
                {
                    "key": "ws",
                    "dependencies": [],
                    "tool_ref": "engineering-tool-repository-prepare:1"
                },
                {
                    "key": "implement",
                    "dependencies": ["ws"],
                    "role_ref": "role-dev:1",
                    "task": "在工作区实现代码",
                    "workspace_input": "ws",
                    "harness_permission_ref": "perm-harness-write:1",
                    "sandbox_permission_ref": "perm-sandbox-write:1"
                },
                {
                    "key": "verify",
                    "dependencies": ["ws", "implement"],
                    "role_ref": "role-qa:1",
                    "task": "只读检查工作区代码",
                    "inputs": {
                        "workspace": {"type": "source", "source": {"step": "ws", "port": "result"}}
                    },
                    "workspace_input": "workspace",
                    "harness_permission_ref": "perm-harness-read:1",
                    "sandbox_permission_ref": "perm-sandbox-read:1"
                },
                {
                    "key": "merge",
                    "dependencies": ["verify"],
                    "tool_ref": "engineering-tool-delivery-merge:2",
                    "role_ref": "role-dev:1"
                }
            ],
            "result": "merge"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap();
        assert_eq!(
            workflow.steps[1].access.workspace_input.as_deref(),
            Some("ws")
        );
        assert_eq!(
            workflow.steps[2].access.workspace_input.as_deref(),
            Some("workspace")
        );

        let bad_ws: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "引用不存在的工作区输入",
            "nodes": [
                {
                    "key": "implement",
                    "dependencies": [],
                    "role_ref": "role-dev:1",
                    "task": "写代码",
                    "workspace_input": "missing_port"
                },
                {
                    "key": "merge",
                    "dependencies": ["implement"],
                    "tool_ref": "engineering-tool-delivery-merge:2",
                    "role_ref": "role-dev:1"
                }
            ],
            "result": "merge"
        }))
        .unwrap();
        let err = bad_ws
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &domain_contract(),
            )
            .unwrap_err();
        assert!(err.message.contains("workspace_input"));
    }
}
