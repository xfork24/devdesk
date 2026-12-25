//! A workflow can check a draft against a frozen Delivery only. The management
//! workspace can also check proposed definitions, using the full source schema.
use crate::*;
use std::collections::BTreeMap;

/// Purpose under which the factory catalog selects the step variant of `spec.lint`: the same
/// handler with the narrower schema and usage a workflow step needs. The variant is a
/// published tool revision of the installed factory catalog, so the provider view never
/// depends on what a project happens to have installed.
const WORKFLOW_VARIANT: &str = "spec.lint.workflow_step";

fn workflow_variant() -> Result<ToolDefinition> {
    crate::selected_tools(WORKFLOW_VARIANT)?
        .into_iter()
        .next()
        .ok_or_else(|| err("invalid_template", "出厂目录未选定 spec.lint 的工作流变体"))
}

fn usage(variant: &ToolDefinition) -> &str {
    variant.description.as_deref().unwrap_or_default()
}

/// In a workflow step, a tool bound to the variant's handler is offered as the published step
/// variant. The frozen capability and the Host's original schema and authority checks stay as
/// they are; only the provider view is selected here, never rewritten.
pub fn workflow_lint_schema(definition: &ToolDefinition, work: WorkType) -> Result<Option<Value>> {
    if work != WorkType::Workflow || definition.implementation != "platform" {
        return Ok(None);
    }
    let variant = workflow_variant()?;
    if definition.handler_id() == variant.handler_id()
        && definition.input_schema["properties"]["text_edit"].is_object()
    {
        let mut schema = variant.input_schema;
        for key in ["port", "text_edit"] {
            schema["properties"][key] = definition.input_schema["properties"][key].clone();
        }
        schema["description"] = json!(
            "传 delivery_ref，另选 value、edits、text_edit 之一。文本优先传 port 和 value，校验通过后只交 output_reference。分段请用 text_edit。"
        );
        return Ok(Some(schema));
    }
    Ok((definition.handler_id() == variant.handler_id()).then(|| variant.input_schema.clone()))
}

pub(crate) fn guidance(outputs: &BTreeMap<String, PortDefinition>) -> Result<String> {
    let variant = workflow_variant()?;
    let examples = outputs
        .iter()
        .take(8)
        .map(|(port, decl)| format!("{port} → {}", decl.delivery_ref))
        .collect::<Vec<_>>()
        .join("，");
    Ok(if examples.is_empty() {
        usage(&variant).into()
    } else {
        format!(
            "{} 当前输出 {}",
            usage(&variant),
            examples.chars().take(512).collect::<String>()
        )
    })
}

/// Whether the call runs the variant's handler. Without the factory catalog nothing is
/// collapsed early; the shared checker still sees the call.
fn is_lint(definition: &ToolDefinition) -> bool {
    definition.implementation == "platform"
        && workflow_variant().is_ok_and(|variant| variant.handler_id() == definition.handler_id())
}

/// Only collapse deterministic failures *before* a draft can be inspected.
/// Preserve the actual arguments in the request ledger. A new object draft,
/// even one with bad content, must always reach the shared Spec checker.
pub(crate) fn invalid_call(
    instance: &ConfiguredWorkflowInstance,
    execution: &StepExecution,
    request: &PlatformToolRequest,
) -> Option<(String, Error)> {
    if !is_lint(&request.definition) {
        return None;
    }
    let outputs = &instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.node_id == execution.node_id)?
        .outputs;
    let args = &request.arguments;
    let reference = args["delivery_ref"].as_str().unwrap_or_default();
    if args.get("text_edit").is_some() {
        return None;
    }
    let mismatch = shape_error(args, outputs, || {
        instance
            .plan
            .definitions
            .get(reference)
            .is_some_and(|d| d.data["content_schema"]["type"] == "object")
    })?;
    let key = configuration_hash(&(
        "invalid-workflow-lint/v1",
        &request.definition_ref,
        &execution.contract_digest,
        reference,
        mismatch,
    ));
    Some((
        key,
        err(
            "schema_validation",
            format!("{mismatch}。{}", guidance(outputs).ok()?),
        ),
    ))
}

fn shape_error(
    args: &Value,
    outputs: &BTreeMap<String, PortDefinition>,
    requires_object: impl FnOnce() -> bool,
) -> Option<&'static str> {
    let reference = args["delivery_ref"].as_str().unwrap_or_default();
    let edits = args.get("edits");
    if args.get("value").is_some() == edits.is_some() {
        return Some("value 与 edits 须二选一：首次放完整草稿用 value，局部修改或分段提交用 edits");
    }
    if reference.trim().is_empty() {
        return Some("缺少有效的 delivery_ref");
    }
    if args.as_object()?.len() != 2 + usize::from(args["port"].is_string()) {
        return Some("工作流不接受额外参数");
    }
    if edits.is_some() {
        return (!requires_object()).then_some("该交付不是 JSON 对象，请用 value 提交完整内容");
    }
    // Some providers serialize the draft as a JSON string. A syntax error
    // depends on the actual draft: keep its argument hash and let the shared
    // reader report the parser location. Only collapse a known type mismatch.
    if let Some(encoded) = args["value"].as_str()
        && !encoded.trim_start().starts_with('{')
        && outputs.values().any(|p| p.delivery_ref == reference)
        && !outputs
            .values()
            .any(|p| p.delivery_ref == reference && p.content_checks)
        && requires_object()
    {
        return Some("value 要求 JSON 对象，保留 delivery_ref 并直接传入草稿对象");
    }
    None
}

