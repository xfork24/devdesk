//! A platform action's actual, finite authorization facts and original updates.
use crate::{
    concurrency::*,
    governance::record,
    material_commands::stable_object_id,
    workflow_resources::{WorkflowResources, version},
    *,
};

crate::handler_registrations! {
    /// Kernel handlers planned here; the Host's project service runs the first five.
    pub(crate) const HANDLERS = [
        "material.process" => HandlerContract::project_write(&[ToolCategory::DataPlane]).with(
            ToolSemantics {
                replayed_by_receipt: true,
                ..ToolSemantics::read_only_operations(
                    &[
                        "inspect",
                        "preview",
                        "workbook_read",
                        "ocr_options",
                        "document_capabilities",
                        "pdf_read",
                        "sheet_read",
                        "word_read",
                        "image_info",
                        "layout",
                        "extract",
                        // A selected OCR profile can invoke a billable provider.
                        "recognize",
                    ],
                    Some("ocr"),
                )
            },
        ),
        "workflow.delegation.offer" => HandlerContract::project_write(&[ToolCategory::WorkflowStep]),
        "query.workflow_delegation" => HandlerContract::pure(&[ToolCategory::WorkflowStep]),
        "workflow.delegation.withdraw" => HandlerContract::project_write(&[ToolCategory::WorkflowStep]),
        "package.prepare" => HandlerContract::project_write(&[ToolCategory::WorkflowStep]),
        "package.release" => HandlerContract::project_write(&[ToolCategory::WorkflowStep]),
        "materials.capture" => HandlerContract::pure(&[ToolCategory::DataPlane]),
        "entities.create" => HandlerContract::project_write(&[ToolCategory::DataPlane]),
        "entities.patch" => HandlerContract::project_write(&[ToolCategory::DataPlane]),
    ];
}

/// Plans one kernel handler inside a workflow step.
type KernelPlanner = fn(
    &Engine,
    &PlatformToolRequest,
    &WorkflowResources,
    &mut PlatformPlan,
) -> Result<PlatformAction>;

/// The kernel handlers a workflow step plans itself, by handler id. Any other handler belongs
/// to a registered extension.
const KERNEL_PLANNERS: &[(&str, KernelPlanner)] = &[
    ("material.process", plan_project_service),
    ("workflow.delegation.offer", plan_project_service),
    ("query.workflow_delegation", plan_project_service),
    ("workflow.delegation.withdraw", plan_project_service),
    ("package.prepare", plan_project_service),
    ("package.release", plan_project_service),
    ("materials.capture", plan_capture),
    ("entities.create", plan_entities_create),
    ("entities.patch", plan_entities_patch),
    ("configuration.catalog", plan_configuration_read),
    ("configuration.read", plan_configuration_read),
    ("spec.lint", plan_lint),
    ("workflow.outputs.read", plan_outputs),
];

fn kernel_planner(handler: &str) -> Option<KernelPlanner> {
    KERNEL_PLANNERS
        .iter()
        .find(|(id, _)| *id == handler)
        .map(|(_, planner)| *planner)
}

fn plan_project_service(
    _: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    _: &mut PlatformPlan,
) -> Result<PlatformAction> {
    let mut selected = request.clone();
    if request.definition.handler_id() == "material.process"
        && let Some(items) = selected.arguments["materials"].as_array_mut()
        && items.iter().any(|v| v.get("ref").is_some())
    {
        require(
            request.definition.input_schema["properties"]["materials"]["items"]["properties"]["ref"]
                .is_object()
                && request
                    .caller
                    .as_ref()
                    .is_some_and(|c| c.execution_id == resources.execution.id)
                && request.project_id == resources.instance.project_id
                && request.arguments["operation"] != "render",
            "本次调用不支持材料短引用",
        )?;
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.node_id == resources.execution.node_id)
            .ok_or_else(|| err("storage", "缺少材料作用域"))?;
        let choices = crate::configured_runtime::material_choices(
            &resources.instance,
            step,
            &resources.execution,
        );
        expand_materials(items, &choices)?;
    }
    Ok(PlatformAction::ProjectService {
        request: Box::new(selected),
    })
}

