//! Frozen instance plans and bounded control reads.
use crate::{governance::record, *};
/// Capture the instance's exact contract as an execution record.
pub(crate) fn freeze_plan_record(
    instance: &mut ConfiguredWorkflowInstance,
    scope: &Scope,
    reason: &str,
) -> Result<ConfigurationRecord> {
    require(
        instance.plan.workflow_revision_id == instance.workflow_ref,
        "运行计划的 Workflow 与实例引用不一致",
    )?;
    instance.human_governance |= instance
        .plan
        .document
        .steps
        .iter()
        .any(|step| step.confirmation == ConfirmationPolicy::Human);
    instance
        .plan
        .document
        .assign_node_ids(&instance.workflow_ref);
    // Execution amendments live in the immutable instance plan, not the source catalog.
    let plan = record(
        "workflow_plan_revision",
        instance.root_instance_id.clone(),
        scope.clone(),
        reason.into(),
        1,
        None,
        json!({"owner_id":instance.owner_id,"user_request":instance.user_request,"human_governance":instance.human_governance,"standard_ref":instance.plan.standard_ref,"workflow_ref":instance.plan.workflow_revision_id,"work_configuration_ref":instance.plan.work_configuration_ref,"instance_id":instance.steps.first().map(|e|&e.workflow_instance_id),"plan":instance.plan,"inputs":instance.inputs,"role_agent_bindings":instance.role_agent_bindings,
            "parent_revision_id":if instance.active_plan_revision_id.is_empty(){None}else{Some(&instance.active_plan_revision_id)},"reason":reason}),
        true,
    );
    instance.active_plan_revision_id = plan.id.clone();
    for execution in &mut instance.steps {
        if execution.plan_revision_id.is_empty()
            && let Some(step) = instance
                .plan
                .document
                .steps
                .iter()
                .find(|s| s.key == execution.step)
        {
            execution.plan_revision_id = plan.id.clone();
            execution.node_id = step.node_id.clone();
            execution.contract_digest = configuration_hash(step);
        }
    }
    Ok(plan)
}

pub fn read_chunk(value: &Value, p: &Value) -> Result<Value> {
    let digest = configuration_hash(value);
    if let Some(expected) = p["value_digest"].as_str() {
        require(expected == digest, "读取快照已变化，请重新读取")?;
    }
    let body = value.to_string();
    let mut offset = (p["offset"].as_u64().unwrap_or(0) as usize).min(body.len());
    while !body.is_char_boundary(offset) {
        offset -= 1;
    }
    let budget = p["max_bytes"].as_u64().unwrap_or(16384).clamp(1024, 65536) as usize;
    let mut end = (offset + budget).min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    Ok(
        json!({"value_digest":digest,"value_chunk":&body[offset..end],"offset":offset,"next_offset":if end<body.len(){Some(end)}else{None},"total_bytes":body.len()}),
    )
}

impl Engine {
    pub(crate) fn workflow_control_query(&self, method: &str, p: &Value) -> Option<Result<Value>> {
        if method == "workflow.rework.preview" {
            return Some(self.preview_native_rework(p));
        }
        if method == "workflow.change.preview" || method == "query.workflow_change_preview" {
            return Some(self.preview_native_workflow_change(p));
        }
        if ![
            "workflow.inspect",
            "query.workflow_control",
            "workflow.outputs.read",
            "workflow.events.read",
            "workflow.execution.inspect",
        ]
        .contains(&method)
        {
            return None;
        }
        if method == "workflow.inspect" && p["decision_ref"].is_null() && p["view"].is_string() {
            return Some(self.bounded_workflow_inspect(p));
        }
        Some(self.native_workflow_control_query(method, p))
    }

