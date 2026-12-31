//! A planner proposes a graph. Only the trusted compiler supplies executors and authority.
use crate::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[path = "workspace_mounts.rs"]
mod workspace_mounts;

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
    /// Platform semantics (tags, budget, specs) of the selected base workflow, keyed by the
    /// delivery type its step produces. A planner node producing the same delivery inherits
    /// them: the planner cannot author tags, budgets or review policies, the compiler does.
    #[serde(default)]
    pub step_profiles: BTreeMap<Id, StepProfile>,
    /// Base step key -> delivery type it produces; used to remap policies onto composed keys.
    #[serde(default)]
    pub base_step_deliveries: BTreeMap<String, Id>,
    #[serde(default)]
    pub review_policies: BTreeMap<String, ReviewPolicy>,
    #[serde(default)]
    pub rework_policies: BTreeMap<String, ReworkPolicy>,
    /// Budget for Agent nodes that match no base step (or an ambiguous one): at least as large
    /// as the biggest Agent budget the base workflow grants, so a free-form step is not cut off
    /// by the 300 second default that only suits tool calls.
    #[serde(default)]
    pub default_agent_budget: Option<ExecutionBudget>,
    /// Delivery types the base workflow mounts as a step's workspace. An Agent
    /// node that receives one of them gets it mounted, see `workspace_mounts`.
    #[serde(default)]
    pub workspace_deliveries: BTreeSet<Id>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StepProfile {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub budget: Option<ExecutionBudget>,
    #[serde(default)]
    pub spec_refs: Vec<Id>,
    /// Completion guard of the base step. Its step references are remapped to composed keys;
    /// it is dropped when a referenced step is absent from the composed plan.
    #[serde(default)]
    pub completion: Option<CompletionRule>,
    /// Permissions the base workflow granted this step (for example the engineer step that
    /// issues a delegation needs write access). Used only for Agent nodes that name none.
    #[serde(default)]
    pub harness_permission_ref: Option<Id>,
    #[serde(default)]
    pub sandbox_permission_ref: Option<Id>,
    #[serde(default)]
    pub required_skill_refs: Vec<Id>,
    /// Who accepts the base step's delivery. A planner may add a person's decision to a
    /// step, but cannot take away one the base workflow demands.
    #[serde(default)]
    pub confirmation: ConfirmationPolicy,
    /// Deliveries a person decides right before this base step. A plan that carries this
    /// step carries that decision before it.
    #[serde(default)]
    pub decided_by: BTreeSet<Id>,
}

/// Whether some base step producing this shared delivery type needs a decision. A node
/// that took another key cannot be told apart from that step, so it needs one too.
fn shares_decision(contract: &ComposeContract, delivery: &str) -> bool {
    contract.step_profiles.iter().any(|(id, profile)| {
        profile.confirmation == ConfirmationPolicy::Human
            && id.split_once('#').is_some_and(|(kind, _)| kind == delivery)
    })
}

/// Every step the base workflow puts behind a person's decision is behind it here too.
fn require_decisions(workflow: &WorkflowDefinition, contract: &ComposeContract) -> Result<()> {
    let delivers = |step: &StepDefinition| {
        step.outputs
            .get("result")
            .map(|port| port.delivery_ref.clone())
    };
    let mut problems = Problems::default();
    for step in &workflow.steps {
        let Some(profile) = delivers(step).and_then(|id| contract.step_profiles.get(&id)) else {
            continue;
        };
        let earlier = workflow.ancestors(step);
        for decision in &profile.decided_by {
            problems.check(require(
                workflow.steps.iter().any(|s| {
                    earlier.contains(s.key.as_str())
                        && s.confirmation == ConfirmationPolicy::Human
                        && delivers(s).as_ref() == Some(decision)
                }),
                format!(
                    "节点 {} 之前缺少基础流程要求的决定：请加入交付 {decision} 的节点，并让 {} 依赖它",
                    step.key, step.key
                ),
            ));
        }
    }
    problems.settle()
}

/// Tags that make a base step an obligation of every plan composed from it: a
/// human decision, a delegation grant or a release hand-over. A planner may
/// reorder and regroup work, but may not drop these.
const OBLIGATION_TAGS: &[&str] = &[
    "required-decision:",
    "delegation-grant:",
    "release-handover:",
];

/// Every obligation step of the base workflow has a node producing its
/// delivery in the composed plan, or the plan is refused naming what is missing.
fn require_obligations(produced: &BTreeSet<Id>, contract: &ComposeContract) -> Result<()> {
    let mut missing: Vec<String> = Vec::new();
    for (id, profile) in &contract.step_profiles {
        let Some(tag) = profile
            .tags
            .iter()
            .find(|tag| OBLIGATION_TAGS.iter().any(|kind| tag.starts_with(kind)))
        else {
            continue;
        };
        let delivery = id.split('#').next().unwrap_or(id);
        if !produced.contains(delivery) {
            let kind = tag.split(':').next().unwrap_or(tag);
            missing.push(format!("{delivery}（{kind}）"));
        }
    }
    require(
        missing.is_empty(),
        format!(
            "计划缺少基础流程必经的步骤：{}。自行规划可以重排和合并工作，但不能去掉人工决定、委托授权和交接；请为每一项加入一个节点，delivery_ref 写该交付类型，并接到最终交付节点的上游",
            missing.join("、")
        ),
    )
}

/// Identity of a base step whose delivery type is produced by several base steps: such a step
/// can only be matched by its key, so its profile and obligations hang on this composite id.
pub fn shared_step_id(delivery: &str, key: &str) -> String {
    format!("{delivery}#{key}")
}

