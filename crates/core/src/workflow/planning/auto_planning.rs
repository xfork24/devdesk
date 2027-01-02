//! Two commits: retain the owner's immutable goal under an exclusive controller,
//! then bind its leased proposal to the reserved root through normal workflow.start.
use crate::{
    concurrency::*,
    controller_definitions::controller_definition,
    governance::record,
    material_commands::stable_object_id,
    platform_facts::{one, restored},
    work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit,
    workflow_resources::version,
    *,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn require_planner(
    state: &ProjectState,
    agent: &AgentComposition,
    policy: Option<&WorkflowControlPolicy>,
) -> Result<()> {
    for (operation, method) in [
        ("inspect", "workflow.inspect"),
        ("start", "workflow.start"),
        ("dispatch", "workflow.step.dispatch"),
    ] {
        if let Some(policy) = policy {
            policy.permits(operation)?;
            require(
                !policy.human_operations.contains(operation),
                format!("规划 Agent 缺少自主 {operation} 授权"),
            )?;
        }
        require(
            agent.tools.iter().any(|id| {
                state
                    .configuration(id)
                    .is_ok_and(|r| r.data["qualified_name"] == method)
            }),
            format!("规划 Agent 缺少 {method} 工具"),
        )?;
    }
    Ok(())
}

#[path = "delivery_plan.rs"]
mod delivery_plan;
use delivery_plan::SubmittedPlan;

pub(crate) struct Proposal {
    pub command: Command,
    pub domain: Option<DomainWorkflowBinding>,
    pub instance: Id,
    pub plan: SubmittedPlan,
    pub request: Value,
    pub controller: ResourceSnapshot,
    pub improvement_request: Option<Id>,
    pub(crate) delivery_baseline: Option<Id>,
    /// The workflow this work selected, which the plan replaces.
    pub(crate) selected_workflow: Option<Id>,
}

/// What a project decides, as opposed to what it can choose from. A new revision of a
/// definition, be it of an upgraded platform or the generated flow of another request, leaves
/// the ones a plan may name as they were, and what the plan names is checked when it starts.
/// The platform registers the permissions of a Harness or sandbox it brings under the global
/// scope; the plan starts under the ones in force then. A project's own assignment counts.
fn decides(record: &ConfigurationRecord) -> bool {
    let platform_permission = record.scope.project_id().is_none()
        && matches!(
            record.r#type.as_str(),
            "permission_binding" | "permission_assignment"
        );
    crate::configuration_changes::is_authority(record)
        && !platform_permission
        && !matches!(
            record.r#type.as_str(),
            "model"
                | "model_provider"
                | "model_catalog"
                | "tool"
                | "harness"
                | "agent"
                | "workflow"
                | "standard"
                | "skill"
                | "skill_package"
                | "spec"
                | "delivery_type"
                | "role"
                | "capability"
                | "sandbox"
                | "permission_profile"
                | "template_catalog_state"
        )
}

// Opening a native session advances the catalog clock and can materialize
// an agent instance. Those runtime identities do not alter the planning grant.
pub(crate) fn planning_digest(state: &ProjectState, owner: &WorkOwnerFacts) -> String {
    planning_digest_until(state, owner, u64::MAX)
}

/// The saved project configuration a planning request was admitted under, when nothing
/// but the project configuration changed since then.
pub(crate) fn planning_configuration<'a>(
    state: &'a ProjectState,
    owner: &WorkOwnerFacts,
    request: &Value,
) -> Option<&'a ConfigurationRecord> {
    let mut saved = state
        .governance
        .iter()
        .filter(|r| r.r#type == "project_configuration" && r.definition_id == owner.project)
        .collect::<Vec<_>>();
    saved.sort_by_key(|r| std::cmp::Reverse(r.version));
    saved
        .into_iter()
        .find(|r| request["authority_digest"] == planning_digest_until(state, owner, r.version))
}

/// The authority of a project as it was while `latest` was its newest saved configuration.
fn planning_digest_until(state: &ProjectState, owner: &WorkOwnerFacts, latest: u64) -> String {
    let authorities = state
        .governance
        .iter()
        .filter(|r| {
            decides(r)
                && r.scope.project_id().is_none_or(|p| p == owner.project)
                && match r.r#type.as_str() {
                    "agent_instance" => false,
                    "work_configuration" => {
                        r.definition_id == owner.id && r.data["execution_only"] != true
                    }
                    "project_configuration" => {
                        r.definition_id == owner.project && r.version <= latest
                    }
                    _ => true,
                }
        })
        .map(|r| (&r.id, (&r.content_hash, r.revision)))
        .collect::<BTreeMap<_, _>>();
    configuration_hash(&authorities)
}

fn generated(instance: &str) -> String {
    format!("runtime-plan-{instance}")
}

pub(crate) fn tool_fallback_definition(instance: &str) -> String {
    format!("runtime-tool-delivery-{instance}")
}

fn platform_tool_deliveries(state: &ProjectState, project: Option<&str>) -> BTreeMap<String, Id> {
    let mut best: BTreeMap<String, (u64, Id)> = BTreeMap::new();
    for record in &state.governance {
        if record.r#type != "delivery_type"
            || !crate::configuration::visible(state, record, project)
            || crate::configuration::retired(state, record)
        {
            continue;
        }
        if let Ok(def) = record.decode::<DeliveryTypeDefinition>()
            && let Some(DeliveryProducer::Platform { tools }) = def.producer
        {
            for tool_name in tools {
                let replace = best
                    .get(&tool_name)
                    .is_none_or(|(ver, _)| record.version > *ver);
                if replace {
                    best.insert(tool_name, (record.version, record.id.clone()));
                }
            }
        }
    }
    best.into_iter().map(|(k, (_, id))| (k, id)).collect()
}

fn workflow_port_deliveries(
    state: &ProjectState,
    record: &ConfigurationRecord,
) -> Option<(BTreeMap<String, Id>, BTreeMap<String, Id>)> {
    let doc = state.resolve_workflow_source(record).ok()?;
    let inputs = doc
        .inputs
        .iter()
        .map(|(k, port)| (k.clone(), port.delivery_ref.clone()))
        .collect();
    let keys: BTreeSet<&str> = doc.steps.iter().map(|s| s.key.as_str()).collect();
    let mut outputs = BTreeMap::new();
    for (port, source) in &doc.outputs {
        if let Ok(resolved) = doc.source(source, &keys) {
            outputs.insert(port.clone(), resolved.delivery_ref.clone());
        }
    }
    Some((inputs, outputs))
}