fn expand_materials(
    items: &mut [Value],
    choices: &std::collections::BTreeMap<String, Value>,
) -> Result<()> {
    let expanded=items.iter().enumerate().map(|(index,item)|{
        item.as_object().filter(|obj|obj.len()==1).and_then(|obj|obj.get("ref")).and_then(Value::as_str)
            .and_then(|key|choices.get(key)).cloned()
            .ok_or_else(||err("invalid_params",format!("materials[{index}].ref 无效，请只使用本步骤 available_materials 提供的 ref，不混用其他字段")))
    }).collect::<Result<Vec<_>>>()?;
    items.clone_from_slice(&expanded);
    Ok(())
}

#[test]
fn material_selection_is_ordered_scoped_and_atomic() {
    let choices =
        std::collections::BTreeMap::from([("a".into(), json!(1)), ("b".into(), json!(2))]);
    let mut ok = [json!({"ref":"b"}), json!({"ref":"a"})];
    expand_materials(&mut ok, &choices).unwrap();
    assert_eq!(ok, [json!(2), json!(1)]);
    for invalid in [
        json!({"ref":"foreign"}),
        json!({"ref":"a","regions":[]}),
        json!({"material_id":"id"}),
    ] {
        let mut bad = [json!({"ref":"a"}), invalid];
        let original = bad.clone();
        assert!(expand_materials(&mut bad, &choices).is_err());
        assert_eq!(bad, original);
    }
}

fn plan_capture(
    _: &Engine,
    request: &PlatformToolRequest,
    _: &WorkflowResources,
    _: &mut PlatformPlan,
) -> Result<PlatformAction> {
    Ok(PlatformAction::Value(
        json!({"inputs":request.arguments,"captured_at":now(),"operation_id":request.execution_id}),
    ))
}

fn plan_entities_create(
    engine: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    plan: &mut PlatformPlan,
) -> Result<PlatformAction> {
    let (value, reads, changes) = engine.native_platform_entities_create(request, resources)?;
    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
    plan.changes = changes;
    Ok(PlatformAction::Value(value))
}

fn plan_entities_patch(
    engine: &Engine,
    request: &PlatformToolRequest,
    _: &WorkflowResources,
    plan: &mut PlatformPlan,
) -> Result<PlatformAction> {
    let (value, reads, changes) = engine.native_platform_entities_patch(request)?;
    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
    plan.changes = changes;
    Ok(PlatformAction::Value(value))
}

/// Use the executing project's definition snapshot, never the general record store.
/// A tool argument cannot select a project or read a finding/session by guessing its ID.
fn plan_configuration_read(
    engine: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    _: &mut PlatformPlan,
) -> Result<PlatformAction> {
    require(
        request.project_id == resources.instance.project_id
            && request.arguments.get("project_id").is_none(),
        "配置查询只能读取当前工作流项目",
    )?;
    let catalog = engine.store.configuration_snapshot()?;
    let method = request.definition.handler_id();
    if method == "configuration.read" {
        let id = text(&request.arguments, "id")?;
        require(
            catalog
                .state
                .governance
                .iter()
                .any(|r| r.id == id && r.is_definition()),
            "只能读取当前项目的配置定义",
        )?;
    }
    Ok(PlatformAction::Value(read_project_knowledge(
        &catalog.state,
        engine.artifacts.as_ref(),
        Value::Null,
        method,
        &request.project_id,
        &request.arguments,
    )?))
}

fn plan_lint(
    engine: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    plan: &mut PlatformPlan,
) -> Result<PlatformAction> {
    let (value, reads) = engine.native_platform_lint(request, resources)?;
    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
    Ok(PlatformAction::Value(value))
}