/// Rewrites base step keys found under the given object keys; `None` if any is unmapped.
fn remap_step_keys(
    value: &mut Value,
    fields: &[&str],
    map: &BTreeMap<String, String>,
) -> Option<()> {
    match value {
        Value::Object(object) => {
            for (key, child) in object.iter_mut() {
                if fields.contains(&key.as_str()) {
                    let target = map.get(child.as_str()?)?;
                    *child = json!(target);
                } else {
                    remap_step_keys(child, fields, map)?;
                }
            }
            Some(())
        }
        Value::Array(items) => items
            .iter_mut()
            .try_for_each(|item| remap_step_keys(item, fields, map)),
        _ => Some(()),
    }
}

pub(crate) fn remap_policy<T: Serialize + serde::de::DeserializeOwned>(
    policy: &T,
    fields: &[&str],
    map: &BTreeMap<String, String>,
) -> Option<T> {
    let mut value = serde_json::to_value(policy).ok()?;
    remap_step_keys(&mut value, fields, map)?;
    serde_json::from_value(value).ok()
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
    /// Base-workflow obligations this plan deliberately does not carry, each with a reason.
    #[serde(default)]
    pub waivers: Vec<crate::ObligationWaiver>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedNode {
    pub key: String,
    /// Nodes named in `inputs` are waited for without being repeated here.
    #[serde(default)]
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

impl ProposedNode {
    /// What the node waits for: the dependencies it states and every node its inputs read.
    /// A result cannot be read before it exists, so naming the source is enough.
    fn waits_for(&self, keys: &BTreeSet<&str>) -> Vec<String> {
        let mut waits = self.dependencies.clone();
        for source in self
            .inputs
            .values()
            .filter_map(|input| input["source"]["step"].as_str())
        {
            if keys.contains(source) && source != self.key && !waits.iter().any(|w| w == source) {
                waits.push(source.to_owned());
            }
        }
        waits
    }
}

/// Applies `check` to every node and reports all of them that fail, each by its key, so that
/// one correction is enough.
fn all_nodes<T>(
    nodes: &[ProposedNode],
    check: impl Fn(&ProposedNode) -> Result<T>,
) -> Result<Vec<T>> {
    let mut passed = Vec::with_capacity(nodes.len());
    let mut refused = Problems::default();
    for node in nodes {
        match check(node) {
            Ok(value) => passed.push(value),
            Err(mut error) => {
                if !error.message.contains(&node.key) {
                    error.message = format!("节点 {}：{}", node.key, error.message);
                }
                refused.add(error);
            }
        }
    }
    refused.settle().map(|()| passed)
}

fn allowed<'a>(names: impl Iterator<Item = &'a Id>) -> String {
    let names: Vec<&str> = names.map(String::as_str).collect();
    if names.is_empty() {
        "（没有可用的取值）".into()
    } else {
        names.join("、")
    }
}

/// What each kind of node must say, repeated whenever a plan cannot be read.
const NODE_FIELDS: &str = "每个节点必须写 key（计划内唯一）。Agent 节点写 task 和 role_ref，工具节点写 tool_ref，子流程节点写 workflow_ref。dependencies 写所依赖节点的 key，可省略";

impl AgentPlanProposal {
    /// Reads a manager's plan and names every node that is not readable, by its place and key,
    /// so that one correction is enough.
    pub fn parse(plan: &Value) -> Result<Self> {
        let unreadable = plan["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, node)| {
                let error = serde_json::from_value::<ProposedNode>(node.clone()).err()?;
                let key = node["key"].as_str().unwrap_or("未写 key");
                Some(format!("第 {} 个节点（{key}）：{error}", index + 1))
            })
            .collect::<Vec<_>>();
        let mut refused = Problems::default();
        if !unreadable.is_empty() {
            refused.add(err(
                "invalid_workflow",
                format!("计划节点格式不对。{}。{NODE_FIELDS}", unreadable.join("；")),
            ));
        }
        // Read without its nodes, the plan still shows what is wrong around them.
        let mut outline = plan.clone();
        if !refused.is_empty() {
            outline["nodes"] = json!([]);
        }
        let read = refused.check(serde_json::from_value::<Self>(outline).map_err(|error| {
            err(
                "invalid_workflow",
                format!(
                    "计划格式不对：{error}。inputs.plan 须为 {{reason, nodes, result}}，result 写最终交付节点的 key"
                ),
            )
        }));
        refused.settle()?;
        read.ok_or_else(|| err("invalid_workflow", "计划格式不对"))
    }

    /// The nodes the outputs are made from: the named ones and everything they wait for.
    fn contributing<'a>(
        &'a self,
        keys: &BTreeSet<&str>,
        outputs: &'a BTreeMap<String, String>,
    ) -> BTreeSet<&'a str> {
        let mut found: BTreeSet<&str> = BTreeSet::new();
        let mut queue: Vec<String> = outputs.values().cloned().collect();
        while let Some(key) = queue.pop() {
            if let Some(node) = self.nodes.iter().find(|node| node.key == key)
                && found.insert(node.key.as_str())
            {
                queue.extend(node.waits_for(keys));
            }
        }
        found
    }

    /// The delivery type a node produces: the one its output port demands, the one it names,
    /// or the default of the tool or workflow it runs.
    fn delivery_of(
        node: &ProposedNode,
        demanded: &BTreeMap<&str, &str>,
        default_delivery: &str,
        contract: &ComposeContract,
    ) -> Id {
        if let Some(required) = demanded.get(node.key.as_str()) {
            return (*required).to_owned();
        }
        let named = node.delivery_ref.as_ref();
        let by_tool = node.tool_ref.as_ref().and_then(|tool| {
            contract
                .tool_default_deliveries
                .get(tool)
                .or(contract.default_tool_delivery.as_ref())
        });
        let by_workflow = node
            .workflow_ref
            .as_ref()
            .filter(|_| node.tool_ref.is_none())
            .and_then(|workflow| contract.workflow_default_deliveries.get(workflow));
        named
            .or(by_tool)
            .or(by_workflow)
            .cloned()
            .unwrap_or_else(|| default_delivery.to_owned())
    }

    /// Every output port the plan has to fill leads to one of its nodes.
    fn check_outputs(
        &self,
        keys: &BTreeSet<&str>,
        outputs: &BTreeMap<String, String>,
        contract: &ComposeContract,
    ) -> Result<()> {
        let mut problems = Problems::default();
        let nodes = || keys.iter().copied().collect::<Vec<_>>().join("、");
        let place = |port: &str| {
            if port == "result" {
                "result".to_owned()
            } else {
                format!("outputs.{port}")
            }
        };
        let known = |key: Option<&String>| key.is_some_and(|key| keys.contains(key.as_str()));
        if contract.required_outputs.is_empty() && !known(outputs.get("result")) {
            problems.add(err(
                "blocked",
                format!(
                    "必须选择明确的最终交付节点：计划的 result 填一个节点的 key，当前为 {}，可填 {}",
                    json!(outputs.get("result")),
                    nodes()
                ),
            ));
        }
        for (port, delivery) in &contract.required_outputs {
            if !outputs.contains_key(port) {
                problems.add(err(
                    "blocked",
                    format!(
                        "缺少领域输出端口 {port} 对应的交付节点：在计划的 {} 填产出 {delivery} 的节点 key，可填 {}",
                        place(port),
                        nodes()
                    ),
                ));
            }
        }
        if !contract.required_outputs.is_empty() {
            for (port, key) in outputs.iter().filter(|(_, key)| !known(Some(key))) {
                problems.add(err(
                    "blocked",
                    format!(
                        "输出端口 {port} 指向不存在的节点 {key}，{} 可填 {}",
                        place(port),
                        nodes()
                    ),
                ));
            }
        }
        problems.settle()
    }

    /// Every node serves one of the outputs.
    fn check_idle(&self, keys: &BTreeSet<&str>, outputs: &BTreeMap<String, String>) -> Result<()> {
        let used = self.contributing(keys, outputs);
        let idle: Vec<&str> = keys.difference(&used).copied().collect();
        let ends: BTreeSet<&str> = outputs.values().map(String::as_str).collect();
        require(
            idle.is_empty(),
            format!(
                "存在与最终交付无关的节点：{}。让最终交付节点 {} 直接或间接依赖它们（写进 dependencies 或 inputs），或从计划中删除",
                idle.join("、"),
                ends.into_iter().collect::<Vec<_>>().join("、")
            ),
        )
    }

    fn checked(&self) -> Result<BTreeSet<&str>> {
        require(!self.reason.trim().is_empty(), "计划需要简短的规划依据")?;
        require(!self.nodes.is_empty(), "计划需要至少一个节点")?;
        let keys = self
            .nodes
            .iter()
            .map(|n| n.key.as_str())
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        let repeated: BTreeSet<&str> = self
            .nodes
            .iter()
            .map(|n| n.key.as_str())
            .filter(|key| !seen.insert(*key))
            .collect();
        require(
            repeated.is_empty(),
            format!(
                "计划节点重复：{}。每个节点的 key 须唯一",
                repeated.into_iter().collect::<Vec<_>>().join("、")
            ),
        )?;
        all_nodes(&self.nodes, |node| {
            let deps = node.dependencies.iter().collect::<BTreeSet<_>>();
            let missing = deps
                .iter()
                .filter(|key| !keys.contains(key.as_str()))
                .map(|key| key.as_str())
                .collect::<Vec<_>>();
            require(
                missing.is_empty(),
                format!("计划依赖重复或不存在：没有节点 {}", missing.join("、")),
            )?;
            require(
                deps.len() == node.dependencies.len(),
                "计划依赖重复或不存在：同一依赖写了多次",
            )?;
            require(
                node.task
                    .as_deref()
                    .is_none_or(|task| !task.trim().is_empty()),
                "计划任务为空",
            )
        })?;
        Ok(keys)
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
        self.with_plain_deliveries(contract)
            .compile(planner, roles, default_delivery, contract)
    }

    /// `delivery#step` names one of several base steps that produce the same delivery type.
    /// The node's own key already says which step it stands for, so a plan that copies the
    /// longer name from the contract means the delivery type itself.
    fn with_plain_deliveries(&self, contract: &ComposeContract) -> Self {
        let mut plan = self.clone();
        for node in &mut plan.nodes {
            if let Some((kind, _)) = node
                .delivery_ref
                .as_deref()
                .filter(|given| contract.step_profiles.contains_key(*given))
                .and_then(|given| given.rsplit_once('#'))
            {
                node.delivery_ref = Some(kind.to_owned());
            }
        }
        plan
    }

    fn compile(
        &self,
        planner: &str,
        roles: &BTreeMap<Id, Id>,
        default_delivery: &str,
        contract: &ComposeContract,
    ) -> Result<WorkflowDefinition> {
        let keys = self.checked()?;
        let mut output_bindings = self.outputs.clone();
        if let Some(result_key) = &self.result {
            if let Some(existing) = output_bindings.get("result") {
                require(existing == result_key, "result 与 outputs.result 冲突")?;
            } else {
                output_bindings.insert("result".into(), result_key.clone());
            }
        }
        let mut problems = Problems::default();
        let ended = problems
            .check(self.check_outputs(&keys, &output_bindings, contract))
            .is_some();

        // Map node key -> required delivery_ref if bound to a required domain output port.
        let mut node_required_delivery: BTreeMap<&str, &str> = BTreeMap::new();
        for (port, expected_delivery) in &contract.required_outputs {
            let Some(target_key) = output_bindings.get(port).map(String::as_str) else {
                continue;
            };
            if let Some(prev) = node_required_delivery.get(target_key) {
                problems.check(require(
                    *prev == expected_delivery.as_str(),
                    format!(
                        "同一节点 {target_key} 不能绑定不兼容的输出交付类型 {prev} 和 {expected_delivery}，请为每个端口各指定一个节点"
                    ),
                ));
            } else {
                node_required_delivery.insert(target_key, expected_delivery.as_str());
            }
        }

        let produced: BTreeSet<Id> = self
            .nodes
            .iter()
            .map(|node| {
                Self::delivery_of(node, &node_required_delivery, default_delivery, contract)
            })
            .collect();
        let compiled = all_nodes(&self.nodes, |node| {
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
                        format!(
                            "节点 {} 的 confirmation 仅支持 automatic 或 human",
                            node.key
                        ),
                    ));
                }
            };
            if let Some(required) = node_required_delivery.get(node.key.as_str())
                && let Some(given) = &node.delivery_ref
            {
                require(
                    given == required,
                    format!(
                        "节点 {} 的交付类型 {given} 与领域输出契约 {required} 不匹配。最终交付节点必须产出 {required}：改由产出它的节点作为 result，或去掉该节点的 delivery_ref",
                        node.key
                    ),
                )?;
            }
            let delivery =
                Self::delivery_of(node, &node_required_delivery, default_delivery, contract);

            let mut step_inputs: BTreeMap<String, Value> = node.inputs.clone();
            if node.tool_ref.is_none() {
                for dep in &node.dependencies {
                    step_inputs.entry(dep.clone()).or_insert_with(
                        || json!({"type": "source", "source": {"step": dep, "port": "result"}}),
                    );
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
                    format!(
                        "工具 {tool_ref} 不在项目授权白名单中，tool_ref 须取自 planning.compose_contract.allowed_tools"
                    ),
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
                    "dependencies": node.waits_for(&keys),
                    "confirmation": confirmation,
                    "outputs": {"result": {"delivery_ref": delivery}},
                });
                if let Some(role) = &node.role_ref {
                    require(
                        roles.contains_key(role),
                        format!(
                            "工具节点责任角色 {role} 不在冻结授权中，role_ref 可填 {}",
                            allowed(roles.keys())
                        ),
                    )?;
                    step["responsible_role_ref"] = json!(role);
                }
                Ok(step)
            } else if let Some(workflow_ref) = &node.workflow_ref {
                require(
                    node.workspace_input.is_none(),
                    format!("子工作流节点 {} 不支持 workspace_input", node.key),
                )?;
                require(
                    contract.allowed_workflows.contains(workflow_ref),
                    format!(
                        "子工作流 {workflow_ref} 不在项目授权白名单中，workflow_ref 须取自 planning.compose_contract.allowed_workflows"
                    ),
                )?;
                Ok(json!({
                    "stage": "delivery",
                    "key": node.key,
                    "name": node.key,
                    "executor": {
                        "type": "workflow",
                        "workflow_ref": workflow_ref,
                    },
                    "dependencies": node.waits_for(&keys),
                    "inputs": step_inputs,
                    "confirmation": confirmation,
                    "outputs": {"result": {"delivery_ref": delivery}},
                }))
            } else {
                let role = node
                    .role_ref
                    .as_ref()
                    .filter(|r| roles.contains_key(*r))
                    .ok_or_else(|| {
                        err(
                            "permission_denied",
                            format!(
                                "执行角色不在冻结授权中：role_ref 为 {}，可填 {}",
                                json!(node.role_ref),
                                allowed(roles.keys())
                            ),
                        )
                    })?;
                let harness_perm = match &node.harness_permission_ref {
                    Some(perm) => {
                        require(
                            contract.allowed_harness_permissions.contains(perm),
                            format!(
                                "Harness 权限 {perm} 不在项目白名单中，harness_permission_ref 可省略或填 {}",
                                allowed(contract.allowed_harness_permissions.iter())
                            ),
                        )?;
                        Some(perm.clone())
                    }
                    None => contract.default_harness_permission.clone(),
                };
                let sandbox_perm = match &node.sandbox_permission_ref {
                    Some(perm) => {
                        require(
                            contract.allowed_sandbox_permissions.contains(perm),
                            format!(
                                "Sandbox 权限 {perm} 不在项目白名单中，sandbox_permission_ref 可省略或填 {}",
                                allowed(contract.allowed_sandbox_permissions.iter())
                            ),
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
                    "dependencies": node.waits_for(&keys),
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
                Ok(step)
            }
        });

        // One answer names what is wrong with the outputs, the nodes and the obligations.
        let compiled = problems.check(compiled);
        problems.check(require_obligations(&produced, contract));
        // Without its end nodes the plan cannot say which of the others are idle.
        if ended {
            problems.check(self.check_idle(&keys, &output_bindings));
        }
        problems.settle()?;
        let mut steps = compiled.unwrap_or_default();

        workspace_mounts::derive(&mut steps, &self.nodes, contract)?;

        // Compiler-supplied platform semantics, inherited by delivery type.
        let mut by_delivery: BTreeMap<String, String> = BTreeMap::new();
        for step in &steps {
            if let (Some(delivery), Some(key)) = (
                step["outputs"]["result"]["delivery_ref"].as_str(),
                step["key"].as_str(),
            ) {
                by_delivery
                    .entry(delivery.to_owned())
                    .or_insert_with(|| key.to_owned());
            }
        }
        // A base step whose delivery type is shared is matched by key: the composed step must
        // carry the same key and produce the same delivery type.
        for (base_key, id) in &contract.base_step_deliveries {
            if let Some((delivery, key)) = id.rsplit_once('#')
                && key == base_key
                && let Some(step) = steps
                    .iter()
                    .find(|s| s["key"] == key && s["outputs"]["result"]["delivery_ref"] == delivery)
            {
                by_delivery.insert(id.clone(), step["key"].as_str().unwrap_or(key).to_owned());
            }
        }
        let key_map: BTreeMap<String, String> = contract
            .base_step_deliveries
            .iter()
            .filter_map(|(base, delivery)| Some((base.clone(), by_delivery.get(delivery)?.clone())))
            .collect();
        let agent_roles: BTreeMap<String, Id> = self
            .nodes
            .iter()
            .filter(|n| n.tool_ref.is_none() && n.workflow_ref.is_none())
            .filter_map(|n| Some((n.key.clone(), n.role_ref.clone()?)))
            .collect();
        let resolved = crate::obligations::resolve(
            contract,
            &key_map,
            &by_delivery,
            &agent_roles,
            &self.waivers,
        )?;
        for step in &mut steps {
            let delivery = step["outputs"]["result"]["delivery_ref"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let key = step["key"].as_str().unwrap_or_default().to_owned();
            let shared = shared_step_id(&delivery, &key);
            let delivery = if contract.step_profiles.contains_key(&shared) {
                shared
            } else {
                delivery
            };
            let Some(profile) = contract.step_profiles.get(&delivery) else {
                if shares_decision(contract, &delivery) {
                    step["confirmation"] = json!("human");
                }
                if let Some(budget) = &contract.default_agent_budget
                    && step["executor"]["type"] == "agent"
                {
                    step["budget"] = json!(budget);
                }
                continue;
            };
            if !profile.tags.is_empty() {
                step["tags"] = json!(profile.tags);
            }
            if profile.confirmation == ConfirmationPolicy::Human {
                step["confirmation"] = json!("human");
            }
            if let Some(budget) = &profile.budget {
                step["budget"] = json!(budget);
            }
            if !profile.spec_refs.is_empty() {
                step["spec_refs"] = json!(profile.spec_refs);
            }
            let node = self.nodes.iter().find(|n| step["key"] == n.key.as_str());
            if let Some(node) = node
                && step["executor"]["type"] == "agent"
            {
                if node.harness_permission_ref.is_none()
                    && let Some(perm) = &profile.harness_permission_ref
                {
                    step["harness_permission_ref"] = json!(perm);
                }
                if node.sandbox_permission_ref.is_none()
                    && let Some(perm) = &profile.sandbox_permission_ref
                {
                    step["sandbox_permission_ref"] = json!(perm);
                }
                if node.required_skill_refs.is_empty() && !profile.required_skill_refs.is_empty() {
                    step["required_skill_refs"] = json!(profile.required_skill_refs);
                }
            }
            if let Some(rule) = resolved.completions.get(&delivery) {
                step["completion"] = json!(rule);
            }
        }
        // A waived obligation is never silent: the weakened steps need a human to confirm
        // them, and agent steps carry the stated reason in their instructions.
        for waived in &resolved.waived {
            for step in steps.iter_mut().filter(|s| {
                s["key"]
                    .as_str()
                    .is_some_and(|k| waived.steps.iter().any(|w| w == k))
            }) {
                step["confirmation"] = json!("human");
                if let Some(task) = step["task_instructions"].as_str() {
                    step["task_instructions"] = json!(format!(
                        "{task}\n\n已豁免基础流程义务 {}：{}",
                        waived.id, waived.reason
                    ));
                }
            }
        }
        let rework_policies = resolved.rework_policies;
        let review_policies = resolved.review_policies;

        let workflow_outputs: BTreeMap<String, Value> = output_bindings
            .iter()
            .map(|(port, step)| (port.clone(), json!({"step": step, "port": "result"})))
            .collect();
        let mut workflow: WorkflowDefinition = serde_json::from_value(json!({
            "schema_version": 6,
            "orchestrator_role_ref": planner,
            "inputs": contract.inputs,
            "stages": [{"key": "delivery", "name": "目标交付"}],
            "steps": steps,
            "outputs": workflow_outputs,
            "review_policies": review_policies,
            "rework_policies": rework_policies,
        }))
        .map_err(|e| err("invalid_workflow", e.to_string()))?;
        workflow.drop_partial_repairs();
        workflow.validate()?;
        require_decisions(&workflow, contract)?;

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
                delivery_ref: "software-development.delivery-feature-request:3".into(),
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
            ..Default::default()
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
    fn an_unreadable_plan_names_every_node_to_correct() {
        let node = |value: Value| json!({"reason": "依据", "nodes": value});
        let refused = AgentPlanProposal::parse(&node(json!([
            {"key": "draft", "task": "起草"},
            {"task": "核对"},
            {"key": "merge", "steps": []}
        ])))
        .unwrap_err();
        assert_eq!(refused.code, "invalid_workflow");
        assert!(!refused.message.contains("第 1 个节点"), "{refused:?}");
        for part in [
            "第 2 个节点（未写 key）",
            "`key`",
            "第 3 个节点（merge）",
            "`steps`",
        ] {
            assert!(refused.message.contains(part), "{part}: {refused:?}");
        }
        assert!(refused.message.contains("role_ref"), "{refused:?}");
        // What is wrong around the nodes is told in the same answer.
        let refused = AgentPlanProposal::parse(&json!({"nodes": [{"task": "核对"}]})).unwrap_err();
        assert!(
            refused.message.contains("`key`") && refused.message.contains("`reason`"),
            "{refused:?}"
        );
        let plan = AgentPlanProposal::parse(&node(json!([{"key": "draft"}]))).unwrap();
        assert!(plan.nodes[0].dependencies.is_empty());
    }

    #[test]
    fn a_plan_may_copy_the_names_of_its_contract_and_name_only_what_it_reads() {
        let mut contract = domain_contract();
        contract
            .step_profiles
            .insert(shared_step_id("d.note:1", "check"), StepProfile::default());
        let source = |step: &str| json!({"type":"source","source":{"step":step,"port":"result"}});
        let plan: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "按约定里的名称填写",
            "nodes": [
                {"key":"draft","dependencies":[],"role_ref":"role-dev:1","task":"起草"},
                {"key":"check","dependencies":[],"role_ref":"role-dev:1","task":"核对",
                 "delivery_ref":"d.note:1#check","inputs":{"work":source("draft")}},
                {"key":"merge","dependencies":["check"],"tool_ref":"engineering-tool-delivery-merge:2",
                 "inputs":{"publication":source("draft")}}
            ],
            "result": "merge"
        }))
        .unwrap();
        // The `$input` source names a workflow input, never a node to wait for.
        let mut plan = plan;
        plan.nodes[1].inputs.insert(
            "feature".into(),
            json!({"type":"source","source":{"step":"$input","port":"feature"}}),
        );
        let steps = plan
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap()
            .steps;
        assert_eq!(steps[1].outputs["result"].delivery_ref, "d.note:1");
        assert_eq!(steps[1].dependencies, ["draft"]);
        assert_eq!(steps[2].dependencies, ["check", "draft"]);
        // Only a name the contract itself uses is shortened.
        plan.nodes[1].delivery_ref = Some("d.other:1#check".into());
        assert_eq!(
            plan.with_plain_deliveries(&contract).nodes[1].delivery_ref,
            Some("d.other:1#check".into())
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
    fn a_refused_plan_names_its_outputs_nodes_and_obligations_together() {
        let mut contract = domain_contract();
        contract.step_profiles.insert(
            "d.handover:1".into(),
            StepProfile {
                tags: vec!["release-handover:verified".into()],
                ..StepProfile::default()
            },
        );
        let compose = |contract: &ComposeContract, plan: Value| {
            let plan: AgentPlanProposal = serde_json::from_value(plan).unwrap();
            plan.compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                contract,
            )
            .unwrap_err()
        };
        // A hand-written plan that ends in a review and leaves one node hanging.
        let refused = compose(
            &contract,
            json!({"reason":"评审收尾","result":"design_review","nodes":[
                {"key":"draft","role_ref":"role-dev:1","task":"起草"},
                {"key":"spare","role_ref":"role-x:1","task":"旁支"},
                {"key":"design_review","dependencies":["draft"],"role_ref":"role-qa:1",
                 "task":"评审","delivery_ref":"software-development.delivery-review:6"}]}),
        );
        for part in [
            "节点 design_review 的交付类型 software-development.delivery-review:6",
            "必须产出 software-development.delivery-merge-sync:2",
            "节点 spare：执行角色不在冻结授权中",
            "可填 role-dev:1、role-qa:1",
            "d.handover:1（release-handover）",
            "存在与最终交付无关的节点：spare",
            "最终交付节点 design_review",
        ] {
            assert!(refused.message.contains(part), "{part}: {refused:?}");
        }
        // A result that names no node says which ones it may name.
        let refused = compose(
            &ComposeContract::default(),
            json!({"reason":"收尾","result":"handover","nodes":[
                {"key":"build","role_ref":"role-dev:1","task":"实现"},
                {"key":"check","dependencies":["build"],"role_ref":"role-dev:1","task":"核对"}]}),
        );
        assert_eq!(refused.code, "blocked");
        for part in [
            "必须选择明确的最终交付节点",
            "\"handover\"",
            "可填 build、check",
        ] {
            assert!(refused.message.contains(part), "{part}: {refused:?}");
        }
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

    #[test]
    fn a_composed_plan_keeps_the_base_decisions_delegation_and_handover() {
        // Round 8: asked to change a page, the planner composed engineering
        // steps only (edit, publish, merge) and dropped every decision,
        // the delegation and the hand-over of the base workflow.
        let mut contract = ComposeContract::default();
        for (delivery, tag) in [
            ("d.definition:1", "required-decision:definition"),
            ("d.implement:1", "delegation-grant:x.authorization:1"),
            ("d.handover:1", "release-handover:verified"),
        ] {
            contract.step_profiles.insert(
                delivery.into(),
                StepProfile {
                    tags: vec![tag.into()],
                    ..StepProfile::default()
                },
            );
        }
        let node = |key: &str, deps: &[&str], delivery: &str| {
            json!({"key": key, "dependencies": deps, "role_ref": "role-dev:1",
                   "task": key, "delivery_ref": delivery})
        };
        let shortcut: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "直接改页面",
            "nodes": [node("modify_page", &[], "d.implement:1")],
            "result": "modify_page"
        }))
        .unwrap();
        let refused = shortcut
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap_err();
        assert!(
            refused.message.contains("d.definition:1"),
            "{}",
            refused.message
        );
        assert!(
            refused.message.contains("d.handover:1"),
            "{}",
            refused.message
        );
        assert!(
            !refused.message.contains("d.implement:1"),
            "{}",
            refused.message
        );
        let full: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "完整链路",
            "nodes": [
                node("definition", &[], "d.definition:1"),
                node("implement", &["definition"], "d.implement:1"),
                node("handover", &["implement"], "d.handover:1"),
            ],
            "result": "handover"
        }))
        .unwrap();
        full.compose_with_contract(
            "role-dev:1",
            &roles(),
            "builtin-devdesk-delivery-text:1",
            &contract,
        )
        .unwrap();
    }

    #[test]
    fn compose_inherits_base_profile_and_policies_by_delivery() {
        let mut contract = ComposeContract::default();
        contract.step_profiles.insert(
            "d.implement:1".into(),
            StepProfile {
                tags: vec!["delegation-grant:x.authorization:1".into()],
                budget: Some(ExecutionBudget {
                    time_limits: None,
                    max_turns: 8,
                    timeout_seconds: 1800,
                    retry_limit: 5,
                }),
                spec_refs: vec![],
                completion: None,
                harness_permission_ref: Some("perm-harness-write:1".into()),
                sandbox_permission_ref: Some("perm-sandbox-write:1".into()),
                required_skill_refs: vec!["skill-x:1".into()],
                confirmation: ConfirmationPolicy::Automatic,
                decided_by: BTreeSet::new(),
            },
        );
        contract
            .base_step_deliveries
            .insert("base_impl".into(), "d.implement:1".into());
        contract
            .base_step_deliveries
            .insert("base_review".into(), "d.review:1".into());
        contract.step_profiles.insert(
            "d.review:1".into(),
            StepProfile {
                completion: Some(
                    serde_json::from_value(json!({
                        "op": "equals",
                        "source": {"step": "base_review", "port": "result", "pointer": "/missing"},
                        "value": []
                    }))
                    .unwrap(),
                ),
                ..StepProfile::default()
            },
        );
        contract.review_policies.insert(
            "review".into(),
            serde_json::from_value(json!({
                "review_step": "base_review",
                "rejected_when": {"op": "exists", "source": {
                    "step": "base_review", "port": "result", "pointer": "/missing/0"}},
                "rework_policy": "rework",
                "allow_human_approval": false
            }))
            .unwrap(),
        );
        contract.rework_policies.insert(
            "rework".into(),
            serde_json::from_value(json!({
                "entry_step": "base_impl",
                "allowed_targets": ["producer_step"],
                "max_reworks": 3
            }))
            .unwrap(),
        );
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态规划",
            "nodes": [
                {"key": "build", "dependencies": [], "role_ref": "role-dev:1",
                 "task": "实现", "delivery_ref": "d.implement:1"},
                {"key": "check", "dependencies": ["build"], "role_ref": "role-qa:1",
                 "task": "审核", "delivery_ref": "d.review:1"}
            ],
            "result": "check"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap();
        let build = &workflow.steps[0];
        assert_eq!(build.tags, vec!["delegation-grant:x.authorization:1"]);
        assert_eq!(build.budget.timeout_seconds, 1800);
        assert_eq!(
            build.harness_permission_ref.as_deref(),
            Some("perm-harness-write:1")
        );
        assert_eq!(build.required_skill_refs, vec!["skill-x:1".to_string()]);
        assert!(workflow.steps[1].tags.is_empty());
        let guard = serde_json::to_value(&workflow.steps[1].completion).unwrap();
        assert_eq!(guard["source"]["step"], "check", "{guard}");
        let review = &workflow.review_policies["review"];
        assert_eq!(review.review_step, "check");
        assert_eq!(workflow.rework_policies["rework"].entry_step, "build");
    }

    #[test]
    fn a_composed_plan_cannot_drop_the_decision_a_base_step_demands() {
        let mut contract = ComposeContract::default();
        for (key, confirmation) in [
            ("scope_review", ConfirmationPolicy::Human),
            ("text_review", ConfirmationPolicy::Automatic),
        ] {
            let id = shared_step_id("d.review:1", key);
            contract.base_step_deliveries.insert(key.into(), id.clone());
            contract.step_profiles.insert(
                id,
                StepProfile {
                    confirmation,
                    ..StepProfile::default()
                },
            );
        }
        contract.step_profiles.insert(
            "d.approval:1".into(),
            StepProfile {
                confirmation: ConfirmationPolicy::Human,
                ..StepProfile::default()
            },
        );
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态规划",
            "nodes": [
                {"key": "scope_review", "dependencies": [], "role_ref": "role-qa:1",
                 "task": "评审范围", "delivery_ref": "d.review:1"},
                {"key": "text_review", "dependencies": ["scope_review"], "role_ref": "role-qa:1",
                 "task": "评审文字", "delivery_ref": "d.review:1"},
                {"key": "sign_off", "dependencies": ["text_review"], "role_ref": "role-dev:1",
                 "task": "汇总材料", "delivery_ref": "d.approval:1", "confirmation": "automatic"}
            ],
            "result": "sign_off"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap();
        let policy = |key: &str| {
            let step = workflow.steps.iter().find(|s| s.key == key).unwrap();
            step.confirmation.clone()
        };
        assert_eq!(policy("scope_review"), ConfirmationPolicy::Human);
        assert_eq!(policy("text_review"), ConfirmationPolicy::Automatic);
        assert_eq!(
            policy("sign_off"),
            ConfirmationPolicy::Human,
            "the planner's own choice cannot weaken the base step"
        );
    }

    #[test]
    fn a_composed_plan_cannot_reach_a_guarded_step_around_its_decision() {
        let mut contract = ComposeContract::default();
        let human = StepProfile {
            confirmation: ConfirmationPolicy::Human,
            ..StepProfile::default()
        };
        contract
            .step_profiles
            .insert(shared_step_id("d.review:1", "scope_review"), human.clone());
        contract.step_profiles.insert("d.approval:1".into(), human);
        contract.step_profiles.insert(
            "d.publish:1".into(),
            StepProfile {
                decided_by: BTreeSet::from(["d.approval:1".to_owned()]),
                ..StepProfile::default()
            },
        );
        let node = |key: &str, deps: &[&str], delivery: &str| json!({"key":key,"dependencies":deps,"role_ref":"role-dev:1","task":key,"delivery_ref":delivery});
        let compose = |nodes: Vec<Value>| {
            let proposal: AgentPlanProposal = serde_json::from_value(
                json!({"reason":"动态规划","nodes":nodes,"result":"publish"}),
            )
            .unwrap();
            proposal.compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
        };
        let without = compose(vec![
            node("check", &[], "d.review:1"),
            node("publish", &["check"], "d.publish:1"),
        ]);
        assert!(without.unwrap_err().message.contains("d.approval:1"));
        let plan = compose(vec![
            node("renamed_review", &[], "d.review:1"),
            node("sign_off", &["renamed_review"], "d.approval:1"),
            node("publish", &["sign_off"], "d.publish:1"),
        ])
        .unwrap();
        let decided = |key: &str| {
            let step = plan.steps.iter().find(|s| s.key == key).unwrap();
            step.confirmation == ConfirmationPolicy::Human
        };
        assert!(decided("renamed_review") && decided("sign_off") && !decided("publish"));
    }

    #[test]
    fn compose_drops_policies_whose_steps_are_absent() {
        let mut contract = ComposeContract::default();
        contract
            .base_step_deliveries
            .insert("base_review".into(), "d.review:1".into());
        contract.review_policies.insert(
            "review".into(),
            serde_json::from_value(json!({
                "review_step": "base_review",
                "rejected_when": {"op": "exists", "source": {
                    "step": "base_review", "port": "result", "pointer": "/missing/0"}},
                "rework_policy": "rework",
                "allow_human_approval": false
            }))
            .unwrap(),
        );
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态规划",
            "nodes": [{"key": "only", "dependencies": [], "role_ref": "role-dev:1", "task": "做"}],
            "result": "only"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap();
        assert!(workflow.review_policies.is_empty());
        assert!(workflow.rework_policies.is_empty());
    }

    #[test]
    fn compose_guards_steps_that_share_a_delivery_type_by_their_step_key() {
        let mut contract = ComposeContract::default();
        for key in ["design_review", "code_review"] {
            let id = shared_step_id("d.review:1", key);
            contract.base_step_deliveries.insert(key.into(), id.clone());
            contract.step_profiles.insert(
                id,
                StepProfile {
                    completion: Some(
                        serde_json::from_value(json!({
                            "op": "equals",
                            "source": {"step": key, "port": "result", "pointer": "/approve"},
                            "value": true
                        }))
                        .unwrap(),
                    ),
                    ..StepProfile::default()
                },
            );
        }
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态规划",
            "nodes": [
                {"key": "design_review", "dependencies": [], "role_ref": "role-dev:1",
                 "task": "评审设计", "delivery_ref": "d.review:1"},
                {"key": "code_review", "dependencies": ["design_review"], "role_ref": "role-qa:1",
                 "task": "评审代码", "delivery_ref": "d.review:1"}
            ],
            "result": "code_review"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap();
        for step in &workflow.steps {
            let guard = serde_json::to_value(&step.completion).unwrap();
            assert_eq!(guard["source"]["step"], step.key.as_str(), "{guard}");
            assert_eq!(guard["value"], true);
        }
    }

    #[test]
    fn compose_gives_unprofiled_agent_nodes_the_base_agent_budget() {
        let contract = ComposeContract {
            default_agent_budget: Some(ExecutionBudget {
                time_limits: None,
                max_turns: 30,
                timeout_seconds: 1800,
                retry_limit: 5,
            }),
            ..ComposeContract::default()
        };
        let proposal: AgentPlanProposal = serde_json::from_value(json!({
            "reason": "动态规划",
            "nodes": [{"key": "only", "dependencies": [], "role_ref": "role-dev:1", "task": "做"}],
            "result": "only"
        }))
        .unwrap();
        let workflow = proposal
            .compose_with_contract(
                "role-dev:1",
                &roles(),
                "builtin-devdesk-delivery-text:1",
                &contract,
            )
            .unwrap();
        assert_eq!(workflow.steps[0].budget.timeout_seconds, 1800);
        assert_eq!(workflow.steps[0].budget.max_turns, 30);
    }
}