    fn bounded_workflow_inspect(&self, p: &Value) -> Result<Value> {
        let mut query = p.clone();
        let requested_limit = p["limit"].as_u64().unwrap_or(4).clamp(1, 64);
        let mut limit = requested_limit;
        let view = p["view"].as_str().unwrap_or("summary");
        loop {
            query["limit"] = json!(limit);
            let mut page = self.native_workflow_control_query("workflow.inspect", &query)?;
            // A rework checkpoint can carry a complete runtime binding. The
            // overview needs the execution and its recovery status, not that
            // repeated checkpoint payload in both step projections.
            for step in page["steps"].as_array_mut().into_iter().flatten() {
                if let Some(execution) = step["execution"].as_object_mut()
                    && execution
                        .remove("rework_workspace")
                        .is_some_and(|v| !v.is_null())
                {
                    execution.insert("rework_workspace_omitted".into(), json!(true));
                }
            }
            for step in page["runtime"]["steps"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if let Some(execution) = step.as_object_mut()
                    && execution
                        .remove("rework_workspace")
                        .is_some_and(|v| !v.is_null())
                {
                    execution.insert("rework_workspace_omitted".into(), json!(true));
                }
            }
            let instance = &page["record"]["id"];
            let next_arguments = |next_offset: &Value| {
                next_offset.as_u64().map(|offset| {
                    json!({"instance_id":instance,"view":view,"offset":offset,"limit":limit})
                })
            };
            let next_steps = next_arguments(&page["page"]["next_offset"]);
            let next_children = next_arguments(&page["children_page"]["next_offset"]);
            page["page"]["next_arguments"] = json!(next_steps);
            page["children_page"]["next_arguments"] = json!(next_children);
            page["page"]["guidance"] = json!(
                "翻页请直接使用 next_arguments。当前页已经返回，同一状态下无需重复查询相同参数。若需要某个步骤的完整合同或输入，使用 workflow.execution.inspect 的 part=contract 或 part=inputs。"
            );
            if limit < requested_limit {
                page["page"]["requested_limit"] = json!(requested_limit);
                page["page"]["limit_reason"] = json!("按响应大小缩小了本页");
            }
            // Leave room for manager receipt metadata within its 256 KiB budget.
            if page.to_string().len() <= 255 * 1024 {
                return Ok(page);
            }
            if limit == 1 {
                let instance_id = page["record"]["id"].as_str().unwrap_or_default();
                let execution_id = &page["steps"][0]["execution"]["id"];
                let summary = (view == "full").then(|| {
                    json!({"instance_id":instance_id,"view":"summary","offset":p["offset"].as_u64().unwrap_or(0),"limit":1})
                });
                let step = execution_id.as_str().map(
                    |id| json!({"instance_id":instance_id,"execution_id":id,"part":"contract"}),
                );
                return Err(err("inspection_page_too_large",
                    "单页仍超过响应上限。请改用回执中给出的摘要页或单步骤读取参数。相同参数重试不会缩小响应。")
                    .with_context("workflow.inspect",json!({"summary_arguments":summary,"execution_inspect_arguments":step})));
            }
            limit /= 2;
        }
    }
}
/// Read exact immutable outputs within a Workflow root without activating it.
pub fn read_workflow_outputs(
    s: &ProjectState,
    instance: &ConfiguredWorkflowInstance,
    p: &Value,
) -> Result<Value> {
    let ids: Vec<String> = serde_json::from_value(p.get("ids").cloned().unwrap_or(json!([])))
        .map_err(|e| err("invalid_params", e.to_string()))?;
    require(ids.len() <= 100, "最多读取 100 项产物")?;
    let mut out = vec![];
    let count = ids.len().max(1);
    for id in ids {
        let r = s.configuration(&id)?;
        let same_root = if r.r#type == "typed_material" {
            r.data["root_instance_id"] == instance.root_instance_id
        } else {
            s.governance.iter().any(|owner| {
                owner.r#type == "workflow_instance"
                    && owner.data["root_instance_id"] == instance.root_instance_id
                    && owner.data["steps"].as_array().is_some_and(|steps| {
                        steps.iter().any(|e| e["id"] == r.data["execution_id"])
                    })
            }) || s.governance.iter().any(|e| {
                e.r#type == "workflow_execution_history"
                    && e.data["id"] == r.data["execution_id"]
                    && s.configuration(e.data["workflow_instance_id"].as_str().unwrap_or(""))
                        .is_ok_and(|owner| {
                            owner.data["root_instance_id"] == instance.root_instance_id
                        })
            })
        };
        require(
            r.scope.project_id() == Some(instance.project_id.as_str())
                && same_root
                && ["workflow_output", "typed_material"].contains(&r.r#type.as_str()),
            "产物不属于当前流程",
        )?;
        let value = r.data["value"]
            .pointer(p["pointer"].as_str().unwrap_or(""))
            .ok_or_else(|| err("invalid_params", "产物字段不存在"))?;
        let serialized = serde_json::to_string(value).unwrap();
        let budget = p["max_bytes"].as_u64().unwrap_or(16384).clamp(1024, 65536) as usize / count;
        let mut offset = (p["offset"].as_u64().unwrap_or(0) as usize).min(serialized.len());
        while !serialized.is_char_boundary(offset) {
            offset -= 1;
        }
        if serialized.len() > budget || offset > 0 {
            let mut end = (offset + budget).min(serialized.len());
            while !serialized.is_char_boundary(end) {
                end -= 1;
            }
            let mut data = r.data.clone();
            data.as_object_mut().unwrap().remove("value");
            out.push(json!({"id":r.id,"data":data,"value_chunk":&serialized[offset..end],"offset":offset,"next_offset":if end<serialized.len(){Some(end)}else{None},"total_bytes":serialized.len()}));
        } else {
            let mut scoped = json!(r);
            scoped["data"]["value"] = value.clone();
            out.push(scoped);
        }
    }
    Ok(json!({"outputs":out}))
}