fn plan_outputs(
    engine: &Engine,
    request: &PlatformToolRequest,
    resources: &WorkflowResources,
    plan: &mut PlatformPlan,
) -> Result<PlatformAction> {
    let (value, reads) = engine.native_platform_outputs(request, resources)?;
    plan.basis = plan.basis.merge(reads.versions().iter().cloned())?;
    Ok(PlatformAction::Value(value))
}

#[derive(Clone, Serialize, Deserialize)]
pub enum PlatformAction {
    /// A registered Host operation receives only the already-authorized, frozen request.
    ProjectService {
        request: Box<PlatformToolRequest>,
    },
    Value(Value),
    DomainRead {
        project: Id,
        handler: String,
        input: Value,
    },
    Extension {
        extension_id: String,
        handler: String,
        request: Box<PlatformToolRequest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extension_revision: Option<String>,
        plan: Value,
    },
    EngineExtension {
        extension_id: String,
        handler: String,
        #[serde(default)]
        read_only: bool,
        #[serde(default)]
        staged: bool,
        plan: Value,
    },
}

/// The error of a finished call, with the effect the call's own record proves. The record says
/// whether a writer was ever granted; an error that names no effect must not be read as an
/// unknown one, or a step that changed nothing waits for a check nobody can answer.
pub(crate) fn settled_error(mut error: Error, remote_effect: &Value) -> Error {
    if *remote_effect == "not_applied"
        && error.execution_failure.is_none()
        && error.code != "needs_reconciliation"
    {
        error.execution_failure = Some(ExecutionFailureDisposition {
            kind: if crate::step_sessions::deterministic(&error.code, false) {
                ExecutionFailureKind::Business
            } else {
                ExecutionFailureKind::Technical
            },
            effect: ExecutionFailureEffect::NotApplied,
        });
    }
    error
}

/// Why a call failed, wherever its record keeps the reason: a platform call in `error`, a tool
/// refused before it started in `local_rejection`, a finished tool in its receipt.
pub(crate) fn call_error(data: &Value) -> Error {
    let reason = [
        &data["error"],
        &data["local_rejection"],
        &data["receipt"]["error"],
    ]
    .into_iter()
    .find(|reason| !reason.is_null())
    .unwrap_or(&Value::Null);
    let error = serde_json::from_value::<Error>(reason.clone()).unwrap_or_else(|_| {
        err(
            reason["code"].as_str().unwrap_or("execution_failed"),
            crate::workflow_evaluation::failure_message(reason, "实际工具执行失败"),
        )
    });
    settled_error(error, &data["remote_effect"])
}

/// A fact the kernel seals for a verifier: the accepted result of one step, bound to that
/// step's execution and, when there is one, to the platform call or the Human decision behind
/// it. A package describes the same shape in the input Schema of its verifier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvidenceFact {
    pub step: String,
    pub execution_id: Id,
    pub input_digest: String,
    pub output_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_confirmation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_acknowledgements: Option<Value>,
    /// A manager's decision under a silent grant. Never present together with a person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate_confirmation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate_decision: Option<Value>,
    /// Exceptions a person signed to a refused review: of this step, or of one it depends
    /// on. Keyed by review step. The refused result stays as it is.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub human_exceptions: std::collections::BTreeMap<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DomainEvidenceCheck {
    pub handler: Id,
    pub input: Value,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PlatformPlan {
    /// One verifier call per contract that guards the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domain_checks: Vec<DomainEvidenceCheck>,
    pub action: PlatformAction,
    pub basis: ReadSet,
    pub changes: Vec<ResourceChange>,
    pub head: Option<ResourceSnapshot>,
    pub fence: Option<ConfigurationRecord>,
    pub permit: Option<WorkflowActionPermit>,
}

pub fn one(store: &dyn ProjectStore, kind: &str, id: &str) -> Result<ResourceSnapshot> {
    let key = ResourceKey::new(kind, id);
    let mut rows = store.read_resources(std::slice::from_ref(&key))?;
    require(
        rows.len() == 1 && rows[0].resource == key,
        "平台资源读取身份不符",
    )?;
    Ok(rows.remove(0))
}

