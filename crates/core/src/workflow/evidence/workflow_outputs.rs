//! Output acceptance validates literal producer facts, prepares named files,
//! and seals them outside SQL under the original finite admission plan.
use crate::{
    concurrency::*,
    governance::record,
    platform_facts::{one, restored},
    platform_reads::input_evidence_from_manifest,
    workflow_commits::WorkflowCommit,
    workflow_resources::{WorkflowResources, version},
    *,
};

pub(crate) enum WorkflowOutputProof {
    Agent {
        runtime: Vec<Value>,
    },
    HumanReview {
        decision_id: Id,
    },
    /// The project's own services gave the conclusion; nobody was asked.
    Platform,
    Tool {
        call: Box<ConfigurationRecord>,
        receipt: Value,
    },
    Children {
        ids: Vec<Id>,
        outputs: serde_json::Map<String, Value>,
    },
}

fn output_port_error<'a>(
    outputs: &serde_json::Map<String, Value>,
    declared: impl Iterator<Item = &'a String>,
    agent: bool,
) -> Option<String> {
    if outputs.len() > 64 {
        return Some(format!(
            "outputs 实际有 {} 个输出端口，最多允许 64 个",
            outputs.len()
        ));
    }
    let ports: Vec<_> = declared.collect();
    // A recovered closing brace can leave optional envelope metadata in
    // outputs. Only null placeholders on agent replies carry no information.
    // Declared ports, including names shared with metadata, are checked below.
    let (key, _) = outputs.iter().find(|(key, value)| {
        !ports.contains(key)
            && !(agent && value.is_null() && matches!(key.as_str(), "recovery" | "input_kind"))
    })?;
    // Name the field without including its value or arbitrary long model text.
    let key: String = key.chars().take(96).collect();
    let allowed = ports
        .iter()
        .take(8)
        .map(|name| format!("outputs.{name}"))
        .collect::<Vec<_>>()
        .join("、");
    Some(format!(
        "outputs 下出现未声明端口 {:?}。请核对 JSON 括号层级，将交付字段放在对应端口的对象内。声明端口（最多显示 8 项）为 {}",
        key,
        if allowed.is_empty() { "无" } else { &allowed }
    ))
}

