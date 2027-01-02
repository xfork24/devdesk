//! Read-only platform tools use exact source contracts and selected records.
use crate::{
    concurrency::*,
    platform_facts::{one, restored},
    workflow_resources::{WorkflowResources, version},
    *,
};

// delivery_input_references controls rendering, not the visibility of an
// already supplied input. Always page the consumer's frozen value, never
// dereference a producer or apply a second pointer to the source.
fn visible_frozen_port<'a>(
    step: &StepDefinition,
    prefix: &str,
    id: &'a str,
    pointer: &str,
) -> Result<Option<&'a str>> {
    let Some(port) = id.strip_prefix(prefix) else {
        return Ok(None);
    };
    require(
        pointer.is_empty()
            && step.inputs.contains_key(port)
            && (!step.access.workspace_input_internal
                || step.access.workspace_input.as_deref() != Some(port)),
        "只能读取当前执行已提供的冻结输入。请使用原始 evidence_source_ref，不另传 pointer。",
    )?;
    Ok(Some(port))
}

/// One value the step may page: its id, the pointer it was granted with (`None` for any) and
/// what it is.
type Readable = (Id, Option<String>, String);

/// Everything the declared inputs and the rework of this execution let it read by id.
fn readable(
    steps: &[StepExecution],
    step: &StepDefinition,
    execution: &StepExecution,
) -> Vec<Readable> {
    let mut found: Vec<Readable> = Vec::new();
    for (port, binding) in &step.inputs {
        if step.access.workspace_input_internal
            && step.access.workspace_input.as_ref() == Some(port)
        {
            continue;
        }
        let about = format!("输入 {port}");
        match binding {
            InputBinding::Source { source } if source.step != "$input" => {
                let produced = steps
                    .iter()
                    .find(|e| e.step == source.step)
                    .and_then(|e| e.outputs.get(&source.port));
                if let Some(id) = produced {
                    found.push((id.clone(), Some(source.pointer.clone()), about));
                }
            }
            InputBinding::Material { material_ref } => {
                found.push((material_ref.clone(), Some(String::new()), about));
            }
            _ => {}
        }
    }
    if let Some(rework) = &execution.rework {
        let assessed = ["producer_output_id", "report_output_id"]
            .into_iter()
            .filter_map(|key| rework.assessment[key].as_str());
        for id in rework
            .outputs
            .values()
            .map(String::as_str)
            .chain(assessed)
            .collect::<std::collections::BTreeSet<_>>()
        {
            found.push((id.to_owned(), None, "返工依据".into()));
        }
    }
    found
}