pub fn restored(engine: &Engine, row: &ResourceSnapshot) -> Result<ConfigurationRecord> {
    serde_json::from_value(
        engine.store.restore_runtime_record(
            row.value
                .as_ref()
                .ok_or_else(|| err("not_found", "原平台事实缺失"))?,
        )?,
    )
    .map_err(|e| err("storage", e.to_string()))
}

impl Engine {
    pub fn platform_receipt_proof(
        &self,
        root: &str,
        handler: &str,
        receipt: &Value,
    ) -> Result<ResourceVersion> {
        let proof = one(
            self.store.as_ref(),
            "platform_receipt",
            &json!([root, handler, configuration_hash(receipt)]).to_string(),
        )?;
        let row = proof
            .value
            .as_ref()
            .ok_or_else(|| err("scope_violation", "参数缺少该流程根的真实平台回执"))?;
        require(
            row["type"] == "platform_call"
                && row["data"]["receipt"] == *receipt
                && row["data"]["status"] == "succeeded"
                && row["data"]["root_instance_id"] == root
                && row["data"]["handler"] == handler,
            "平台回执字面事实不符",
        )?;
        Ok(version(&proof))
    }

    pub(crate) fn prepare_platform_plan(
        &self,
        request: &PlatformToolRequest,
    ) -> Result<PlatformPlan> {
        if request.definition.implementation == "platform"
            && let Some(domain) = &self.domain_reader
            && let Some(group) = extensions::group_of_handler(request.definition.handler_id())
        {
            let mut enabled = false;
            for reference in group.references() {
                if domain.extension_enabled(&request.project_id, &reference)? {
                    enabled = true;
                    break;
                }
            }
            if !enabled {
                return Err(err(
                    "extension_unavailable",
                    format!("当前项目未启用平台处理器所属的扩展组 {}", group.reference()),
                ));
            }
        }
        let resources = WorkflowResources::read(
            self.store.as_ref(),
            &request.instance_id,
            request.step_execution_id(),
        )?;
        require(
            resources.instance.owner_id == request.owner_id
                && resources.instance.project_id == request.project_id,
            "平台原工作归属不符",
        )?;
        let mut plan = PlatformPlan {
            domain_checks: Vec::new(),
            action: PlatformAction::Value(Value::Null),
            basis: resources.reads.clone(),
            changes: vec![],
            head: None,
            fence: None,
            permit: None,
        };
        let p = &request.arguments;
        let operation = request
            .runtime
            .as_ref()
            .map(|r| r.operation_id.clone())
            .unwrap_or(stable_object_id(
                self.store.as_ref(),
                &request.execution_id,
                "platform-effect",
            )?);
        // A domain tool is one handler of the active package; the arguments are its input.
        if request.definition.implementation == "domain" {
            plan.action = PlatformAction::DomainRead {
                project: request.project_id.clone(),
                handler: request
                    .definition
                    .handler
                    .clone()
                    .ok_or_else(|| err("invalid_configuration", "领域工具缺少处理器"))?,
                input: p.clone(),
            };
        } else {
            let handler = request.definition.handler_id();
            plan.action = if let Some(planner) = kernel_planner(handler) {
                planner(self, request, &resources, &mut plan)?
            } else {
                let mut prepared_action = None;
                for ext in crate::registered_engine_extensions() {
                    if let Some(action) =
                        ext.prepare_platform_plan(self, request, &resources, &operation, &mut plan)?
                    {
                        prepared_action = Some(action);
                        break;
                    }
                }
                if let Some(action) = prepared_action {
                    action
                } else if let Some(ext) = crate::extension_for_handler(handler) {
                    let ctx = crate::ExtensionContext {
                        materials: Some(self),
                        store: self.store.as_ref(),
                        artifacts: self.artifacts.as_ref(),
                        domain_reader: self.domain_reader.as_deref(),
                        project_id: Some(&request.project_id),
                        host_root: None,
                    };
                    let prepared = ext.prepare_tool(&ctx, request)?;
                    if !prepared.read_set.versions().is_empty() {
                        plan.basis = plan
                            .basis
                            .merge(prepared.read_set.versions().iter().cloned())?;
                    }
                    plan.changes.extend(prepared.changes);
                    PlatformAction::Extension {
                        extension_id: ext.id().to_owned(),
                        handler: handler.to_owned(),
                        request: Box::new(request.clone()),
                        extension_revision: ext.execution_revision().map(str::to_owned),
                        plan: prepared.plan,
                    }
                } else {
                    return Err(err("unsupported", "平台执行工具未声明该处理器"));
                }
            };
        }
        // Evidence the workflow declares for this operation, skipping any contract
        // check already prepared with extension-specific platform context.
        let operation = request.definition.qualified_name.as_str();
        for (contract, binding) in &resources.instance.plan.document.operation_evidence {
            if !binding.checks.contains_key(operation)
                || plan.domain_checks.iter().any(|check| {
                    check.handler == binding.verifier
                        && check.input["contract"] == *contract
                        && check.input["operation"] == operation
                })
            {
                continue;
            }
            let check =
                self.prepare_operation_evidence(contract, binding, request, &resources, &mut plan)?;
            plan.domain_checks.push(check);
        }
        if let Some(head) = &plan.head {
            require(head.value.is_some(), "代码头尚未登记")?;
            plan.basis = plan.basis.merge([version(head)])?;
        }
        Ok(plan)
    }