fn backfill_default_deliveries(
    state: &ProjectState,
    project: Option<&str>,
    contract: &mut ComposeContract,
) {
    let tool_deliveries = platform_tool_deliveries(state, project);
    for tool_ref in &contract.allowed_tools {
        if contract.tool_default_deliveries.contains_key(tool_ref) {
            continue;
        }
        if let Ok(record) = state.configuration(tool_ref)
            && let Some(qname) = record.data["qualified_name"].as_str()
            && let Some(delivery_ref) = tool_deliveries.get(qname)
        {
            contract
                .tool_default_deliveries
                .insert(tool_ref.clone(), delivery_ref.clone());
        }
    }
    for workflow_ref in &contract.allowed_workflows {
        if contract
            .workflow_default_deliveries
            .contains_key(workflow_ref)
        {
            continue;
        }
        if let Ok(record) = state.configuration(workflow_ref)
            && let Some((_, outputs)) = workflow_port_deliveries(state, record)
            && let Some(result_delivery) = outputs.get("result")
        {
            contract
                .workflow_default_deliveries
                .insert(workflow_ref.clone(), result_delivery.clone());
        }
    }
}

/// A dynamic plan cannot author tags, budgets or review policies. The trusted compiler
/// lends them from the selected base workflow, keyed by the delivery type a step produces.
/// Delivery types produced by more than one base step are matched by step key instead.
fn inherit_base_profiles(contract: &mut ComposeContract, doc: &WorkflowDefinition) {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for step in &doc.steps {
        if let Some(out) = step.outputs.get("result") {
            *count.entry(out.delivery_ref.as_str()).or_default() += 1;
        }
    }
    for step in &doc.steps {
        let Some(out) = step.outputs.get("result") else {
            continue;
        };
        // A delivery type produced by several base steps cannot identify one of them; such a
        // step is matched by its key through a composite id (for example the four review steps).
        let id = if count[out.delivery_ref.as_str()] == 1 {
            out.delivery_ref.clone()
        } else {
            shared_step_id(&out.delivery_ref, &step.key)
        };
        contract
            .base_step_deliveries
            .insert(step.key.clone(), id.clone());
        contract.step_profiles.insert(
            id,
            StepProfile {
                tags: step.tags.clone(),
                budget: Some(step.budget.clone()),
                spec_refs: step.spec_refs.clone(),
                completion: Some(step.completion.clone()),
                harness_permission_ref: step.harness_permission_ref.clone(),
                sandbox_permission_ref: step.sandbox_permission_ref.clone(),
                required_skill_refs: step.required_skill_refs.clone(),
                confirmation: step.confirmation.clone(),
                // Shared delivery types cannot name one decision; their nodes are decided
                // by type instead.
                decided_by: doc
                    .steps
                    .iter()
                    .filter(|earlier| {
                        earlier.confirmation == ConfirmationPolicy::Human
                            && step.dependencies.contains(&earlier.key)
                    })
                    .filter_map(|earlier| earlier.outputs.get("result"))
                    .filter(|port| count[port.delivery_ref.as_str()] == 1)
                    .map(|port| port.delivery_ref.clone())
                    .collect(),
            },
        );
    }
    contract.default_agent_budget = doc
        .steps
        .iter()
        .filter(|s| matches!(s.executor, StepExecutor::Agent { .. }))
        .map(|s| &s.budget)
        .fold(None, |best: Option<ExecutionBudget>, b| {
            Some(match best {
                None => b.clone(),
                Some(a) => ExecutionBudget {
                    time_limits: a.time_limits.clone(),
                    max_turns: a.max_turns.max(b.max_turns),
                    timeout_seconds: a.timeout_seconds.max(b.timeout_seconds),
                    retry_limit: a.retry_limit.max(b.retry_limit),
                },
            })
        });
    contract.review_policies = doc.review_policies.clone();
    contract.rework_policies = doc.rework_policies.clone();
    contract.learn_workspaces(doc);
}

/// A plan may give its own steps what the package's flow gives the same kind of work, whether
/// the flow says so on its own steps or in a child workflow the plan may run as it is.
fn allow_step_permissions(contract: &mut ComposeContract, doc: &WorkflowDefinition) {
    for step in &doc.steps {
        contract
            .allowed_harness_permissions
            .extend(step.harness_permission_ref.clone());
        contract
            .allowed_sandbox_permissions
            .extend(step.sandbox_permission_ref.clone());
    }
}