#[cfg(test)]
mod freeze_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn plan_changes_keep_the_workflow_source_and_record_their_reasons() {
        let scope = Scope::project("project");
        let document: WorkflowDefinition = serde_json::from_value(json!({"schema_version":6,
            "stages":[{"key":"work","name":"Work"}],
            "steps":[{"key":"ready","name":"Ready","stage":"work","executor":{"type":"control"}}]}))
        .unwrap();
        let base = record(
            "workflow",
            "workflow".into(),
            scope.clone(),
            "Draft".into(),
            1,
            None,
            json!(document),
            true,
        );
        let plan = ConfiguredWorkflowPlan {
            workflow_revision_id: base.id.clone(),
            standard_ref: None,
            work_configuration_ref: None,
            harness_permission_ref: None,
            base_workflow_ref: None,
            document_override: true,
            document,
            role_runtime_bindings: BTreeMap::new(),
            roles: BTreeMap::new(),
            definitions: BTreeMap::from([(base.id.clone(), base.clone())]),
            permission_locks: BTreeMap::new(),
            execution_selection: ExecutionPermissionSelection {
                sandbox_ref: "sandbox:1".into(),
                harness: PermissionSelection::FollowTarget,
                sandbox: PermissionSelection::FollowTarget,
            },
            tool_bindings: BTreeMap::new(),
            integration_locks: BTreeMap::new(),
            specification_view: vec![],
        };
        let initial = ConfiguredWorkflowInstance {
            active_plan_revision_id: String::new(),
            control_version: 1,
            schema_version: 6,
            owner_id: "task".into(),
            workflow_ref: base.id.clone(),
            project_id: "project".into(),
            plan,
            role_agent_bindings: BTreeMap::new(),
            inputs: BTreeMap::new(),
            input_origins: BTreeMap::new(),
            user_request: Value::Null,
            human_governance: false,
            steps: vec![],
            status: StepExecutionStatus::Running,
            paused: false,
            parent_execution_id: None,
            root_instance_id: "root".into(),
            cancel_requested: false,
        };
        let mut first = initial.clone();
        let first_plan = freeze_plan_record(&mut first, &scope, "First task repair").unwrap();
        let mut second = initial;
        let second_plan = freeze_plan_record(&mut second, &scope, "Second task repair").unwrap();
        assert_eq!(first.plan.workflow_revision_id, base.id);
        assert_eq!(second.plan.workflow_revision_id, base.id);
        assert_eq!(first.plan.definitions[&base.id], base);
        assert_eq!(second.plan.definitions[&base.id], base);
        assert_eq!(first_plan.data["reason"], "First task repair");
        assert_eq!(second_plan.data["reason"], "Second task repair");
    }
}