/// A step that may read a value may also read one field of it.
fn within(pointer: &str, granted: &str) -> bool {
    pointer
        .strip_prefix(granted)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Two different ids never come this close by chance, so `id` is `known` with a slip of a few
/// characters. Shown side by side without a word about it, the two look the same to an Agent.
fn miscopied(id: &str, known: &str) -> bool {
    id.len() == known.len()
        && known.len() >= 32
        && id
            .bytes()
            .zip(known.bytes())
            .filter(|(a, b)| a != b)
            .count()
            <= 4
}

/// Names what this step could read instead of the id or the field it asked for.
fn unreadable(id: &str, pointer: &str, readable: &[Readable]) -> String {
    let choices = readable
        .iter()
        .map(|(id, pointer, about)| match pointer.as_deref() {
            None => format!("{about} ids=[{id}]"),
            Some("") => format!("{about} ids=[{id}]，不写 pointer"),
            Some(pointer) => format!("{about} ids=[{id}]，pointer={pointer}"),
        })
        .collect::<Vec<_>>();
    let choices = if choices.is_empty() {
        "没有可按编号读取的产物，输入内容见任务正文".to_owned()
    } else {
        choices.join("；")
    };
    let wrong = if readable.iter().any(|(known, ..)| known == id) {
        format!("产物 {id} 可读，但不能用 pointer={pointer}")
    } else if let Some((known, ..)) = readable.iter().find(|(known, ..)| miscopied(id, known)) {
        format!("编号抄错了：你写的是 {id}，正确的是 {known}。用 ids=[{known}] 重新读取即可")
    } else {
        format!("产物 {id} 不在本步骤的读取范围内")
    };
    format!(
        "只能读取当前步骤显式输入、已转交的平台材料及原返工产物的声明字段。{wrong}。本步骤可读：{choices}。确需其他材料时以 needs_input 或 needs_manager 说明缺什么，由主管转交"
    )
}

#[test]
fn a_refused_read_lists_what_the_step_may_read() {
    let step: StepDefinition = serde_json::from_value(json!({
        "key":"review","name":"review","stage":"do","executor":{"type":"agent"},
        "inputs":{"table":{"type":"source","source":{"step":"draft","port":"result","pointer":"/table"}},
            "note":{"type":"material","material_ref":"m-1"},
            "goal":{"type":"constant","value":"x"}}}))
    .unwrap();
    let mut execution = crate::workflow_recovery::example_step("review", "running");
    execution.rework = Some(
        serde_json::from_value(json!({"previous_execution_id":"p","reason":"r",
            "outputs":{"result":"old"},"assessment":{"report_output_id":"report"}}))
        .unwrap(),
    );
    let mut producer = crate::workflow_recovery::example_step("draft", "completed");
    producer.outputs = std::collections::BTreeMap::from([("result".into(), "o-1".into())]);
    let may_read = readable(&[producer], &step, &execution);
    let said = unreadable("other", "", &may_read);
    for part in [
        "产物 other 不在本步骤的读取范围内",
        "输入 table ids=[o-1]，pointer=/table",
        "输入 note ids=[m-1]，不写 pointer",
        "返工依据 ids=[old]",
        "返工依据 ids=[report]",
        "needs_manager",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(
        unreadable("o-1", "/rows", &may_read).contains("产物 o-1 可读，但不能用 pointer=/rows")
    );
}

#[test]
fn a_miscopied_id_is_named_together_with_the_right_one() {
    let known = "8b731b9a-6bb5-b527-fbcf-15addd604fb3";
    let readable = vec![(known.to_owned(), Some(String::new()), "输入 design".into())];
    let said = unreadable("8b731b9a-6bb5-b527-bfcf-15addd604fb3", "", &readable);
    assert!(said.contains(&format!("正确的是 {known}")), "{said}");
    let other = unreadable("99797451-46d9-be55-e6d3-f9d5c0fd1c30", "", &readable);
    assert!(other.contains("不在本步骤的读取范围内"), "{other}");
}

#[test]
fn a_granted_value_includes_its_fields_and_nothing_beside_them() {
    for pointer in ["", "/repository", "/a/b"] {
        assert!(within(pointer, ""), "{pointer}");
    }
    assert!(within("/table/rows", "/table") && within("/table", "/table"));
    for pointer in ["", "/tables", "/other", "/tab"] {
        assert!(!within(pointer, "/table"), "{pointer}");
    }
}

#[test]
fn evidence_refs_only_page_current_explicit_inputs() {
    let mut step: StepDefinition=serde_json::from_value(json!({
        "key":"review","name":"review","stage":"review","executor":{"type":"agent"},
        "inputs":{"feature":{"type":"source","source":{"step":"$input","port":"feature","pointer":"/public"}},
        "workspace":{"type":"constant","value":"private"}},
        "access":{"workspace_input_internal":true,"workspace_input":"workspace"}
    })).unwrap();
    let prefix = "execution-input:this:";
    for references in [false, true] {
        step.access.delivery_input_references = references;
        let port = |id, pointer| visible_frozen_port(&step, prefix, id, pointer);
        assert_eq!(
            port("execution-input:this:feature", "").unwrap(),
            Some("feature")
        );
        assert_eq!(port("execution-input:other:feature", "").unwrap(), None);
        assert!(port("execution-input:this:feature", "/private").is_err());
        assert!(port("execution-input:this:unknown", "").is_err());
        assert!(port("execution-input:this:workspace", "").is_err());
    }
}

pub(crate) fn input_evidence_from_manifest(
    execution: &StepExecution,
    manifest: Option<&ConfigurationRecord>,
) -> Result<Vec<EvidenceTarget>> {
    let Some(manifest) = manifest else {
        return Ok(vec![]);
    };
    require(
        manifest.r#type == "workflow_input_manifest"
            && manifest.immutable
            && manifest.definition_id == execution.id
            && manifest.data["input_digest"] == execution.input_digest,
        "冻结证据与原输入不符",
    )?;
    let targets = manifest.data["targets"]
        .as_array()
        .ok_or_else(|| err("storage", "冻结证据缺少目标集合"))?;
    targets
        .iter()
        .map(|target| {
            let value = execution
                .inputs
                .get(target["input"].as_str().unwrap_or(""))
                .ok_or_else(|| err("evidence_scope", "冻结输入不存在"))?;
            require(
                target["value_digest"] == configuration_hash(value),
                "冻结输入内容摘要变化",
            )?;
            Ok(EvidenceTarget {
                source_ref: text(target, "source_ref")?,
                value_digest: configuration_hash(value),
                value: value.clone(),
            })
        })
        .collect()
}
impl Engine {
    pub(crate) fn native_platform_lint(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(Value, ReadSet)> {
        let instance = &resources.instance;
        let execution = &resources.execution;
        let step = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.node_id == execution.node_id)
            .ok_or_else(|| err("storage", "检查步骤合同缺失"))?;
        require(
            request.arguments.as_object().is_some_and(|p| {
                p.keys().all(|k| {
                    ["delivery_ref", "value", "edits", "port", "text_edit"].contains(&k.as_str())
                })
            }),
            crate::workflow_lint::guidance(&step.outputs)?,
        )?;
        let reference = text(&request.arguments, "delivery_ref")?;
        let mut reads = resources.reads.clone();
        let mut authorized = step.outputs.values().any(|p| p.delivery_ref == reference);
        let mut inputs = std::collections::BTreeSet::new();
        let arguments = match &step.executor {
            StepExecutor::Tool { arguments, .. } => Some(arguments),
            _ => None,
        };
        for binding in step
            .inputs
            .values()
            .chain(arguments.into_iter().flat_map(|a| a.values()))
        {
            let delivery = match binding {
                InputBinding::Source { source } => instance
                    .plan
                    .document
                    .bound_port(source)
                    .map(|p| p.delivery_ref.clone()),
                InputBinding::Material { material_ref } => {
                    let selected = one(self.store.as_ref(), "governance", material_ref)?;
                    let row = restored(self, &selected)?;
                    require(
                        row.r#type == "typed_material"
                            && row.immutable
                            && row.data["project_id"] == instance.project_id
                            && row.data["root_instance_id"] == instance.root_instance_id,
                        "材料不属于原冻结工作",
                    )?;
                    reads = reads.merge([version(&selected)])?;
                    opt(&row.data, "delivery_ref")
                }
                _ => None,
            };
            authorized |= delivery.as_deref() == Some(reference.as_str());
            inputs.extend(delivery);
        }
        if !authorized {
            return Err(err(
                "blocked",
                format!(
                    "只能检查当前步骤声明的输入或输出 Delivery。{}；当前输入 {}",
                    crate::workflow_lint::guidance(&step.outputs)?,
                    if inputs.is_empty() {
                        "无".to_owned()
                    } else {
                        inputs.into_iter().take(16).collect::<Vec<_>>().join("，")
                    }
                ),
            ));
        }
        let delivery = instance
            .plan
            .definitions
            .get(&reference)
            .ok_or_else(|| err("tool_not_authorized", "交付类型不在原冻结闭包"))?;
        let draft = crate::workflow_lint::text_draft(self, request, execution, step, delivery)?;
        if let Some(read) = draft.as_ref().and_then(|d| d.read.clone()) {
            return Ok((read, reads));
        }
        let edited = request.arguments["edits"]
            .as_array()
            .map(|edits| {
                let base = crate::agent_output::correction_base(self, execution, step, &reference)?
                    .unwrap_or_else(|| json!({}));
                crate::draft_edits::apply(&base, edits, &delivery.data["content_schema"])
            })
            .transpose()?;
        let value = edited
            .as_ref()
            .or_else(|| draft.as_ref().map(|d| &d.value))
            .or_else(|| request.arguments.get("value"))
            .ok_or_else(|| err("invalid_params", "缺少待检查内容"))?;
        let content_report = step
            .outputs
            .values()
            .any(|p| p.delivery_ref == reference && p.content_checks);
        // Kept word for word: whoever goes on with the step corrects it instead of starting over.
        if (content_report || delivery.data["content_schema"]["type"] == "object")
            && let Some(text) = value.as_str()
            && let Err(e) = serde_json::from_str::<Value>(text)
        {
            let draft = crate::agent_output::UnreadDraft {
                text: text.into(),
                error: crate::draft_edits::syntax_error(text, &e),
            };
            crate::agent_output::remember_unread_draft(self, execution, &reference, &draft)?;
        }
        let transported_report = if content_report {
            normalize_content_report_draft(value)?
        } else if delivery.data["content_schema"]["type"] == "object"
            && let Some(encoded) = value.as_str()
        {
            let decoded: Value = serde_json::from_str(encoded).map_err(|e| {
                err(
                    "schema_validation",
                    format!(
                        "待检查草稿 {}。整份重写容易再次出错，可改用 edits 按字段分几次提交，每次只写一段：先写上级（例如 {{\"path\":\"/contract\",\"value\":{{}}}}），再写它下面的字段，已保存的内容不用重发",
                        crate::draft_edits::syntax_error(encoded, &e)
                    ),
                )
            })?;
            require(
                decoded.is_object(),
                "value 要求 JSON 对象，请直接传 JSON 对象",
            )?;
            Some(decoded)
        } else {
            None
        };
        let catalog = self.store.configuration_snapshot()?;
        let string_object_transport = !content_report && transported_report.is_some();
        let value = transported_report.as_ref().unwrap_or(value);
        if draft.is_none() {
            crate::agent_output::remember_draft(self, execution, &reference, value)?;
        }
        let (expanded, advice) = match self.domain_reader.as_ref() {
            Some(reader) if !content_report => {
                reader.prepare_delivery_lint(resources, &reference, value)?
            }
            _ => (None, Vec::new()),
        };
        let value = expanded.as_ref().unwrap_or(value);
        let mut report = self.lint_delivery_value(&catalog.state, delivery, value)?;
        if !advice.is_empty() {
            report["domain_lint_guidance"] = json!(advice);
        }
        if value.is_object() {
            report["draft_note"] =
                json!("草稿已保存。改正时用 edits 只写要改的字段，不必重发整份草稿");
        }
        if let Some(reader) = self.domain_reader.as_ref() {
            let domain_issues = reader.lint_delivery(self, resources, &reference, value)?;
            if !domain_issues.is_empty() {
                report["structure_valid"] = json!(false);
                if let Some(checks) = report["checks"].as_array_mut() {
                    for (idx, message) in domain_issues.iter().enumerate() {
                        checks.push(json!({
                            "spec_ref": reference,
                            "key": format!("domain_preflight_{}", idx + 1),
                            "name": "H1 门禁与契约静态预检",
                            "kind": "machine",
                            "passed": false,
                            "evidence_required": false,
                            "status": "failed",
                            "message": message,
                        }));
                    }
                }
                report["domain_lint_errors"] = json!(domain_issues);
            }
        }
        if step.outputs.values().any(|p| p.delivery_ref == reference) {
            let (gaps, seen) =
                self.delivery_row_problems(instance, step, execution, delivery, value)?;
            reads = reads.merge(seen.versions().iter().cloned())?;
            if !gaps.is_empty() {
                report["structure_valid"] = json!(false);
                report["row_errors"] = json!(gaps);
            }
        }
        if string_object_transport {
            report["transport_note"] = json!(
                "本次 spec.lint 已将字符串解析为对象。最终 outputs.<port> 请提交对象，不能序列化为字符串。若有 output_reference，优先使用该引用对象。"
            );
        }
        if content_report {
            let selected = one(
                self.store.as_ref(),
                "governance",
                &format!("workflow-inputs:{}", execution.id),
            )?;
            let manifest = selected
                .value
                .as_ref()
                .map(|_| restored(self, &selected))
                .transpose()?;
            reads = reads.merge([version(&selected)])?;
            let targets = input_evidence_from_manifest(execution, manifest.as_ref())?;
            report["content_report_required_checks"] =
                json!(crate::spec_lint::step_content_checks(instance, step)?);
            report["content_report_instructions"] = json!(
                "Call spec.lint with exactly {delivery_ref, value}. Use this exact Delivery revision and the complete report. Report checks must match content_report_required_checks. If your tool client changes the types in locator, send the complete report JSON as a single string in value. In the final workflow output, use a JSON object with integer coordinates and string pointers. Use the exact source_ref and value_digest from content_report_sources."
            );
            report["content_report_sources"] = json!(
                targets
                    .iter()
                    .map(EvidenceTarget::location_guidance)
                    .collect::<Vec<_>>()
            );
            let validation = serde_json::from_value::<ContentCheckReport>(value.clone())
                .map_err(|e| err("output_invalid", e.to_string()))
                .and_then(|r| {
                    r.validate_evidence(
                        &crate::spec_lint::step_content_checks(instance, step)?,
                        &targets,
                    )
                });
            report["content_report_valid"] = json!(validation.is_ok());
            report["content_report_error"] = json!(validation.err());
        }
        // A structurally valid value can be submitted by reference from this
        // step's final reply (outputs.<port> = {"spec_lint_digest": ...}).
        if !content_report {
            if let Some(draft) = &draft {
                draft.save(self, execution, delivery, value, &mut report)?;
            } else {
                crate::agent_output::remember_linted(
                    self,
                    &execution.id,
                    &reference,
                    value,
                    &report,
                )?;
            }
            if report["structure_valid"] == true
                && step.outputs.values().any(|p| p.delivery_ref == reference)
                && let Some(digest) = report["value_digest"].as_str()
            {
                report["output_reference"] = json!({(crate::agent_output::LINT_REFERENCE):digest});
                report["submission_hint"] = json!(format!(
                    "本次执行已保存草稿。将对应端口值直接写为 {}，不要再加 output_reference 层。顶层仍需 status 和非空 summary。引用仅对本次执行有效。",
                    report["output_reference"]
                ));
            }
        }
        Ok((report, reads))
    }
    pub(crate) fn native_platform_outputs(
        &self,
        request: &PlatformToolRequest,
        resources: &WorkflowResources,
    ) -> Result<(Value, ReadSet)> {
        let mut arguments = request.arguments.clone();
        // An empty pointer is often written with its quotes. No field has that name.
        if matches!(
            arguments["pointer"].as_str().map(str::trim),
            Some("\"\"" | "''")
        ) {
            arguments["pointer"] = json!("");
        }
        let p = &arguments;
        let pointer = p["pointer"].as_str().unwrap_or("");
        let ids: Vec<Id> = serde_json::from_value(p["ids"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        require(
            !ids.is_empty() && ids.len() <= 100,
            "一次选择 1 至 100 个原始产物",
        )?;
        let execution = &resources.execution;
        let instance = &resources.instance;
        let step = instance
            .plan
            .document
            .steps
            .iter()
            .find(|s| s.key == execution.step)
            .ok_or_else(|| err("storage", "原读取步骤合同缺失"))?;
        let mut reads = resources.reads.clone();
        let mut outputs = vec![];
        let budget =
            p["max_bytes"].as_u64().unwrap_or(16384).clamp(1024, 65536) as usize / ids.len();
        let input_prefix = format!("execution-input:{}:", execution.id);
        for id in ids {
            let mut ext_chunk = None;
            for ext in crate::registered_engine_extensions() {
                if let Some(chunk) = ext.read_output_evidence_ref(
                    self, instance, step, execution, &id, pointer, p, budget, &mut reads,
                )? {
                    ext_chunk = Some(chunk);
                    break;
                }
            }
            if let Some(chunk) = ext_chunk {
                outputs.push(chunk);
                continue;
            }
            if id.starts_with(crate::step_sessions::ROUND_PREFIX) {
                outputs.push(crate::step_sessions::read_round(
                    self, resources, &id, p, &mut reads,
                )?);
                continue;
            }
            if id.starts_with(crate::workflow_recovery::RETRY_DRAFT_ID_PREFIX) {
                outputs.push(crate::workflow_recovery::read_retry_draft(
                    self, request, resources, &id, budget, &mut reads,
                )?);
                continue;
            }
            if id.starts_with(crate::command_observations::ID_PREFIX) {
                outputs.push(crate::command_observations::read(
                    self, resources, step, &id, p, budget, &mut reads,
                )?);
                continue;
            }
            if let Some(port) = visible_frozen_port(step, &input_prefix, &id, pointer)? {
                let value = execution
                    .inputs
                    .get(port)
                    .ok_or_else(|| err("not_found", "原执行没有该冻结输入"))?;
                let mut request = p.clone();
                request["max_bytes"] = json!(budget.max(1));
                let mut chunk = crate::orchestration::read_chunk(value, &request)?;
                chunk["id"] = json!(id);
                chunk["input"] = json!(port);
                outputs.push(chunk);
                continue;
            }
            let recovery_report = execution.rework.as_ref().filter(|rework| {
                pointer.is_empty()
                    && matches!(
                        rework.assessment["kind"].as_str(),
                        Some("test_support" | "red_coverage" | "implementation")
                    )
                    && rework.assessment["failed_test_report_id"] == id
            });
            let review_report = execution.rework.as_ref().filter(|rework| {
                rework.assessment["report_output_id"].as_str() == Some(id.as_str())
            });
            let rework_producer = execution.rework.as_ref().filter(|rework| {
                rework.outputs.values().any(|o| o == &id)
                    || rework.assessment["producer_output_id"].as_str() == Some(id.as_str())
            });
            let authorized = recovery_report.is_some()
                || review_report.is_some()
                || rework_producer.is_some()
                || (pointer.is_empty()
                    && execution.rework_workspace.as_ref().is_some_and(|c| {
                        c.output_id == id
                            && step
                                .access
                                .workspace_input
                                .as_ref()
                                .is_some_and(|n| execution.inputs.get(n) == Some(&c.workspace))
                    }))
                || step
                    .inputs
                    .iter()
                    .filter(|(port, _)| {
                        !step.access.workspace_input_internal
                            || step.access.workspace_input.as_ref() != Some(*port)
                    })
                    .any(|(_, b)| match b {
                        InputBinding::Source { source } if source.step != "$input" => {
                            within(pointer, &source.pointer)
                                && instance
                                    .steps
                                    .iter()
                                    .find(|e| e.step == source.step)
                                    .and_then(|e| e.outputs.get(&source.port))
                                    == Some(&id)
                        }
                        InputBinding::Material { material_ref } => material_ref == &id,
                        _ => false,
                    });
            let supplemental = if authorized {
                None
            } else if let Some(reads) =
                self.supplemental_material_read(instance, execution, &id, pointer)?
            {
                Some(reads)
            } else {
                crate::workflow_delegation::previous_basis(
                    self, instance, step, execution, &id, pointer,
                )?
            };
            require(
                authorized || supplemental.is_some(),
                unreadable(&id, pointer, &readable(&instance.steps, step, execution)),
            )?;
            if let Some(supplemental) = supplemental {
                reads = reads.merge(supplemental.versions().iter().cloned())?;
            }
            let selected = one(self.store.as_ref(), "governance", &id)?;
            let row = restored(self, &selected)?;
            require(
                row.immutable
                    && row.scope.project_id() == Some(request.project_id.as_str())
                    && matches!(row.r#type.as_str(), "workflow_output" | "typed_material")
                    && (row.r#type != "typed_material"
                        || row.data["root_instance_id"] == instance.root_instance_id),
                "产物不属于原项目与流程根",
            )?;
            if let Some(rework) = recovery_report {
                require(
                    row.r#type == "workflow_output"
                        && row.data["provenance"]["kind"] == "platform"
                        && row.data["provenance"]["tool"]
                            .as_str()
                            .and_then(crate::handler_registry::handler_semantics)
                            .is_some_and(|s| s.emits_verification_report)
                        && row.data["execution_id"] == rework.assessment["failed_execution_id"],
                    "恢复报告不属于原独立测试执行",
                )?;
            }
            if let Some(rework) = review_report {
                require(
                    row.r#type == "workflow_output"
                        && rework.assessment["review_execution_id"]
                            .as_str()
                            .is_none_or(|exec_id| row.data["execution_id"] == exec_id),
                    "评审报告不属于原拒绝评审执行",
                )?;
            }
            if rework_producer.is_some() {
                require(row.r#type == "workflow_output", "返工原产物不是工作流输出")?;
            }
            reads = reads.merge([version(&selected)])?;
            let value = row.data["value"]
                .pointer(pointer)
                .ok_or_else(|| err("invalid_params", "产物字段不存在"))?;
            let body = value.to_string();
            let mut offset = (p["offset"].as_u64().unwrap_or(0) as usize).min(body.len());
            while !body.is_char_boundary(offset) {
                offset -= 1;
            }
            if body.len() > budget || offset > 0 {
                let mut end = (offset + budget).min(body.len());
                while !body.is_char_boundary(end) {
                    end -= 1;
                }
                let mut data = row.data.clone();
                data.as_object_mut().unwrap().remove("value");
                outputs.push(json!({"id":row.id,"value_digest":configuration_hash(value),"data":data,"value_chunk":&body[offset..end],"offset":offset,"next_offset":if end<body.len(){Some(end)}else{None},"total_bytes":body.len()}));
            } else {
                let mut out = json!(row);
                out["data"]["value"] = value.clone();
                out["value_digest"] = json!(configuration_hash(value));
                outputs.push(out);
            }
        }
        Ok((json!({"outputs":outputs}), reads))
    }
}

fn normalize_content_report_draft(value: &Value) -> Result<Option<Value>> {
    if let Some(encoded) = value.as_str() {
        let decoded: Value = serde_json::from_str(encoded)
            .map_err(|e| err("invalid_params", format!("内容检查草稿 JSON 无效: {e}")))?;
        require(decoded.is_object(), "内容检查草稿 JSON 必须是对象")?;
        return Ok(Some(decoded));
    }

    // Untyped tool arguments can serialize integer coordinates as strings.
    // Normalize only those fields; persisted reports still use the typed contract.
    let mut draft = value.clone();
    let mut changed = false;
    for check in draft
        .get_mut("checks")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        for location in check
            .get_mut("locations")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let Some(locator) = location.get_mut("locator").and_then(Value::as_object_mut) else {
                continue;
            };
            if !matches!(
                locator.get("type").and_then(Value::as_str),
                Some("lines" | "characters")
            ) {
                continue;
            }
            for field in ["start", "end"] {
                if let Some(coordinate) = locator.get_mut(field)
                    && let Some(raw) = coordinate.as_str()
                    && let Ok(number) = raw.parse::<usize>()
                    && number.to_string() == raw
                {
                    *coordinate = json!(number);
                    changed = true;
                }
            }
        }
    }
    Ok(changed.then_some(draft))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_report_draft_transport_preserves_evidence_coordinates() {
        let source = json!("first\nsecond");
        let target = EvidenceTarget {
            source_ref: "frozen-input".into(),
            value_digest: configuration_hash(&source),
            value: source,
        };
        let mut draft = json!({"approve":true,"summary":"checked","checks":[{
            "key":"check","passed":true,"evidence":"read the second line","locations":[{
                "source_ref":target.source_ref,"value_digest":target.value_digest,
                "locator":{"type":"lines","start":"2","end":"2"},"quote":"second"
            }]
        }]});
        assert!(serde_json::from_value::<ContentCheckReport>(draft.clone()).is_err());
        let transported = normalize_content_report_draft(&draft).unwrap().unwrap();
        let report = serde_json::from_value::<ContentCheckReport>(transported).unwrap();
        report.checks[0].locations[0]
            .verify(std::slice::from_ref(&target))
            .unwrap();

        let location = &mut draft["checks"][0]["locations"][0];
        location["locator"] = json!({"type":"json_pointer","pointer":""});
        location.as_object_mut().unwrap().remove("quote");
        let transported = normalize_content_report_draft(&json!(draft.to_string()))
            .unwrap()
            .unwrap();
        let report = serde_json::from_value::<ContentCheckReport>(transported).unwrap();
        report.checks[0].locations[0]
            .verify(std::slice::from_ref(&target))
            .unwrap();

        draft["checks"][0]["locations"][0]["locator"]["pointer"] = json!({});
        assert!(normalize_content_report_draft(&draft).unwrap().is_none());
        assert!(serde_json::from_value::<ContentCheckReport>(draft).is_err());
    }
}