/// The planning request a successor or a resumed manager goes on with. The contract was
/// drawn up when the work was taken on; what the workflows it may run grant is read again,
/// so that a manager is not held to less than a new one would be told.
pub(crate) fn renewed_planning(state: &ProjectState, request: &Value) -> Result<Value> {
    let mut renewed = request.clone();
    if request["compose_contract"].is_object() {
        let mut contract: ComposeContract =
            serde_json::from_value(request["compose_contract"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
        for reference in contract.allowed_workflows.clone() {
            if let Ok(record) = state.configuration(&reference) {
                allow_step_permissions(&mut contract, &state.resolve_workflow_source(record)?);
            }
        }
        renewed["compose_contract"] = json!(contract);
    }
    Ok(renewed)
}

#[allow(clippy::too_many_arguments)]
fn build_compose_contract(
    state: &ProjectState,
    owner: &WorkOwnerFacts,
    data: &Value,
    bindings: &BTreeMap<Id, Id>,
    domain: Option<&DomainWorkflowBinding>,
    base_workflow: Option<&ConfigurationRecord>,
    rules: &Value,
    delivery: bool,
) -> Result<(ComposeContract, Value)> {
    let mut contract = ComposeContract::default();
    let base_doc = base_workflow
        .map(|wf| state.resolve_workflow_source(wf))
        .transpose()?;
    if let (Some(_), Some(doc)) = (domain, base_doc.as_ref()) {
        inherit_base_profiles(&mut contract, doc);
    }
    if let (Some(binding), Some(doc)) = (domain, base_doc.as_ref()) {
        contract.inputs = doc.inputs.clone();
        for (port, source) in &doc.outputs {
            let Some(step) = doc.steps.iter().find(|s| s.key == source.step) else {
                continue;
            };
            let Some(out_port) = step.outputs.get(&source.port) else {
                continue;
            };
            let is_git_merge = state
                .configuration(&out_port.delivery_ref)
                .ok()
                .and_then(|r| r.decode::<DeliveryTypeDefinition>().ok())
                .is_some_and(|d| {
                    matches!(
                        d.producer,
                        Some(DeliveryProducer::Platform { tools })
                            if tools.iter().any(|t| t == "git.delivery.merge")
                    )
                });
            // In agent-auto mode, do not inherit arbitrary static workflow/standard outputs;
            // only keep explicit domain entity output bindings or mandatory branch-merge delivery.
            if binding.outputs.contains_key(port) || is_git_merge || (delivery && port == "result")
            {
                contract
                    .required_outputs
                    .insert(port.clone(), out_port.delivery_ref.clone());
            }
        }
    }
    if state
        .configuration(crate::discussion_rules::READ_HARNESS)
        .is_ok()
    {
        contract
            .allowed_harness_permissions
            .insert(crate::discussion_rules::READ_HARNESS.into());
    }
    if state
        .configuration(crate::discussion_rules::READ_SANDBOX)
        .is_ok()
    {
        contract
            .allowed_sandbox_permissions
            .insert(crate::discussion_rules::READ_SANDBOX.into());
    }
    if let Some(id) = data["harness_permission_ref"].as_str() {
        contract.allowed_harness_permissions.insert(id.into());
    }
    if let Some(id) = data["sandbox_permission_ref"].as_str() {
        contract.allowed_sandbox_permissions.insert(id.into());
    }
    if let Ok(sel) = permission_selection(state) {
        if let PermissionSelection::Profile {
            permission_revision_id: id,
        } = sel.harness
        {
            contract.allowed_harness_permissions.insert(id);
        }
        if let PermissionSelection::Profile {
            permission_revision_id: id,
        } = sel.sandbox
        {
            contract.allowed_sandbox_permissions.insert(id);
        }
    }
    if let Some(doc) = &base_doc {
        allow_step_permissions(&mut contract, doc);
    }
    if !rules.is_null() {
        contract.default_harness_permission = Some(crate::discussion_rules::READ_HARNESS.into());
        contract.default_sandbox_permission = Some(crate::discussion_rules::READ_SANDBOX.into());
    } else if domain.is_some() {
        contract.default_harness_permission = data["harness_permission_ref"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| Some(crate::discussion_rules::READ_HARNESS.into()));
        contract.default_sandbox_permission = data["sandbox_permission_ref"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| Some(crate::discussion_rules::READ_SANDBOX.into()));
    } else {
        contract.default_harness_permission = Some(crate::discussion_rules::READ_HARNESS.into());
        contract.default_sandbox_permission = Some(crate::discussion_rules::READ_SANDBOX.into());
    }

    let project_integrations = state
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "integration_project_configuration"
                && r.scope.project_id() == Some(owner.project.as_str())
        })
        .max_by_key(|r| r.version);
    let mut bound_external_tools = BTreeSet::new();
    if let Some(cfg) = project_integrations
        && let Some(map) = cfg.data.as_object()
    {
        for binding_id in map.values().filter_map(Value::as_str) {
            if let Ok(rec) = state.configuration(binding_id)
                && let Ok(bound) = rec.decode::<IntegrationBinding>()
            {
                bound_external_tools.extend(bound.allowed_tools);
            }
        }
    }

    let tool_deliveries = platform_tool_deliveries(state, Some(&owner.project));
    let base_executors = crate::plan_scope::base_executors(base_doc.as_ref());
    let mut tools_meta = Vec::new();
    let mut workflows_meta = Vec::new();
    for record in &state.governance {
        if !crate::configuration::visible(state, record, Some(&owner.project))
            || crate::configuration::retired(state, record)
        {
            continue;
        }
        if record.r#type == "tool" {
            let kernel_executed = matches!(
                record.data["implementation"].as_str(),
                Some("platform" | "domain")
            );
            let bound_external = record.data["integration_ref"].is_string()
                && bound_external_tools.contains(&record.id);
            let in_scope = (kernel_executed
                && crate::plan_scope::plan_tool_definition_allowed(
                    &record.id,
                    &record.data,
                    &base_executors,
                ))
                || bound_external;
            if in_scope {
                contract.allowed_tools.insert(record.id.clone());
                // A schema may offer alternatives (`oneOf`); the planner needs every key a
                // variant can take and the keys each variant requires, not an empty list.
                let schema = &record.data["input_schema"];
                let variants = schema["oneOf"]
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![schema.clone()]);
                let mut input_keys = Vec::<String>::new();
                for variant in &variants {
                    for key in variant["properties"]
                        .as_object()
                        .into_iter()
                        .flat_map(|o| o.keys())
                    {
                        if !input_keys.contains(key) {
                            input_keys.push(key.clone());
                        }
                    }
                }
                let required_keys = variants
                    .iter()
                    .map(|variant| variant["required"].clone())
                    .filter(|required| required.is_array())
                    .collect::<Vec<_>>();
                let output_delivery_ref = record.data["qualified_name"]
                    .as_str()
                    .and_then(|qname| tool_deliveries.get(qname))
                    .cloned();
                if let Some(delivery_ref) = &output_delivery_ref {
                    contract
                        .tool_default_deliveries
                        .insert(record.id.clone(), delivery_ref.clone());
                }
                let mut meta = json!({
                    "tool_ref": record.id,
                    "qualified_name": record.data["qualified_name"],
                    "name": record.name,
                    "input_keys": input_keys,
                });
                if !required_keys.is_empty() {
                    meta["required_input_keys"] = json!(required_keys);
                }
                if let Some(delivery_ref) = output_delivery_ref {
                    meta["output_delivery_ref"] = json!(delivery_ref);
                }
                tools_meta.push(meta);
            }
        } else if record.r#type == "workflow"
            && !record.definition_id.starts_with("runtime-plan-")
            && crate::plan_scope::plan_workflow_allowed(&record.id, &base_executors)
        {
            contract.allowed_workflows.insert(record.id.clone());
            allow_step_permissions(&mut contract, &state.resolve_workflow_source(record)?);
            let mut meta = json!({
                "workflow_ref": record.id,
                "name": record.name,
            });
            if let Some((inputs, outputs)) = workflow_port_deliveries(state, record) {
                if let Some(result_delivery) = outputs.get("result") {
                    contract
                        .workflow_default_deliveries
                        .insert(record.id.clone(), result_delivery.clone());
                }
                meta["inputs"] = json!(inputs);
                meta["outputs"] = json!(outputs);
            }
            workflows_meta.push(meta);
        }
    }

    let roles_meta: Vec<Value> = bindings
        .iter()
        .map(|(role_ref, agent_ref)| {
            let role_record = state.configuration(role_ref).ok();
            let name = role_record
                .map(|r| r.name.clone())
                .unwrap_or_else(|| role_ref.clone());
            let role_summary: String = role_record
                .and_then(|r| r.data["instructions"].as_str())
                .unwrap_or("")
                .trim()
                .chars()
                .take(240)
                .collect();
            let agent_name = state
                .configuration(agent_ref)
                .map(|r| r.name.clone())
                .unwrap_or_else(|_| agent_ref.clone());
            let skills: Vec<Value> = state
                .resolve_agent(agent_ref)
                .map(|composition| {
                    composition
                        .skills
                        .into_iter()
                        .map(|skill_ref| {
                            let skill_record = state.configuration(&skill_ref).ok();
                            let skill_name = skill_record
                                .map(|r| r.name.clone())
                                .unwrap_or_else(|| skill_ref.clone());
                            let description: String = skill_record
                                .and_then(|r| r.data["description"].as_str())
                                .unwrap_or("")
                                .trim()
                                .chars()
                                .take(200)
                                .collect();
                            let mut item = json!({
                                "skill_ref": skill_ref,
                                "name": skill_name,
                            });
                            if !description.is_empty() {
                                item["description"] = json!(description);
                            }
                            item
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut meta = json!({
                "role_ref": role_ref,
                "name": name,
                "agent_ref": agent_ref,
                "agent_name": agent_name,
                "skills": skills,
            });
            if !role_summary.is_empty() {
                meta["role_summary"] = json!(role_summary);
            }
            meta
        })
        .collect();
    let outputs_meta: Vec<Value> = contract
        .required_outputs
        .iter()
        .map(|(port, delivery_ref)| {
            let producer_tools: Vec<String> = state
                .configuration(delivery_ref)
                .ok()
                .and_then(|r| r.decode::<DeliveryTypeDefinition>().ok())
                .and_then(|d| match d.producer {
                    Some(DeliveryProducer::Platform { tools }) => Some(tools),
                    _ => None,
                })
                .unwrap_or_default();
            json!({
                "port": port,
                "delivery_ref": delivery_ref,
                "producer_tools": producer_tools,
            })
        })
        .collect();
    let mut catalog = json!({
        "roles": roles_meta,
        "tools": tools_meta,
        "workflows": workflows_meta,
        "required_outputs": outputs_meta,
        "obligations": devdesk_domain::obligations(&contract),
    });
    if delivery && let Some(base) = &base_doc {
        // A package operation need not have a result port. The delivery-key
        // inventory must also cover those steps and intermediate outputs.
        catalog["delivery_operations"] = json!(
            base.steps
                .iter()
                .map(|s| {
                    json!({"key":s.key,"executor":executor_identity(&s.executor),
                "dependencies":s.dependencies,"ports":s.outputs.keys().collect::<Vec<_>>()})
                })
                .collect::<Vec<_>>()
        );
        catalog["required_delivery_steps"] = json!(delivery_guards(base).map(|s| {
            json!({"key":s.key, "confirmation":s.confirmation, "dependencies":s.dependencies,
                "delivery":s.outputs.get("result"), "executor":executor_identity(&s.executor),
                "platform_inputs":platform_sources(base, s)})
        }).collect::<Vec<_>>());
    }
    Ok((contract, catalog))
}

/// What a planning turn may take: the workflow's budget, with the turn limit the project set
/// for its manager. The manager works under the same limit once the plan runs.
fn planning_budget(base: Option<&WorkflowDefinition>, selection: &Value) -> AgentSchedulingBudget {
    let mut budget = base
        .map(|workflow| workflow.scheduling.agent.clone())
        .unwrap_or_default();
    if let Some(minutes) = selection["manager_turn_timeout_minutes"].as_u64() {
        budget.timeout_seconds = minutes * 60;
    }
    budget
}

// The platform grant covers the approved producer and its gates, even
// if another available role or tool can emit the same delivery type.
fn executor_identity(executor: &StepExecutor) -> (&'static str, Option<&str>) {
    match executor {
        StepExecutor::Agent { role_ref } => ("agent", role_ref.as_deref()),
        StepExecutor::Tool { tool_ref, .. } => ("tool", Some(tool_ref)),
        StepExecutor::Workflow { workflow_ref, .. } => ("workflow", Some(workflow_ref)),
        StepExecutor::Control => ("control", None),
    }
}

fn delivery_guards(doc: &WorkflowDefinition) -> impl Iterator<Item = &StepDefinition> {
    doc.steps.iter().filter(|s| {
        doc.outputs.get("result").is_some_and(|o| o.step == s.key)
            || s.confirmation == ConfirmationPolicy::Human
            || doc.review_policies.values().any(|r| r.review_step == s.key)
            || doc.rework_policies.values().any(|r| r.entry_step == s.key)
    })
}

/// The platform steps whose results a gate judges. A plan without them would still ask for
/// every signature, with nothing built, tested or published behind it.
fn platform_sources<'a>(base: &'a WorkflowDefinition, gate: &'a StepDefinition) -> Vec<&'a str> {
    let sources = gate.inputs.values().filter_map(|input| match input {
        InputBinding::Source { source } => Some(source.step.as_str()),
        _ => None,
    });
    let of_platform = |key: &&str| {
        let made_by_tool = |s: &StepDefinition| matches!(s.executor, StepExecutor::Tool { .. });
        base.steps.iter().any(|s| s.key == *key && made_by_tool(s))
    };
    sources
        .filter(of_platform)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn validate_delivery_plan(base: &WorkflowDefinition, plan: &WorkflowDefinition) -> Result<()> {
    require(
        base.outputs.contains_key("result")
            && base.outputs.get("result") == plan.outputs.get("result"),
        "交付计划必须保留原 result 的来源和路径",
    )?;
    for expected in delivery_guards(base) {
        let key = &expected.key;
        let actual = plan.steps.iter().find(|s| &s.key == key).ok_or_else(|| {
            err(
                "invalid_params",
                format!("缺少交付必经节点 {key}，请保留原节点标识"),
            )
        })?;
        require(
            executor_identity(&expected.executor) == executor_identity(&actual.executor)
                && (expected.confirmation != ConfirmationPolicy::Human
                    || actual.confirmation == ConfirmationPolicy::Human)
                && expected.outputs.iter().all(|(port, out)| {
                    actual
                        .outputs
                        .get(port)
                        .is_some_and(|a| a.delivery_ref == out.delivery_ref)
                }),
            format!("交付节点 {key} 的执行者、确认方式或产物已改变"),
        )?;
        for source in platform_sources(base, expected) {
            let kept = actual.inputs.values().any(
                |input| matches!(input, InputBinding::Source { source: s } if s.step == source),
            );
            require(
                kept,
                format!(
                    "交付节点 {key} 的输入须取自平台步骤 {source}。请保留该步骤及原节点标识，并把它的结果作为 {key} 的输入"
                ),
            )?;
        }
        let required = base.ancestors(expected);
        let ancestors = plan.ancestors(actual);
        for guard in delivery_guards(base).filter(|s| required.contains(s.key.as_str())) {
            require(
                ancestors.contains(guard.key.as_str()),
                format!("交付节点 {key} 必须依赖 {}", guard.key),
            )?;
        }
    }
    for (id, review) in &base.review_policies {
        // 计划可以少几个可追加修复的步骤，返工入口、方式和额度不能变。
        let rework = |doc: &WorkflowDefinition| {
            doc.rework_policies
                .get(&review.rework_policy)
                .map(|policy| ReworkPolicy {
                    repair_steps: vec![],
                    ..policy.clone()
                })
        };
        let expected = ReviewPolicy {
            rework_from: review
                .rework_from
                .iter()
                .filter(|entry| plan.steps.iter().any(|step| step.key == entry.step))
                .cloned()
                .collect(),
            ..review.clone()
        };
        require(
            plan.review_policies.get(id) == Some(&expected) && rework(plan) == rework(base),
            format!("交付计划缺少原评审与返工规则 {id}"),
        )?;
    }
    Ok(())
}

/// Where a correction finds the submission it corrects.
const REFUSED_CALL: &str = "编号取自被拒回执 error.context 中 correct this plan 一项的 refused_call。没有可改的提交时用 inputs.plan 重写整份计划";

/// A planner submits the request it was handed, unchanged, together with its plan.
fn candidate_fields(c: &Command, request: &Value) -> Result<()> {
    const SUBMITTED: [&str; 6] = [
        "reason",
        "decision_ref",
        "expected_revision",
        "workflow_ref",
        "role_agent_bindings",
        "inputs",
    ];
    let mut wrong = Vec::new();
    let mut same = |field: &str, given: Value| {
        if given != request[field] {
            wrong.push(format!(
                "{field} 须逐字取 planning.{field}，即 {}，实际为 {given}",
                request[field]
            ));
        }
    };
    same("expected_revision", json!(c.expected_revision));
    same("workflow_ref", c.payload["workflow_ref"].clone());
    same(
        "role_agent_bindings",
        c.payload["role_agent_bindings"].clone(),
    );
    let inputs = c.payload["inputs"].as_object();
    if !inputs
        .is_some_and(|v| v.len() == 1 && (v.contains_key("plan") || v.contains_key("plan_edits")))
    {
        let given = inputs.map_or_else(String::new, |v| {
            v.keys().map(String::as_str).collect::<Vec<_>>().join("、")
        });
        wrong.push(format!(
            "inputs 只能写 plan（整份计划）或 plan_edits（对上次被拒计划的修改）之一，实际有：{given}"
        ));
    }
    let extra: Vec<&str> = c
        .payload
        .as_object()
        .into_iter()
        .flat_map(|fields| fields.keys().map(String::as_str))
        .filter(|key| !SUBMITTED.contains(key))
        .collect();
    if !extra.is_empty() {
        wrong.push(format!("规划期间不接受 {}，请删除", extra.join("、")));
    }
    require(
        wrong.is_empty(),
        format!(
            "候选只能提交原请求版本、角色和 inputs.plan，或对上一次被拒计划的 inputs.plan_edits。{}",
            wrong.join("；")
        ),
    )
}

#[test]
fn a_candidate_names_every_field_that_differs_from_its_request() {
    let request = json!({"expected_revision":3,"workflow_ref":"runtime-plan-x:1",
        "role_agent_bindings":{"role:1":"agent:1"}});
    let mut c = Command {
        command_id: "c".into(),
        target: None,
        expected_revision: Some(3),
        payload: json!({"reason":"r","workflow_ref":"runtime-plan-x:1",
            "role_agent_bindings":{"role:1":"agent:1"},"inputs":{"plan":{}}}),
    };
    candidate_fields(&c, &request).unwrap();
    c.expected_revision = Some(4);
    c.payload["workflow_ref"] = json!("base:2");
    c.payload["standard_ref"] = json!("s:1");
    c.payload["inputs"] = json!({"nodes":[]});
    let refused = candidate_fields(&c, &request).unwrap_err();
    assert_eq!(refused.code, "blocked");
    for part in [
        "expected_revision 须逐字取 planning.expected_revision，即 3，实际为 4",
        "即 \"runtime-plan-x:1\"，实际为 \"base:2\"",
        "实际有：nodes",
        "standard_ref",
    ] {
        assert!(refused.message.contains(part), "{part}: {refused:?}");
    }
}

impl Proposal {
    pub(crate) fn delivery_catalog(
        &self,
        catalog: &ProjectState,
        scope: &Scope,
    ) -> Result<ProjectState> {
        if self.delivery_baseline.is_some()
            && let Some(id) = self.command.payload["work_configuration_ref"].as_str()
        {
            let data = &catalog.configuration(id)?.data;
            require(
                data["workflow_ref"].as_str() == self.delivery_baseline.as_deref(),
                "冻结交付入口与配置不符",
            )?;
            return crate::standards::work_selection_state(catalog, data, scope);
        }
        Ok(catalog.clone())
    }
    pub fn materialize(&self, catalog: &mut ProjectState, scope: &Scope) -> Result<()> {
        let bindings = serde_json::from_value(self.request["role_agent_bindings"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let mut contract: ComposeContract = self
            .request
            .get("compose_contract")
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|e| err("storage", e.to_string()))?
            .unwrap_or_default();
        backfill_default_deliveries(catalog, scope.project_id(), &mut contract);
        let tool_fallback_def = tool_fallback_definition(&self.instance);
        let tool_fallback_id = format!("{tool_fallback_def}:1");
        if contract.default_tool_delivery.is_none() {
            contract.default_tool_delivery = Some(tool_fallback_id.clone());
        }
        let has_explicit_permissions = !contract.allowed_harness_permissions.is_empty()
            || contract.default_harness_permission.is_some();
        let baseline = self
            .delivery_baseline
            .as_ref()
            .map(|reference| {
                let effective = self.delivery_catalog(catalog, scope)?;
                effective.resolve_workflow_source(effective.configuration(reference)?)
            })
            .transpose()?;
        let mut document = match &self.plan {
            SubmittedPlan::Free(plan) => plan.compose_with_contract(
                &text(&self.request, "planner_role")?,
                &bindings,
                "builtin-devdesk-delivery-text:1",
                &contract,
            )?,
            SubmittedPlan::Delivery(plan) => plan.compose(
                baseline
                    .as_ref()
                    .ok_or_else(|| err("permission_denied", "本次规划没有交付授权"))?,
                &contract,
                &bindings,
            )?,
        };
        if let Some(base) = baseline {
            validate_delivery_plan(&base, &document)?;
        }
        let uses_tool_fallback = document.steps.iter().any(|step| {
            step.outputs
                .values()
                .any(|port| port.delivery_ref == tool_fallback_id)
        });
        if uses_tool_fallback && catalog.configuration(&tool_fallback_id).is_err() {
            let fallback_refs = catalog
                .configuration("builtin-devdesk-delivery-text:1")
                .ok()
                .map(|r| r.refs.clone())
                .unwrap_or_else(|| {
                    References::from([("spec_refs".into(), json!(["builtin-devdesk-spec-text:1"]))])
                });
            let fallback = crate::governance::record_with_refs(
                "delivery_type",
                tool_fallback_def,
                scope.clone(),
                "工具执行结果".into(),
                1,
                None,
                fallback_refs,
                json!({"format": "json"}),
                true,
            );
            catalog.governance.push(fallback);
        }
        if !has_explicit_permissions {
            for step in &mut document.steps {
                if matches!(step.executor, StepExecutor::Agent { .. }) {
                    step.harness_permission_ref =
                        Some(crate::discussion_rules::READ_HARNESS.into());
                    step.sandbox_permission_ref =
                        Some(crate::discussion_rules::READ_SANDBOX.into());
                }
            }
        }
        let definition = generated(&self.instance);
        document.assign_node_ids(&definition);
        let workflow = record(
            "workflow",
            definition,
            scope.clone(),
            "目标交付".into(),
            1,
            None,
            json!(document),
            true,
        );
        require(
            catalog.configuration(&workflow.id).is_err(),
            "运行计划标识已存在",
        )?;
        catalog.governance.push(workflow);

        Ok(())
    }
    pub fn apply(
        &self,
        workflow: &mut ConfigurationRecord,
        configuration: &ConfigurationRecord,
    ) -> Result<()> {
        require(
            self.request["workflow_ref"] == workflow.id
                && self.request["role_agent_bindings"] == configuration.data["role_agent_bindings"],
            "选中工作流或角色绑定已变化",
        )?;
        let mut document = workflow.decode()?;
        crate::discussion_rules::constrain(&mut document, &self.request["rules"], true)?;
        crate::governance::update_record(workflow, json!(document));
        Ok(())
    }
}

impl Engine {
    pub(crate) fn rule_handoff(
        &self,
        commit: &mut WorkflowCommit<'_>,
        project: &str,
        payload: &Value,
        reserving: bool,
    ) -> Result<Value> {
        let Some(link) = payload.get("rule_handoff") else {
            return Ok(Value::Null);
        };
        crate::read_models::fields(link, &["rules", "reply", "peer"])?;
        let reference: RuleReference = serde_json::from_value(link["rules"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let who = if reserving {
            Some(json!(commit.context.operator_identity().ok_or_else(
                || err("permission_denied", "交接需要原确认人")
            )?))
        } else {
            None
        };
        let (mut rules, guards) = self.confirmed_rules(&reference, project, who.as_ref())?;
        commit.witness(guards)?;
        if let Some(reply) = link.get("reply") {
            let (answer, guards) = self.rule_answer(project, &reference, reply, who.as_ref())?;
            commit.witness(guards)?;
            rules["clarification"] = answer;
        }
        if let Some(peer) = link.get("peer") {
            let (reference, guards) = self.planning_peer(project, peer, who.as_ref())?;
            commit.witness(guards)?;
            rules["peer"] = reference;
        }
        Ok(rules)
    }

    fn planning_package(&self, project: &str) -> Result<Value> {
        Ok(json!(
            self.domain_reader
                .as_ref()
                .map(|r| r.project_package_revision(project))
                .transpose()?
                .flatten()
        ))
    }

    /// The plan a manager submits: written out, or as corrections to one of its own that was
    /// refused. The refused call keeps the plan, so nothing has to be repeated.
    pub(crate) fn submitted_plan(&self, controller: &str, inputs: &Value) -> Result<Value> {
        // Corrections of corrections are followed back to the plan that was written out.
        let mut corrections = vec![];
        let mut inputs = inputs.clone();
        while let Some(correction) = inputs.get("plan_edits") {
            crate::read_models::fields(correction, &["refused_call", "edits"])?;
            let mut problems = Problems::default();
            let edits = problems.check(
                correction["edits"]
                    .as_array()
                    .filter(|edits| !edits.is_empty())
                    .ok_or_else(|| {
                        err(
                            "invalid_params",
                            "plan_edits.edits 至少写一条修改，每条为 {path, value} 或 {path, remove: true}",
                        )
                    }),
            );
            let id = problems.check(correction["refused_call"].as_str().ok_or_else(|| {
                err(
                    "invalid_params",
                    format!("plan_edits 缺少 refused_call：与 edits 并列填写被拒提交的编号。{REFUSED_CALL}"),
                )
            }));
            problems.settle()?;
            let (Some(edits), Some(id)) = (edits, id) else {
                return Err(err("invalid_params", "plan_edits 不完整"));
            };
            corrections.push(edits.clone());
            let unknown = || {
                format!("plan_edits.refused_call 不是本会话被拒的计划提交：{id}。{REFUSED_CALL}")
            };
            let selected = one(self.store.as_ref(), "governance", id)?;
            require(selected.value.is_some(), unknown())?;
            let call = restored(self, &selected)?;
            require(
                call.r#type == "controller_tool_call"
                    && call.definition_id == controller
                    && call.data["method"] == "workflow.start"
                    && call.data["status"] == "failed",
                unknown(),
            )?;
            inputs = call.data["arguments"]["inputs"].clone();
        }
        corrections
            .iter()
            .rev()
            .try_fold(inputs["plan"].clone(), |plan, edits| {
                crate::draft_edits::apply(&plan, edits, &Value::Null)
            })
    }

    pub(crate) fn planning_submission(
        &self,
        c: &Command,
        context: &InvocationContext,
    ) -> Result<Option<Proposal>> {
        let WorkflowActor::Controller { controller_id, .. } = context.actor() else {
            return Ok(None);
        };
        let controller = one(self.store.as_ref(), "governance", controller_id)?;
        let current: WorkflowController = restored(self, &controller)?.decode()?;
        let Some(request) = current.planning else {
            return Ok(None);
        };
        let stored = restored(
            self,
            &one(
                self.store.as_ref(),
                "governance",
                &text(&request, "request_id")?,
            )?,
        )?;
        require(
            stored.r#type == "workflow_plan_request"
                && stored.immutable
                && stored.content_hash == request["request_digest"]
                && stored.definition_id == current.owner_id
                && current.root_instance_id.is_none()
                && request["expires_at"].as_u64().is_some_and(|t| t > now()),
            "规划请求不存在、已过期或已完成",
        )?;
        candidate_fields(c, &request)?;
        let plan = self.submitted_plan(controller_id, &c.payload["inputs"])?;
        let plan = SubmittedPlan::parse(&plan)?;
        let sampled = stored.data["sampled_delivery"].as_str();
        require(
            sampled.is_none() || matches!(plan, SubmittedPlan::Delivery(_)),
            "当前项目已授权按交付契约取样，请通过 from_delivery 保留全部交付操作",
        )?;
        let domain = serde_json::from_value(stored.data["binding"].clone())
            .map_err(|e| err("storage", e.to_string()))?;
        let mut command = c.clone();
        command.payload = stored.data["payload"].clone();
        command.payload["workflow_ref"] = request["workflow_ref"].clone();
        command.payload["role_agent_bindings"] = request["role_agent_bindings"].clone();
        if request["role_runtime_bindings"].is_object() {
            command.payload["role_runtime_bindings"] = request["role_runtime_bindings"].clone();
        }
        Ok(Some(Proposal {
            command,
            domain,
            instance: text(&request, "instance_id")?,
            plan,
            request,
            controller,
            delivery_baseline: stored.data["improvement_request"]
                .as_str()
                .map(|_| text(&stored.data["payload"], "workflow_ref"))
                .transpose()?
                .or_else(|| sampled.map(str::to_owned)),
            selected_workflow: stored.data["payload"]["workflow_ref"]
                .as_str()
                .map(str::to_owned),
            improvement_request: stored.data["improvement_request"]
                .as_str()
                .map(str::to_owned),
        }))
    }

    pub(crate) fn guard_planning_owner(
        &self,
        commit: &mut WorkflowCommit<'_>,
        owner: &WorkOwnerFacts,
        proposal: Option<&Proposal>,
    ) -> Result<bool> {
        let source = one(
            self.store.as_ref(),
            "controller_owner_source",
            &json!([owner.id, false]).to_string(),
        )?;
        commit.witness([version(&source)])?;
        if let Some(proposal) = proposal {
            commit.witness([version(&proposal.controller)])?;
            require(
                source.value.is_some()
                    && restored(self, &source)?.id == proposal.controller.resource.id,
                "规划租约归属已变化",
            )?;
        } else if source.value.is_some() {
            let control: WorkflowController = restored(self, &source)?.decode()?;
            require(
                control.planning.is_none(),
                "同一工作已有规划请求，请先完成或取消",
            )?;
        }
        Ok(source.value.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reserve_plan(
        &self,
        mut commit: WorkflowCommit<'_>,
        fingerprint: &str,
        owner: &WorkOwnerFacts,
        catalog: &ConfigurationCatalogSnapshot,
        domain: Option<&DomainWorkflowBinding>,
        selection: Option<(
            &ConfigurationRecord,
            &ConfigurationRecord,
            &BTreeMap<String, Value>,
        )>,
        improvement: Option<&crate::workflow_improvement::ImprovementLaunch>,
    ) -> Result<Value> {
        require(
            match commit.context.actor() {
                WorkflowActor::Human => improvement.is_none(),
                WorkflowActor::Coordinator { source_id } => {
                    domain.is_some()
                        && improvement.is_some_and(|i| {
                            i.run == ImprovementRun::Delivery && source_id == &i.request.id
                        })
                }
                _ => false,
            },
            "全自动规划需要工作所有者发起",
        )?;
        let c = commit.command;
        let rules = self.rule_handoff(&mut commit, &owner.project, &c.payload, true)?;
        let instance = stable_object_id(self.store.as_ref(), &c.command_id, "workflow-instance")?;
        let peer = &rules["peer"];
        if peer["kind"] == "delegate" {
            let mut claim = record(
                "workflow_peer_admission",
                instance.clone(),
                Scope::project(&owner.project),
                "受托计划登记".into(),
                1,
                None,
                json!({"peer":peer,"owner_id":owner.id,"instance_id":instance}),
                true,
            );
            claim.id = format!(
                "workflow-peer-admission:{}",
                configuration_hash(&(&peer["binding"], &peer["delegation_id"]))
            );
            commit.insert_record(&claim)?;
        }
        let goal = c
            .payload
            .get("user_request")
            .cloned()
            .or_else(|| {
                domain.and_then(|_| {
                    crate::domain_entities::extract(&owner.owner, &owner.project)
                        .ok()
                        .flatten()
                        .map(|v| v["data"].clone())
                })
            })
            .unwrap_or_default();
        require(
            goal.as_str().is_some_and(|s| !s.trim().is_empty())
                || goal.as_object().is_some_and(|o| !o.is_empty()),
            "全自动规划需要明确目标",
        )?;
        let project =
            crate::standards::current_work_configuration(&catalog.state, &owner.id, &owner.project);
        let data = selection
            .map(|(config, ..)| &config.data)
            .or(project.map(|r| &r.data))
            .unwrap_or(&Value::Null);
        let mut bindings: BTreeMap<Id, Id> = serde_json::from_value(
            data.get("role_agent_bindings")
                .or_else(|| c.payload.get("role_agent_bindings"))
                .cloned()
                .unwrap_or(json!({})),
        )
        .map_err(|e| err("invalid_params", e.to_string()))?;
        let base: Option<WorkflowDefinition> = selection
            .map(|(_, workflow, _)| workflow.decode())
            .transpose()?;
        let role = base
            .as_ref()
            .and_then(|w| w.orchestrator_role_ref.as_deref())
            .or(data["orchestrator_role_ref"].as_str())
            .or(c.payload["orchestrator_role_ref"].as_str());
        let params = json!({"role_ref":role,"agent_ref":role.and_then(|r|bindings.get(r)),"harness_permission_ref":data["harness_permission_ref"],"budget":planning_budget(base.as_ref(), data)});
        let mut controller = controller_definition(
            &catalog.state,
            &owner.project,
            &owner.id,
            None,
            false,
            &params,
            self.project_orchestrator_role(&owner.project)?.as_deref(),
        )?;
        let agent = catalog.state.resolve_agent_with_runtime(
            &controller.agent_revision_id,
            controller.role_runtime_binding.as_ref(),
        )?;
        require_planner(&catalog.state, &agent, Some(&controller.policy))?;
        if selection.is_none() {
            bindings
                .entry(controller.role_ref.clone())
                .or_insert(controller.agent_revision_id.clone());
        }
        require(
            bindings.get(&controller.role_ref) == Some(&controller.agent_revision_id),
            "规划角色与实际项目授权不一致",
        )?;
        crate::discussion_rules::validate_bindings(&rules, &bindings)?;
        // Only grants covering this saved selection constrain the normal
        // planner. An unbound request keeps its free-form compose contract.
        let sampled = if let (Some((_, workflow, _)), Some(selected)) = (selection, project)
            && improvement.is_none()
            && self.collects_delivery(&owner.project, &selected.id, &mut commit)?
        {
            Some(&workflow.id)
        } else {
            None
        };
        let mut stored = record(
            "workflow_plan_request",
            owner.id.clone(),
            owner.scope.clone(),
            "全自动规划请求".into(),
            1,
            None,
            json!({"payload":c.payload,"binding":domain,"sampled_delivery":sampled,"improvement_request":improvement.map(|i|&i.request.id),"command_id":c.command_id,"goal":goal,"owner_revision":owner.owner.revision,"configuration":project.map(|r|&r.id)}),
            true,
        );
        stored.id = format!("workflow-plan-request:{instance}");
        let materials_digest = match selection {
            Some((_, _, inputs)) => configuration_hash(inputs),
            None => {
                require(
                    c.payload
                        .get("inputs")
                        .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())),
                    "未选择执行规范时请在目标中提供资料",
                )?;
                configuration_hash(&json!({}))
            }
        };
        let delivery = improvement.is_some() || sampled.is_some();
        let effective = delivery
            .then(|| crate::standards::work_selection_state(&catalog.state, data, &owner.scope))
            .transpose()?;
        let (compose_contract, compose_catalog) = build_compose_contract(
            effective.as_ref().unwrap_or(&catalog.state),
            owner,
            data,
            &bindings,
            domain,
            selection.map(|(_, w, _)| w),
            &rules,
            delivery,
        )?;
        let workflow_ref = format!("{}:1", generated(&instance));
        let expires_at = now() + controller.policy.timeout_seconds * 3000;
        controller.planning = Some(
            json!({"instance_id":instance,"request_id":stored.id,"request_digest":stored.content_hash,
            "expected_revision":owner.owner.revision,"goal":goal,"materials_digest":materials_digest,
            "rules":rules,"workflow_ref":workflow_ref,
            "compose_contract":compose_contract,"compose_catalog":compose_catalog,
            "source_digest":Value::Null,"catalog_revision":catalog.revision,"authority_digest":planning_digest(&catalog.state,owner),"package":self.planning_package(&owner.project)?,
            "role_agent_bindings":bindings,"role_runtime_bindings":data["role_runtime_bindings"],"planner_role":controller.role_ref,"expires_at":expires_at}),
        );
        commit.witness([ResourceVersion {
            resource: ResourceKey::new("catalog_clock", "configuration"),
            revision: catalog.revision,
        }])?;
        commit.insert_record(&stored)?;
        let controller_id = self.insert_root_controller(&mut commit, controller)?;
        if let Some(launch) = improvement {
            launch.reserve_delivery(&mut commit, &stored, &controller_id, &instance, expires_at)?;
        }
        let mut receipt = record(
            "workflow_planning",
            owner.id.clone(),
            owner.scope.clone(),
            "规划中".into(),
            1,
            None,
            json!({"status":"planning","owner_id":owner.id,"project_id":owner.project,"controller_id":controller_id,"request_id":stored.id}),
            true,
        );
        receipt.id = instance;
        let result = self.store.encode_runtime_record(&receipt)?;
        let result = commit.finish(fingerprint, result)?;
        self.store.restore_runtime_record(&result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_cannot_skip_a_gate_or_swap_the_result_producer() {
        let base:WorkflowDefinition=serde_json::from_value(json!({"schema_version":6,"steps":[
            {"stage":"s","key":"check","name":"Check","confirmation":"human","executor":{"type":"agent","role_ref":"review:1"}},
            {"stage":"s","key":"deliver","name":"Deliver","dependencies":["check"],"executor":{"type":"tool","tool_ref":"merge:1"}}
        ],"outputs":{"result":{"step":"deliver","port":"result"}}})).unwrap();
        validate_delivery_plan(&base, &base).unwrap();
        for edit in 0..5 {
            let mut changed = base.clone();
            match edit {
                0 => {
                    changed.steps.remove(0);
                }
                1 => changed.steps[0].confirmation = ConfirmationPolicy::Automatic,
                2 => changed.steps[1].dependencies.clear(),
                3 => changed.steps[1].executor = changed.steps[0].executor.clone(),
                _ => changed.outputs.get_mut("result").unwrap().pointer = "/other".into(),
            }
            assert!(validate_delivery_plan(&base, &changed).is_err());
        }
    }

    #[test]
    fn a_gate_keeps_the_platform_results_it_judges() {
        let step = |key: &str, executor: Value, inputs: Value| json!({"stage":"s","key":key,"name":key,"executor":executor,"inputs":inputs});
        let from = |step: &str| json!({"type":"source","source":{"step":step,"port":"result"}});
        let tool = json!({"type":"tool","tool_ref":"build:1"});
        let agent = json!({"type":"agent","role_ref":"tester:1"});
        let plan = |steps: Value| -> WorkflowDefinition {
            serde_json::from_value(json!({"schema_version":6,"steps":steps,
                "outputs":{"result":{"step":"accept","port":"result"}}}))
            .unwrap()
        };
        let base = plan(json!([
            step("split", tool.clone(), json!({})),
            step("build", tool.clone(), json!({"tasks":from("split")})),
            step("accept", agent.clone(), json!({"candidate":from("build")})),
        ]));
        // A step no gate reads may go, and the plan may name the input as it likes.
        let smaller = plan(json!([
            step("build", tool, json!({})),
            step("accept", agent.clone(), json!({"built":from("build")})),
        ]));
        validate_delivery_plan(&base, &smaller).unwrap();
        let hollow = plan(json!([step("accept", agent, json!({}))]));
        let refused = validate_delivery_plan(&base, &hollow).unwrap_err();
        assert!(refused.message.contains("平台步骤 build"), "{refused:?}");
    }

    /// The flow another request had generated meanwhile, or the definitions a new version of the
    /// platform brought, are no reason to refuse a plan. What the project decides is.
    #[test]
    fn a_plan_outlives_new_definitions_but_not_a_new_decision_of_the_project() {
        let key = crate::concurrency::ResourceKey::new("governance", "feature");
        let owner = WorkOwnerFacts {
            id: "feature".into(),
            owner: ResourceSnapshot {
                resource: key,
                revision: 1,
                value: None,
            },
            project: "p".into(),
            material: MaterialOwner::Project { id: "p".into() },
            scope: Scope::project("p"),
            read_set: Default::default(),
            parent: None,
        };
        let row = |kind: &str, id: &str, scope: Scope, version: u64| {
            record(
                kind,
                id.into(),
                scope,
                id.into(),
                version,
                None,
                json!({"v":version}),
                true,
            )
        };
        let mut state = ProjectState::default();
        state
            .governance
            .push(row("project_configuration", "p", Scope::project("p"), 1));
        let taken_on = planning_digest(&state, &owner);
        for (kind, scope) in [
            ("workflow", Scope::project("p")),
            ("agent", Scope::global()),
            ("skill", Scope::global()),
            ("permission_binding", Scope::global()),
            ("permission_assignment", Scope::global()),
        ] {
            state.governance.push(row(kind, "new", scope, 1));
        }
        assert_eq!(planning_digest(&state, &owner), taken_on);
        let mut assigned = state.clone();
        assigned.governance.push(row(
            "permission_assignment",
            "grant",
            Scope::project("p"),
            1,
        ));
        assert_ne!(planning_digest(&assigned, &owner), taken_on);
        state
            .governance
            .push(row("project_configuration", "p", Scope::project("p"), 2));
        assert_ne!(planning_digest(&state, &owner), taken_on);
    }

    #[test]
    fn a_renewed_planning_request_allows_what_its_workflows_grant_now() {
        let mut state = ProjectState::default();
        let child = json!({"schema_version":6,"orchestrator_role_ref":"role:1",
            "stages":[{"key":"do","name":"Do"}],
            "steps":[{"key":"build","name":"Build","stage":"do",
                "executor":{"type":"agent","role_ref":"role:1"},
                "harness_permission_ref":"builtin-permission-harness-full-access:2","sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
                "outputs":{"result":{"delivery_ref":"note:1"}}}],
            "outputs":{"result":{"step":"build","port":"result"}}});
        let workflow = record(
            "workflow",
            "child".into(),
            Scope::global(),
            "Child".into(),
            1,
            None,
            child,
            true,
        );
        let reference = workflow.id.clone();
        state.governance.push(workflow);
        for source in [
            include_str!(
                "../../../../../kernel/core/permissions/profiles/builtin-permission-harness-full-access-v2.json"
            ),
            include_str!(
                "../../../../../kernel/core/permissions/profiles/builtin-permission-sandbox-full-access-v2.json"
            ),
        ] {
            let source: Value = serde_json::from_str(source).unwrap();
            state.governance.push(record(
                "permission_profile",
                source["identity"].as_str().unwrap().into(),
                Scope::global(),
                "Full access".into(),
                2,
                None,
                source["data"].clone(),
                true,
            ));
        }
        let request = json!({"goal":"g","compose_contract":{"allowed_workflows":[reference,"retired:1"],
            "allowed_harness_permissions":["read:1"],"default_harness_permission":"read:1"}});

        let renewed = renewed_planning(&state, &request).unwrap();
        let contract = &renewed["compose_contract"];
        assert_eq!(
            contract["allowed_harness_permissions"],
            json!(["builtin-permission-harness-full-access:2", "read:1"])
        );
        assert_eq!(
            contract["allowed_sandbox_permissions"],
            json!(["builtin-permission-sandbox-full-access:2"])
        );
        assert_eq!(contract["default_harness_permission"], "read:1");
        assert_eq!(renewed["goal"], "g");
        // A request without a contract is handed on as it is.
        let plain = json!({"goal":"g"});
        assert_eq!(renewed_planning(&state, &plain).unwrap(), plain);
    }
}