fn validate_pre_red_test_design(next: &Value) -> std::result::Result<(), String> {
    let Some(cases) = next["cases"].as_array() else {
        return Err("缺少非空 cases 数组".into());
    };
    let Some(recipe_files) = next["recipe"]["files"].as_array() else {
        return Err("缺少非空 recipe.files 数组".into());
    };
    if cases.is_empty() || recipe_files.is_empty() {
        return Err("cases 与 recipe.files 均不能为空".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for (idx, case) in cases.iter().enumerate() {
        let Some(id) = case["id"].as_str().filter(|id| !id.trim().is_empty()) else {
            return Err(format!("cases[{idx}] 缺少非空 id"));
        };
        if !ids.insert(id) {
            return Err(format!("cases[{idx}] 的 id「{id}」重复"));
        }
        let Some(files) = case["files"].as_array().filter(|f| !f.is_empty()) else {
            return Err(format!("用例「{id}」缺少非空 files 列表"));
        };
        for file in files {
            if !recipe_files.contains(file) {
                return Err(format!("用例「{id}」的文件 {} 不在 recipe.files 中", file));
            }
        }
    }
    Ok(())
}

/// The acceptance items the added cases may refer to. A task record keeps them in its data,
/// a planned item at its top.
fn frozen_acceptance(task: &Value) -> &Value {
    task.pointer("/data/acceptance")
        .unwrap_or(&task["acceptance"])
}

fn preserves_test_contract(
    previous: &Value,
    next: &Value,
    coverage_acceptance: Option<&Value>,
) -> bool {
    if ["interfaces", "recipe"]
        .iter()
        .any(|key| previous.get(*key) != next.get(*key))
    {
        return false;
    }
    let Some(frozen_acceptance) = coverage_acceptance else {
        return previous.get("cases") == next.get("cases");
    };
    let (Some(original_cases), Some(cases)) =
        (previous["cases"].as_array(), next["cases"].as_array())
    else {
        return false;
    };
    let mut ids = std::collections::BTreeSet::new();
    original_cases.iter().all(|case| cases.contains(case))
        && cases.iter().all(|case| {
            case["id"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty() && ids.insert(id))
                && (original_cases.contains(case) || {
                    case["acceptance"].as_array().is_some_and(|refs| {
                        !refs.is_empty()
                            && refs.iter().all(|reference| {
                                reference.is_string()
                                    && frozen_acceptance
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .any(|accepted| accepted["id"] == *reference)
                            })
                    }) && case["files"].as_array().is_some_and(|files| {
                        !files.is_empty()
                            && files.iter().all(|file| {
                                previous["recipe"]["files"]
                                    .as_array()
                                    .is_some_and(|recipe| recipe.contains(file))
                            })
                    })
                })
        })
}

fn validate_checkpoint_inputs(
    plan: &ConfiguredWorkflowPlan,
    producer: &StepDefinition,
    outputs: &serde_json::Map<String, Value>,
) -> Result<()> {
    for consumer in &plan.document.steps {
        let StepExecutor::Tool {
            tool_ref,
            arguments,
            ..
        } = &consumer.executor
        else {
            continue;
        };
        let Some(InputBinding::Source { source }) = arguments.get("interfaces") else {
            continue;
        };
        if source.step != producer.key
            || !plan.definitions.get(tool_ref).is_some_and(|tool| {
                tool.data["implementation"] == "platform"
                    && crate::handler_registry::stored_definition_semantics(&tool.data)
                        .is_some_and(|s| s.preserves_workspace_continuation)
            })
        {
            continue;
        }
        let Some(output) = outputs.get(&source.port) else {
            continue;
        };
        let interfaces = output.pointer(&source.pointer).ok_or_else(|| {
            err(
                "output_invalid",
                format!(
                    "步骤「{}」需要产物 {}{} 中的接口清单",
                    consumer.name, source.port, source.pointer
                ),
            )
        })?;
        for ext in crate::registered_engine_extensions() {
            ext.validate_step_output_interfaces(interfaces)
                .map_err(|error| {
                    err(
                        "output_invalid",
                        format!(
                            "步骤「{}」无法使用这份接口清单。{}",
                            consumer.name, error.message
                        ),
                    )
                })?;
        }
    }
    Ok(())
}

// Only validated platform receipts may attach immutable object locations.
/// Paths and revisions locate a file. A rename within the same project does
/// not mint a second identity for the same object.
fn bind_source_files(mut manifest: Value, provenance: &Value) -> Result<Value> {
    let Some(sources) = provenance.get("source_files") else {
        return Ok(manifest);
    };
    require(
        provenance["kind"] == "platform",
        "只有平台回执可以证明来源文件",
    )?;
    let sources = sources
        .as_array()
        .ok_or_else(|| err("output_invalid", "来源文件清单无效"))?;
    let project = text(&manifest["owner"], "project_id")?;
    let domain = text(&manifest["owner"], "domain_id")?;
    let files = manifest["files"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "交付缺少文件清单"))?;
    for source in sources {
        let kind = text(source, "kind")?;
        let object = text(source, "object")?;
        let role = text(source, "role")?;
        let path = text(source, "path")?;
        text(source, "revision")?;
        require(
            source["project_id"] == project
                && !source
                    .as_object()
                    .is_some_and(|v| v.contains_key("content"))
                && !path.starts_with('/')
                && !path
                    .split('/')
                    .any(|p| p.is_empty() || matches!(p, "." | "..")),
            "来源文件越界或包含正文",
        )?;
        let id = configuration_hash(&(&project, &kind, &object));
        files.push(json!({"delivery_id":format!("source-file:{id}"),"delivery_ref":"builtin-devdesk-delivery-source:1",
            "revision":1,"status":"sealed","spec_refs":["builtin-devdesk-spec-source:1"],
            "owner":{"project_id":project,"domain_id":domain,"role":role},"source":source}));
    }
    Ok(manifest)
}

impl WorkflowCommit<'_> {
    /// A reference may be abbreviated, but any supplied metadata must
    /// describe this exact project-local pin. Never accept a path or digest
    /// alone as proof of permission. Record the original delivery per file.
    pub(crate) fn linked_files(&mut self, value: &Value) -> Result<Vec<Value>> {
        fn visit<'a>(value: &'a Value, refs: &mut Vec<&'a Value>) -> Result<()> {
            match value {
                Value::Object(object)
                    // JSON Schema properties in frozen tool definitions describe pins.
                    // Only scalar identities can link a file. Still validate malformed
                    // metadata on anything claiming an actual identity.
                    if object.get("material_id").is_some_and(|v| !v.is_object())
                        && object.contains_key("project_id")
                        && object.contains_key("sha256")
                        && object.contains_key("revision") =>
                {
                    refs.push(value);
                }
                Value::Object(map) => {
                    for child in map.values() {
                        visit(child, refs)?
                    }
                }
                Value::Array(items) => {
                    for child in items {
                        visit(child, refs)?
                    }
                }
                _ => {}
            }
            Ok(())
        }
        let mut refs = Vec::new();
        visit(value, &mut refs)?;
        let mut linked = std::collections::BTreeMap::new();
        for item in refs {
            let id = text(item, "material_id")?;
            let project = text(item, "project_id")?;
            let (pin, witness, delivery) = self.engine.linked_material(&project, &id)?;
            let canonical = json!(pin);
            require(
                !pin.purpose.starts_with("holdout:")
                    && !pin.purpose.starts_with("discussion:")
                    && canonical.as_object().is_some_and(|obj| {
                        obj.iter()
                            .all(|(k, v)| item.get(k).is_none_or(|raw| v == raw))
                    }),
                "引用文件的用途、版本或摘要与原件不同",
            )?;
            if linked.contains_key(&id) {
                continue;
            }
            self.witness([witness])?;
            let link = if let Some(d) = delivery {
                json!({"material_id":id,"delivery_id":d.delivery_id,"revision":d.revision,"sha256":d.sha256,
                    "delivery_ref":d.delivery_ref,"owner":d.owner,"spec_refs":d.spec_refs})
            } else {
                json!({"material_id":id,"revision":pin.revision,"sha256":pin.sha256,"legacy":true})
            };
            linked.insert(id, link);
        }
        Ok(linked.into_values().collect())
    }

    pub(crate) fn delivery_manifest(
        &mut self,
        id: &str,
        plan: &ConfiguredWorkflowPlan,
        step: Option<&StepDefinition>,
        definition: &ConfigurationRecord,
        value: &Value,
        status: &str,
    ) -> Result<Value> {
        let project = self
            .engine
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "交付缺少项目"))?;
        let role = step
            .and_then(|s| {
                s.responsible_role_ref.as_ref().or(match &s.executor {
                    StepExecutor::Agent { role_ref } => role_ref.as_ref(),
                    _ => None,
                })
            })
            .or(plan.document.orchestrator_role_ref.as_ref())
            .map_or("intake", String::as_str);
        let specs = reference_list(&definition.refs, "spec_refs")?;
        require(
            !specs.is_empty() && !role.trim().is_empty(),
            "交付缺少规范或责任岗位",
        )?;
        // Invalid drafts may contain guessed or inaccessible pins. They confer
        // no grants and must never prevent the next attempt from starting.
        let files = if status == "draft" {
            vec![]
        } else {
            self.linked_files(value)?
        };
        Ok(
            json!({"delivery_id":id,"delivery_ref":definition.id,"revision":1,"status":status,
            "spec_refs":specs,"sha256":MaterialRef::digest(value.to_string().as_bytes()),
            "owner":{"domain_id":self.engine.material_domain(&project)?,"project_id":project,"role":role},
            "files":files}),
        )
    }

    pub(crate) fn verify_output_files(
        &mut self,
        resources: &WorkflowResources,
        step: &StepDefinition,
    ) -> Result<()> {
        for (name, id) in &resources.execution.outputs {
            let selected = one(self.engine.store.as_ref(), "governance", id)?;
            let row = restored(self.engine, &selected)?;
            self.witness([version(&selected)])?;
            require(
                row.immutable
                    && row.r#type == "workflow_output"
                    && row.data["execution_id"] == resources.execution.id
                    && row.data["port"] == *name
                    && row.scope == resources.record.scope,
                "步骤交付与原执行不符",
            )?;
            if let Some(saved) = row.data.get("delivery") {
                let definition = step
                    .outputs
                    .get(name)
                    .and_then(|port| resources.instance.plan.definitions.get(&port.delivery_ref))
                    .ok_or_else(|| err("configuration_required", "原输出类型未冻结"))?;
                let manifest = self.delivery_manifest(
                    id,
                    &resources.instance.plan,
                    Some(step),
                    definition,
                    &row.data["value"],
                    "sealed",
                )?;
                let manifest = bind_source_files(manifest, &row.data["provenance"])?;
                require(
                    manifest == *saved && row.data["delivery_ref"] == definition.id,
                    "输出的原件、归属或规范已变化",
                )?;
            }
        }
        Ok(())
    }
}

