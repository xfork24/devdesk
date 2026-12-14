//! A planner proposes a graph. Only the trusted compiler supplies executors and authority.
use crate::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentPlanProposal {
    pub reason: String,
    pub nodes: Vec<ProposedNode>,
    #[serde(default)]
    pub result: Option<String>,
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
            self.result.is_none() && keys.len() == base.steps.len(),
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
            self.result.is_none() && keys.len() == base.stages.len(),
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
                item.role_ref.is_none() && required.iter().all(|k| item.dependencies.contains(k)),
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
        let keys = self.checked(8)?;
        let result = self
            .result
            .as_deref()
            .filter(|key| keys.contains(key))
            .ok_or_else(|| err("invalid_workflow", "必须选择明确的最终交付节点"))?;
        let mut steps = Vec::new();
        for node in &self.nodes {
            let role = node
                .role_ref
                .as_ref()
                .filter(|r| roles.contains_key(*r))
                .ok_or_else(|| err("permission_denied", "执行角色不在冻结授权中"))?;
            let inputs = node
                .dependencies
                .iter()
                .map(|d| {
                    (
                        d.clone(),
                        json!({
                            "type":"source","source":{"step":d,"port":"result"}
                        }),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            steps.push(json!({"stage":"delivery","key":node.key,"name":node.key,
                "executor":{"type":"agent","role_ref":role},"task_instructions":node.task,
                "dependencies":node.dependencies,"inputs":inputs,
                "outputs":{"result":{"delivery_ref":delivery}}}));
        }
        let workflow: WorkflowDefinition = serde_json::from_value(json!({
            "schema_version":6,"orchestrator_role_ref":planner,
            "stages":[{"key":"delivery","name":"目标交付"}],"steps":steps,
            "outputs":{"result":{"step":result,"port":"result"}}
        }))
        .map_err(|e| err("invalid_workflow", e.to_string()))?;
        workflow.validate()?;
        let terminal = workflow
            .steps
            .iter()
            .find(|s| s.key == result)
            .expect("validated result key");
        require(
            workflow.ancestors(terminal).len() + 1 == keys.len(),
            "存在与最终交付无关的节点",
        )?;
        Ok(workflow)
    }
}