/// A text edit targets one frozen output, never a same-named input or another port.
/// The extension store compares the version again inside its write transaction.
pub(super) struct TextDraft {
    pub value: Value,
    pub read: Option<Value>,
    port: String,
    key: String,
    version: u64,
    command: String,
    replay: bool,
}

fn edit_text(old: &str, edit: &Value) -> Result<String> {
    let chunk = edit["text"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "text_edit.text 须为文本"))?;
    match edit["action"].as_str() {
        Some("append") => Ok(format!("{old}{chunk}")),
        Some("replace") => {
            let start = edit["start"].as_u64().unwrap_or(u64::MAX);
            let end = edit["end"].as_u64().unwrap_or(u64::MAX);
            require(
                start <= end && end <= old.chars().count() as u64,
                "替换范围须为原正文的字符区间 [start,end)",
            )?;
            Ok(old
                .chars()
                .take(start as usize)
                .chain(chunk.chars())
                .chain(old.chars().skip(end as usize))
                .collect())
        }
        _ => Err(err(
            "invalid_params",
            "text_edit.action 须为 read、append 或 replace",
        )),
    }
}

pub(super) fn text_draft(
    engine: &Engine,
    request: &PlatformToolRequest,
    execution: &StepExecution,
    step: &StepDefinition,
    delivery: &ConfigurationRecord,
) -> Result<Option<TextDraft>> {
    let args = &request.arguments;
    let edit = args.get("text_edit");
    let port = args.get("port");
    let capable = request.definition.input_schema["properties"]["text_edit"].is_object();
    let text = matches!(
        delivery.data["format"].as_str(),
        Some("markdown" | "text" | "diff")
    );
    if !capable || !text {
        require(
            edit.is_none()
                && port.is_none_or(|v| {
                    capable
                        && v.as_str().is_some_and(|key| {
                            step.outputs
                                .get(key)
                                .is_some_and(|p| p.delivery_ref == delivery.id)
                        })
                }),
            "仅文本支持 text_edit，port 必须对应当前交付类型",
        )?;
        return Ok(None);
    }
    let mut ports = step
        .outputs
        .iter()
        .filter(|(_, p)| p.delivery_ref == delivery.id && !p.content_checks);
    let Some((first, _)) = ports.next() else {
        require(
            edit.is_none() && port.is_none(),
            "只能分段校验本步骤声明的文本输出",
        )?;
        return Ok(None);
    };
    let name = port.and_then(Value::as_str).unwrap_or(first);
    require(
        (port.is_some() || ports.next().is_none())
            && step
                .outputs
                .get(name)
                .is_some_and(|p| p.delivery_ref == delivery.id && !p.content_checks),
        "请用 port 指明与 delivery_ref 对应的输出端口",
    )?;
    let key = crate::agent_output::port_key(&execution.id, name, &delivery.id);
    let last = engine
        .store
        .extension_state_get(crate::agent_output::LINTED_VALUES, &key)?;
    let version = last.as_ref().map_or(0, |v| v.revision);
    // A retry may read its own port's previous draft. A returned output
    // is also a possible starting point, never an already validated result.
    let inherited = if last.is_none() && edit.is_some() {
        if let Some(id) = execution.rework.iter().find_map(|r| r.outputs.get(name)) {
            let row = crate::platform_facts::one(engine.store.as_ref(), "governance", id)?;
            let record = crate::platform_facts::restored(engine, &row)?;
            require(record.r#type == "workflow_output", "返工底稿不是正式交付")?;
            Some(record.data["value"].clone())
        } else if let Some(prev) = execution.previous_execution_id.as_deref() {
            engine
                .store
                .extension_state_get(
                    crate::agent_output::LINTED_VALUES,
                    &crate::agent_output::port_key(prev, name, &delivery.id),
                )?
                .map(|r| r.value["value"].clone())
        } else {
            None
        }
    } else {
        None
    };
    let old = last
        .as_ref()
        .map(|v| &v.value["value"])
        .or(inherited.as_ref())
        .and_then(Value::as_str)
        .unwrap_or_default();
    let command = configuration_hash(&(&request.caller, &request.execution_id, args));
    let replay = last.as_ref().is_some_and(|v| v.value["command"] == command);
    let mut draft = TextDraft {
        key,
        port: name.into(),
        version,
        command,
        replay,
        read: None,
        value: json!(old),
    };
    if let Some(edit) = edit {
        require(
            args.get("value").is_none() && args.get("edits").is_none(),
            "分段操作与完整值不能同时提交",
        )?;
        if edit["action"] == "read" {
            draft.read = Some(json!({"port":name,"draft_revision":version,"text":old}));
        } else if !replay {
            if edit["revision"] != version {
                return Err(err(
                    "draft_edit_refused",
                    format!("草稿版本已变化，当前为 {version}，请先 read"),
                ));
            }
            draft.value = json!(edit_text(old, edit)?);
        }
    } else {
        require(
            args["value"].is_string() && args.get("edits").is_none(),
            "文本端口用 value 提交完整字符串",
        )?;
        draft.value = args["value"].clone();
    }
    Ok(Some(draft))
}
impl TextDraft {
    pub fn save(
        &self,
        engine: &Engine,
        execution: &StepExecution,
        delivery: &ConfigurationRecord,
        value: &Value,
        report: &mut Value,
    ) -> Result<()> {
        let revision = if self.replay {
            self.version
        } else {
            engine.store.extension_state_put(crate::agent_output::LINTED_VALUES,&self.key,Some(self.version),
                &json!({"command":self.command,"execution_id":execution.id,"delivery_ref":delivery.id,"port":self.port,
                    "value":value,"validated":report["structure_valid"]==true}))?.revision
        };
        report["draft_revision"] = json!(revision);
        report["port"] = json!(self.port);
        Ok(())
    }
}

#[test]
fn text_ranges_preserve_unicode_newlines_and_code() {
    let old = "中文🌿\n";
    let a = edit_text(old, &json!({"action":"append","text":"\"code\""})).unwrap();
    assert_eq!(
        edit_text(
            &a,
            &json!({"action":"replace","start":1,"end":2,"text":"A"})
        )
        .unwrap(),
        "中A🌿\n\"code\""
    );
    assert!(
        edit_text(
            old,
            &json!({"action":"replace","start":0,"end":6,"text":""})
        )
        .is_err()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_drafts_keep_their_own_operation_and_parser_error() {
        let outputs: BTreeMap<String, PortDefinition> =
            serde_json::from_value(json!({"result":{"delivery_ref":"draft:1"}})).unwrap();
        for encoded in [r#"{"a":1"#, r#"{"b":2"#, r#"{"a":1}"#] {
            let args = json!({"delivery_ref":"draft:1","value":encoded});
            assert_eq!(shape_error(&args, &outputs, || true), None);
        }
        let array = json!({"delivery_ref":"draft:1","value":"[]"});
        assert!(shape_error(&array, &outputs, || true).is_some());
        assert!(shape_error(&array, &outputs, || false).is_none());
    }

    #[test]
    fn a_call_carries_a_whole_draft_or_edits_of_a_json_draft() {
        let outputs = BTreeMap::new();
        let edits = json!([{"path":"/a","value":1}]);
        let shape = |args: Value, object: bool| shape_error(&args, &outputs, || object);
        assert_eq!(
            shape(json!({"delivery_ref":"draft:1","edits":edits}), true),
            None
        );
        assert!(shape(json!({"delivery_ref":"draft:1","edits":edits}), false).is_some());
        assert!(
            shape(
                json!({"delivery_ref":"draft:1","edits":edits,"value":{}}),
                true
            )
            .is_some()
        );
        assert!(shape(json!({"delivery_ref":"draft:1"}), true).is_some());
    }

    fn tool(source: &str) -> ToolDefinition {
        let source: Value = serde_json::from_str(source).unwrap();
        serde_json::from_value(source["data"].clone()).unwrap()
    }

    /// A step's frozen capability names `spec.lint:2` and its arguments are checked against
    /// that schema, so whatever the step view offers has to be a field the original takes.
    #[test]
    fn the_published_step_variant_offers_only_what_the_original_accepts() {
        let v2 = tool(include_str!(
            "../../../../kernel/core/tools/builtin-tool-spec-lint-v2.json"
        ));
        let variant = tool(include_str!(
            "../../../../kernel/core/tools/builtin-tool-workflow-spec-lint-v1.json"
        ));
        assert_eq!(variant.handler_id(), v2.handler_id());
        assert_eq!(variant.qualified_name, v2.qualified_name);
        let fields = |tool: &ToolDefinition| tool.input_schema["properties"].clone();
        for (name, field) in fields(&variant).as_object().unwrap() {
            assert_eq!(fields(&v2)[name]["type"], field["type"], "{name}");
        }
        assert_eq!(fields(&variant)["edits"], fields(&v2)["edits"]);
        assert_eq!(usage(&variant), variant.input_schema["description"]);
        assert!(
            workflow_lint_schema(&v2, WorkType::Discussion)
                .unwrap()
                .is_none()
        );
    }
}