impl Engine {
    pub(crate) fn prepare_native_outputs(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        next: &mut StepExecution,
        result: &Value,
        proof: &WorkflowOutputProof,
        finished: u64,
    ) -> Result<Vec<(ArtifactSeal, String)>> {
        crate::discussion_rules::require_current(&resources.instance.plan.document)?;
        let summary = result["summary"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                err(
                    "output_invalid",
                    "执行结论缺少实际摘要。请在顶层填写非空字符串 summary，与 status、outputs 同级。交付物内的摘要不能代替本轮执行摘要",
                )
            })?;
        if matches!(proof, WorkflowOutputProof::Agent { .. })
            && (next.sequence > 1 || next.retry_of.is_some() || next.rework.is_some())
        {
            self.observe_workflow_repair_result(commit, resources, next, result)?;
        }
        match result["status"].as_str() {
            Some("needs_manager" | "self_repair") => {
                let self_repair = result["status"] == "self_repair";
                require(
                    matches!(proof, WorkflowOutputProof::Agent { .. })
                        && next.runtime_context["technical_recovery"] == true
                        && (!self_repair || next.runtime_context["repair_protocol"] == 1),
                    "经理恢复需要原 Agent 的冻结恢复协议",
                )?;
                let diagnosis = text(&result["recovery"], "diagnosis")?;
                let attempts = result["recovery"]["attempted_actions"]
                    .as_array()
                    .ok_or_else(|| err("output_invalid", "缺少已尝试的诊断动作"))?;
                require(
                    !attempts.is_empty()
                        && attempts
                            .iter()
                            .all(|action| action.as_str().is_some_and(|s| !s.trim().is_empty())),
                    "Agent 恢复诊断需要至少一个已尝试的诊断动作",
                )?;
                let attempted = attempts
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("；");
                let outcome = if self_repair {
                    let action = text(&result["recovery"], "proposed_action")?;
                    match self.schedule_workflow_self_repair(
                        commit,
                        resources,
                        next,
                        &format!("{diagnosis}\n已尝试：{attempted}"),
                        &action,
                    )? {
                        None => return Ok(vec![]),
                        Some(reason) => format!("\n自修未派发：{reason}"),
                    }
                } else {
                    String::new()
                };
                next.status = StepExecutionStatus::Failed;
                next.reason = format!("{summary}\n诊断：{diagnosis}\n已尝试：{attempted}{outcome}");
                next.finished = Some(finished);
                next.failure = Some(WorkflowFailure {
                    code: "needs_manager".into(),
                    message: next.reason.clone(),
                    source_ref: next.turn_id.clone().unwrap_or_else(|| next.id.clone()),
                    kind: ExecutionFailureKind::Business,
                    effect: ExecutionFailureEffect::Applied,
                });
                return Ok(vec![]);
            }
            Some("needs_input") => {
                require(
                    matches!(proof, WorkflowOutputProof::Agent { .. }),
                    "平台或子流程不能制造 Agent 澄清结论",
                )?;
                if next.runtime_context["repair_protocol"] == 1 {
                    let kind = result["input_kind"].as_str();
                    if !matches!(kind, Some("business_decision" | "human_fact")) {
                        let material = kind == Some("platform_material");
                        next.failure = Some(WorkflowFailure {
                            code: if material {
                                "platform_material_needed"
                            } else {
                                "needs_manager"
                            }
                            .into(),
                            message: if material {
                                summary.into()
                            } else {
                                format!(
                                    "needs_input 缺少或误填顶层 input_kind。根据原问题选择 business_decision（业务取舍）、human_fact（人工补充事实）或 platform_material（已有平台材料）。保留原问题和未完成的工作，修正封套后重交。原问题为 {summary}"
                                )
                            },
                            source_ref: next.turn_id.clone().unwrap_or_else(|| next.id.clone()),
                            kind: ExecutionFailureKind::Technical,
                            effect: ExecutionFailureEffect::NotApplied,
                        });
                        if !material {
                            next.status = StepExecutionStatus::Failed;
                            next.reason = format!("未明确区分技术问题和人工决定：{summary}");
                            next.finished = Some(finished);
                            return Ok(vec![]);
                        }
                    }
                }
                next.status = StepExecutionStatus::WaitingInput;
                next.reason = summary.into();
                next.budget_wait_started = Some(finished);
                let active = one(self.store.as_ref(), "workflow_active_wait", &next.id)?;
                require(active.value.is_none(), "原执行已有未结束等待区间")?;
                commit.witness([version(&active)])?;
                commit.new_record(record("workflow_wait_interval",next.id.clone(),resources.record.scope.clone(),
                    if next.failure.as_ref().is_some_and(|f| f.code == "platform_material_needed") {"等待平台材料"} else {"等待补充输入"}.into(),
                    1,None,json!({"started":finished,"finished":null,"turn_id":next.turn_id,"reason":"waiting_input"}),false),"workflow-wait-interval")?;
                return Ok(vec![]);
            }
            Some("blocked") => {
                next.status = StepExecutionStatus::Failed;
                next.reason = summary.into();
                next.finished = Some(finished);
                next.failure = Some(WorkflowFailure {
                    code: if next.runtime_context["repair_protocol"] == 1
                        && matches!(proof, WorkflowOutputProof::Agent { .. })
                    {
                        "needs_manager".into()
                    } else {
                        "agent_blocked".into()
                    },
                    message: summary.into(),
                    source_ref: next.turn_id.clone().unwrap_or_else(|| next.id.clone()),
                    kind: ExecutionFailureKind::Business,
                    effect: ExecutionFailureEffect::Applied,
                });
                return Ok(vec![]);
            }
            Some("completed") => {}
            _ => return Err(err("output_invalid", "无效的实际执行结论")),
        }
        commit.identity = format!(
            "{}:{}",
            commit.command.command_id,
            &configuration_hash(&commit.reads)[..16]
        );
        let step = resources
            .instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == next.step)
            .ok_or_else(|| err("storage", "原输出步骤定义缺失"))?;
        let outputs = result["outputs"]
            .as_object()
            .ok_or_else(|| err("output_invalid", "outputs 必须是对象"))?;
        let agent_output_err = |message: String| {
            let code = if matches!(proof, WorkflowOutputProof::Agent { .. }) {
                "output_invalid"
            } else {
                "blocked"
            };
            err(code, message)
        };
        if let Some(message) = output_port_error(
            outputs,
            step.outputs.keys(),
            matches!(proof, WorkflowOutputProof::Agent { .. }),
        ) {
            return Err(agent_output_err(message));
        }
        if let Some(rework) = &next.rework
            && matches!(
                rework.assessment["kind"].as_str(),
                Some("test_support" | "red_coverage")
            )
        {
            for (port, id) in &rework.outputs {
                let original = one(self.store.as_ref(), "governance", id)?;
                let row = restored(self, &original)?;
                let previous = &row.data["value"];
                if row.r#type != "workflow_output" || previous["recipe"].is_null() {
                    continue;
                }
                require(
                    row.immutable && row.definition_id == rework.previous_execution_id,
                    "测试恢复需要原执行冻结的验收声明",
                )?;
                commit.witness([version(&original)])?;
                let pre_red_test_support = rework.assessment["kind"] == "test_support"
                    && rework.assessment["preserved_red_step"].is_null();
                if pre_red_test_support {
                    let validation = outputs
                        .get(port)
                        .ok_or_else(|| format!("缺少输出端口 {port}"))
                        .and_then(validate_pre_red_test_design);
                    if let Err(detail) = validation {
                        return Err(agent_output_err(format!(
                            "Red 基线建立前的测试恢复必须提供非空且唯一标识的用例，且用例文件须位于更新后的配方文件列表中（{detail}）"
                        )));
                    }
                } else {
                    let coverage = (rework.assessment["kind"] == "red_coverage").then(|| {
                        frozen_acceptance(next.inputs.get("task").unwrap_or(&Value::Null))
                    });
                    if !outputs
                        .get(port)
                        .is_some_and(|value| preserves_test_contract(previous, value, coverage))
                    {
                        return Err(agent_output_err(
                            "测试恢复必须保留原用例、接口和配方，新增用例须引用原任务验收且使用原配方文件".into(),
                        ));
                    }
                }
            }
        }
        validate_checkpoint_inputs(&resources.instance.plan, step, outputs)?;
        let catalog = self.store.configuration_snapshot()?;
        let manifest = one(
            self.store.as_ref(),
            "governance",
            &format!("workflow-inputs:{}", next.id),
        )?;
        commit.witness([version(&manifest)])?;
        let evidence = manifest
            .value
            .as_ref()
            .map(|_| restored(self, &manifest))
            .transpose()?;
        let mut validated = vec![];
        for (name, port) in &step.outputs {
            if port.required && !outputs.contains_key(name) {
                return Err(agent_output_err(format!("缺少实际输出 {name}")));
            }
            if let Some(value) = outputs.get(name) {
                let delivery = resources
                    .instance
                    .plan
                    .definitions
                    .get(&port.delivery_ref)
                    .ok_or_else(|| err("configuration_required", "原输出类型未冻结"))?;
                let report = self.enforce_delivery_value(&catalog.state, delivery, value)?;
                let (gaps, seen) =
                    self.delivery_row_problems(&resources.instance, step, next, delivery, value)?;
                commit.witness(seen.versions().iter().cloned())?;
                if !gaps.is_empty() {
                    return Err(agent_output_err(format!(
                        "{name} 没有列全该有的行：{}",
                        gaps.join("；")
                    )));
                }
                if let Some(reader) = self.domain_reader.as_ref() {
                    reader
                        .validate_delivery_port(resources, name, value)
                        .map_err(|error| agent_output_err(error.message))?;
                }
                if port.content_checks {
                    serde_json::from_value::<ContentCheckReport>(value.clone())
                        .map_err(|e| err("output_invalid", e.to_string()))?
                        .validate_evidence(
                            &crate::spec_lint::step_content_checks(&resources.instance, step)?,
                            &input_evidence_from_manifest(next, evidence.as_ref())?,
                        )
                        .map_err(|mut error| {
                            if matches!(proof, WorkflowOutputProof::Agent { .. }) {
                                // The Agent can correct its report against the same
                                // frozen inputs without repeating the business step.
                                error.code = "output_invalid".into();
                            }
                            error
                        })?;
                }
                let provenance = self.native_output_provenance(
                    resources,
                    step,
                    next,
                    (name, delivery),
                    value,
                    proof,
                )?;
                let id = commit.object_id(&format!("workflow-output:{name}"))?;
                let manifest = commit.delivery_manifest(
                    &id,
                    &resources.instance.plan,
                    Some(step),
                    delivery,
                    value,
                    "sealed",
                )?;
                let manifest = bind_source_files(manifest, &provenance)?;
                validated.push((name, port, value, report, provenance, manifest));
            }
        }
        let mut files = vec![];
        for (name, port, value, report, provenance, manifest) in validated {
            let body = value.to_string();
            let seal = ArtifactSeal::prepare(
                commit.object_id(&format!("workflow-output-artifact:{name}"))?,
                &MaterialOwner::Project {
                    id: resources.instance.project_id.clone(),
                },
                "deliveries",
                &body,
                if matches!(proof, WorkflowOutputProof::HumanReview { .. }) {
                    Origin::Human
                } else {
                    Origin::External
                },
            )?;
            let output = record(
                "workflow_output",
                next.id.clone(),
                resources.record.scope.clone(),
                name.clone(),
                1,
                None,
                json!({"execution_id":next.id,"port":name,"delivery":manifest,"delivery_ref":port.delivery_ref,"value":value,"artifact_id":seal.artifact.id,"input_digest":next.input_digest,"provenance":provenance,"spec_validation":report,"input_manifest_ref":format!("workflow-inputs:{}",next.id)}),
                true,
            );
            let id = commit.new_record(output, &format!("workflow-output:{name}"))?;
            next.outputs.insert(name.clone(), id);
            files.push((seal, body));
        }
        self.start_native_workflow_wait(commit, resources, finished, "awaiting_acceptance")?;
        next.finished = Some(finished);
        next.status = if step.confirmation == ConfirmationPolicy::Human {
            StepExecutionStatus::WaitingConfirmation
        } else {
            StepExecutionStatus::AwaitingAcceptance
        };
        next.reason = summary.into();
        Ok(files)
    }
    fn native_output_provenance(
        &self,
        resources: &WorkflowResources,
        step: &StepDefinition,
        execution: &StepExecution,
        (name, delivery): (&str, &ConfigurationRecord),
        value: &Value,
        proof: &WorkflowOutputProof,
    ) -> Result<Value> {
        let definition: DeliveryTypeDefinition = delivery.decode()?;
        let mut out = json!({"value_digest":configuration_hash(value),"spec_refs":reference_list(&delivery.refs,"spec_refs")?});
        match proof {
            WorkflowOutputProof::Agent { runtime } => {
                require(
                    matches!(step.executor, StepExecutor::Agent { .. })
                        && execution.turn_id.is_some()
                        && !matches!(
                            definition.producer,
                            Some(DeliveryProducer::Platform { .. } | DeliveryProducer::Workflow)
                        ),
                    "Agent 不能冒充平台或子流程产出",
                )?;
                out["kind"] = json!("agent");
                out["turn_id"] = json!(execution.turn_id);
                out["runtime_executions"] = json!(runtime);
                if let Some(reference) = execution.runtime_context["approved_input_ref"].as_str() {
                    out["approved_input_ref"] = json!(reference);
                }
            }
            WorkflowOutputProof::HumanReview { decision_id } => {
                require(
                    !matches!(
                        definition.producer,
                        Some(DeliveryProducer::Platform { .. } | DeliveryProducer::Workflow)
                    ),
                    "人工审核不能替代平台或子流程回执",
                )?;
                out["kind"] = json!("human_review");
                out["decision_id"] = json!(decision_id);
            }
            WorkflowOutputProof::Platform => {
                require(
                    matches!(step.executor, StepExecutor::Agent { .. })
                        && !matches!(
                            definition.producer,
                            Some(DeliveryProducer::Platform { .. } | DeliveryProducer::Workflow)
                        ),
                    "平台结论只能替代 Agent 步骤的产出",
                )?;
                out["kind"] = json!("platform_verdict");
            }
            WorkflowOutputProof::Tool { call, receipt } => {
                let StepExecutor::Tool { output_mapping, .. } = &step.executor else {
                    return Err(err("output_invalid", "非工具步骤不能接纳工具回执"));
                };
                let pointer = output_mapping.get(name).map(String::as_str).unwrap_or("");
                require(
                    receipt.pointer(pointer) == Some(value),
                    "输出与原工具回执的确切映射不符",
                )?;
                if call.r#type == "platform_call" {
                    let request: PlatformToolRequest =
                        serde_json::from_value(call.data["request"].clone())
                            .map_err(|e| err("storage", e.to_string()))?;
                    require(
                        call.data["status"] == "succeeded"
                            && request.execution_id == execution.id
                            && request.instance_id == resources.record.id
                            && request.project_id == resources.instance.project_id
                            && call.data["receipt"] == *receipt,
                        "平台产物缺少当前实际步骤回执",
                    )?;
                    if let Some(DeliveryProducer::Platform { tools }) = &definition.producer {
                        require(
                            tools.contains(&request.definition.qualified_name),
                            "交付声明与实际平台工具不符",
                        )?;
                    }
                    out["kind"] = json!("platform");
                    out["call_id"] = json!(call.id);
                    out["tool"] = json!(request.definition.qualified_name);
                    out["pointer"] = json!(pointer);
                    if let Some(files) = pointer
                        .strip_suffix("/diff")
                        .and_then(|p| receipt.pointer(p))
                        .and_then(|v| v.get("source_files"))
                        .or_else(|| receipt.get("source_files"))
                    {
                        out["source_files"] = files.clone();
                    }
                    if definition.format == "diff" {
                        let comparison = pointer
                            .strip_suffix("/diff")
                            .and_then(|p| receipt.pointer(p));
                        let base = comparison
                            .and_then(|v| v.get("base_revision"))
                            .unwrap_or(&receipt["target_revision"]);
                        let head = comparison
                            .and_then(|v| v.get("revision"))
                            .unwrap_or(&receipt["revision"]);
                        require(
                            base.is_string() && head.is_string(),
                            "实际 Diff 缺少确切端点",
                        )?;
                        out["base_revision"] = base.clone();
                        out["revision"] = head.clone();
                        out["comparison"] = json!(pointer);
                    }
                } else {
                    require(
                        call.r#type == "tool_call"
                            && call.data["status"] == "succeeded"
                            && call.data["invocation"]["operation_id"] == execution.id
                            && !matches!(
                                definition.producer,
                                Some(
                                    DeliveryProducer::Platform { .. } | DeliveryProducer::Workflow
                                )
                            ),
                        "普通工具不能替代平台或子流程执行",
                    )?;
                    out["kind"] = json!("tool");
                    out["call_id"] = json!(call.id);
                    out["pointer"] = json!(pointer);
                }
            }
            WorkflowOutputProof::Children { ids, outputs } => {
                require(
                    matches!(step.executor, StepExecutor::Workflow { .. })
                        && outputs.get(name) == Some(value),
                    "汇总不是已完成子流程的实际产物",
                )?;
                out["kind"] = json!("workflow");
                out["children"] = json!(ids);
            }
        }
        Ok(out)
    }
    pub fn start_native_workflow_wait(
        &self,
        commit: &mut WorkflowCommit<'_>,
        resources: &WorkflowResources,
        started: u64,
        reason: &str,
    ) -> Result<()> {
        let active = one(
            self.store.as_ref(),
            "workflow_active_wait",
            &resources.execution.id,
        )?;
        commit.witness([version(&active)])?;
        if active.value.is_none() {
            commit.new_record(
                record(
                    "workflow_wait_interval",
                    resources.execution.id.clone(),
                    resources.record.scope.clone(),
                    "实际执行等待区间".into(),
                    1,
                    None,
                    json!({"started":started,"finished":null,"reason":reason,
                        "turn_id":resources.execution.turn_id}),
                    false,
                ),
                "workflow-wait-interval",
            )?;
        }
        Ok(())
    }
    pub(crate) fn resume_native_workflow_wait(
        &self,
        execution: &StepExecution,
    ) -> Result<(ReadSet, Vec<ResourceChange>)> {
        let active = one(self.store.as_ref(), "workflow_active_wait", &execution.id)?;
        let mut reads = ReadSet::new(vec![version(&active)])?;
        let mut changes = vec![];
        if active.value.is_some() {
            let mut row = restored(self, &active)?;
            require(
                row.r#type == "workflow_wait_interval"
                    && row.definition_id == execution.id
                    && row.data["finished"].is_null(),
                "原等待区间身份不符",
            )?;
            let key = ResourceKey::new("governance", &row.id);
            reads = reads.merge([ResourceVersion {
                resource: key.clone(),
                revision: active.revision,
            }])?;
            let mut data = row.data.clone();
            data["finished"] = json!(now());
            crate::governance::update_record(&mut row, data);
            changes.push(ResourceChange {
                resource: key,
                value: row.to_storage(),
            });
        }
        Ok((reads, changes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_diagnostic_distinguishes_nesting_from_the_port_limit() {
        let ports = ["result".to_owned()];
        let mut outputs = json!({"result":{"decisions":[]},"examples":["private content"]});
        let values = outputs.as_object_mut().unwrap();
        let msg = output_port_error(values, ports.iter(), true).unwrap();
        assert!(
            msg.contains("examples")
                && msg.contains("outputs.result")
                && !msg.contains("private content")
        );
        values.remove("examples");
        assert!(output_port_error(values, ports.iter(), true).is_none());
        for number in 0..64 {
            values.insert(number.to_string(), Value::Null);
        }
        assert!(
            output_port_error(values, ports.iter(), true)
                .unwrap()
                .contains("65 个")
        );
    }

    #[test]
    fn misplaced_null_envelope_metadata_is_not_an_agent_delivery() {
        let ports = ["result".to_owned()];
        let mut reply = json!({"result":{"tasks":[]},"recovery":null,"input_kind":null});
        let values = reply.as_object_mut().unwrap();
        assert!(output_port_error(values, ports.iter(), true).is_none());
        assert!(output_port_error(values, ports.iter(), false).is_some());
        values.insert("other".to_string(), Value::Null);
        assert!(output_port_error(values, ports.iter(), true).is_some());
        values.remove("other");
        values.insert("input_kind".to_string(), json!("human_fact"));
        assert!(output_port_error(values, ports.iter(), true).is_some());
    }

    #[test]
    fn frozen_sources_follow_the_object_across_paths_and_reject_foreign_projects() {
        let manifest = json!({"owner":{"domain_id":"package","project_id":"project"},"files":[]});
        let mut proof = json!({"kind":"platform","source_files":[{"kind":"object","project_id":"project","path":"source.rs",
            "revision":"commit","object":"digest","role":"author"}]});
        let first = super::bind_source_files(manifest.clone(), &proof).unwrap();
        proof["source_files"][0]["path"] = json!("src/new.rs");
        proof["source_files"][0]["revision"] = json!("second");
        let next = super::bind_source_files(manifest.clone(), &proof).unwrap();
        assert_eq!(
            first["files"][0]["delivery_id"],
            next["files"][0]["delivery_id"]
        );
        assert_eq!(next["files"][0]["owner"]["role"], "author");
        assert_eq!(
            next["files"][0]["spec_refs"][0],
            "builtin-devdesk-spec-source:1"
        );
        proof["kind"] = json!("agent");
        assert!(super::bind_source_files(manifest.clone(), &proof).is_err());
        proof["kind"] = json!("platform");
        proof["source_files"][0]["project_id"] = json!("foreign");
        assert!(super::bind_source_files(manifest, &proof).is_err());
    }

    #[test]
    fn red_coverage_can_add_a_frozen_case_without_replacing_existing_cases() {
        let acceptance = json!([{"id":"AC-1"},{"id":"AC-2"}]);
        let original = json!({"interfaces":[],"recipe":{"files":["test.cjs"]},
            "cases":[{"id":"first","acceptance":["AC-1"],"files":["test.cjs"],"expected":"retained"}]});
        let mut revised = original.clone();
        revised["cases"].as_array_mut().unwrap().push(
            json!({"id":"second","acceptance":["AC-2"],"files":["test.cjs"],"expected":"covered"}),
        );
        assert!(preserves_test_contract(
            &original,
            &revised,
            Some(&acceptance)
        ));
        assert!(!preserves_test_contract(&original, &revised, None));
        for (index, field, value) in [
            (0, "expected", json!("changed")),
            (1, "id", json!("first")),
            (1, "acceptance", json!(["unrelated"])),
            (1, "files", json!(["undispatched.cjs"])),
        ] {
            let mut invalid = revised.clone();
            invalid["cases"][index][field] = value;
            assert!(!preserves_test_contract(
                &original,
                &invalid,
                Some(&acceptance)
            ));
        }
    }

    #[test]
    fn an_added_case_refers_to_the_items_of_the_task_record() {
        let accepted = json!([{"id":"AC-1"}]);
        let record = json!({"id":"task","data":{"acceptance":accepted}});
        assert_eq!(super::frozen_acceptance(&record), &accepted);
        let planned = json!({"key":"task","acceptance":accepted});
        assert_eq!(super::frozen_acceptance(&planned), &accepted);
    }

    #[test]
    fn pre_red_test_support_allows_repairing_broken_recipe_and_cases_with_consistent_files() {
        let repaired = json!({
            "interfaces": [],
            "recipe": {"runner": "node_test", "timeout_seconds": 300, "files": ["backend.test.cjs"]},
            "cases": [{"id": "backend-1", "acceptance": ["AC-1"], "files": ["backend.test.cjs"], "expected": "fails on 404"}]
        });
        assert!(validate_pre_red_test_design(&repaired).is_ok());
        let missing_file = json!({
            "interfaces": [],
            "recipe": {"runner": "node_test", "timeout_seconds": 300, "files": ["backend.test.cjs"]},
            "cases": [{"id": "backend-1", "acceptance": ["AC-1"], "files": ["removed.ui.test.cjs"], "expected": "fails"}]
        });
        let missing_err = validate_pre_red_test_design(&missing_file).unwrap_err();
        assert!(missing_err.contains("backend-1") && missing_err.contains("removed.ui.test.cjs"));
        let duplicate_id = json!({
            "interfaces": [],
            "recipe": {"runner": "node_test", "timeout_seconds": 300, "files": ["backend.test.cjs"]},
            "cases": [
                {"id": "dup", "acceptance": ["AC-1"], "files": ["backend.test.cjs"], "expected": "a"},
                {"id": "dup", "acceptance": ["AC-2"], "files": ["backend.test.cjs"], "expected": "b"}
            ]
        });
        let dup_err = validate_pre_red_test_design(&duplicate_id).unwrap_err();
        assert!(dup_err.contains("dup"));
    }
}