    pub fn platform_plan_fence(
        &self,
        plan: &mut PlatformPlan,
        request: &PlatformToolRequest,
        workspace_path: &str,
    ) -> Result<()> {
        let writers = one(
            self.store.as_ref(),
            "conversation_writers",
            &request.project_id,
        )?;
        if !writers
            .value
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| !rows.iter().any(|w| w["workspace_path"] == workspace_path))
        {
            return Err(err(
                "resource_pending",
                "目标工作空间仍有活动写者或未核对的外部操作",
            ));
        }
        plan.basis = plan.basis.merge([version(&writers)])?;
        let mut fence = record(
            "platform_workspace_fence",
            request.execution_id.clone(),
            Scope::project(&request.project_id),
            "平台工作空间操作资格".into(),
            1,
            None,
            json!({"status":"active","workspace_path":workspace_path,"call_id":request.execution_id,"origin":"kernel_platform"}),
            false,
        );
        fence.id = format!("platform-workspace-fence:{}", request.execution_id);
        plan.fence = Some(fence);
        Ok(())
    }
}

#[cfg(test)]
mod call_error_tests {
    use super::*;

    fn effect(error: &Error) -> Option<ExecutionFailureEffect> {
        error
            .execution_failure
            .as_ref()
            .map(|failure| failure.effect)
    }

    #[test]
    fn a_failed_tool_keeps_its_own_reason_and_the_effect_on_its_record() {
        for data in [
            json!({"remote_effect":"not_applied","error":{"code":"not_found","message":"没有这个文件"}}),
            json!({"remote_effect":"not_applied","local_rejection":{"code":"not_found","message":"没有这个文件"}}),
            json!({"remote_effect":"not_applied","receipt":{"error":{"code":"not_found","message":"没有这个文件"}}}),
        ] {
            let error = call_error(&data);
            assert_eq!(
                (error.code.as_str(), error.message.as_str()),
                ("not_found", "没有这个文件"),
                "{data}"
            );
            assert_eq!(
                effect(&error),
                Some(ExecutionFailureEffect::NotApplied),
                "{data}"
            );
        }
    }

    #[test]
    fn an_effect_the_record_cannot_prove_stays_unknown() {
        for remote in [json!("unknown"), json!("applied"), Value::Null] {
            let error = call_error(&json!({"remote_effect":remote,"receipt":{"error":"连接中断"}}));
            assert_eq!(error.message, "连接中断");
            assert_eq!(effect(&error), None, "{remote}");
        }
        let pending = err("needs_reconciliation", "等待核对");
        assert_eq!(effect(&settled_error(pending, &json!("not_applied"))), None);
    }
}
