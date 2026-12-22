//! A managed domain delivery stays on the original root. Approval of a
//! definition never grants access to another project or to sample files.
use super::*;
use devdesk_core::workflow_delegation::OfferBasis;
use devdesk_domain::{StepExecution, domain_entity_key};

fn managed_steps(steps: &[devdesk_domain::StepDefinition]) -> bool {
    steps.iter().any(|s| {
        matches!(
            &s.executor,
            devdesk_domain::StepExecutor::Tool { tool_ref, arguments, .. }
            // A store installs the factory catalog when it opens; without it nothing is selected.
            if devdesk_core::tool_selected("package.prepare.managed", Some(tool_ref.as_str()))
                .unwrap_or(false)
                && arguments.contains_key("definition")
        )
    })
}

pub(super) fn managed(root: &WorkflowHeaderFacts) -> bool {
    managed_steps(&root.instance.plan.document.steps)
}

mod draft_lint;

pub(in crate::domains) fn prepare_delivery_lint(
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    delivery_ref: &str,
    value: &Value,
) -> Result<(Option<Value>, Vec<String>)> {
    let steps = &resources.instance.plan.document.steps;
    if !managed_steps(steps) {
        return Ok((None, Vec::new()));
    }
    let output = steps.iter().any(|s| {
        s.node_id == resources.execution.node_id
            && s.outputs
                .values()
                .any(|port| port.delivery_ref == delivery_ref)
    });
    let draft = resources.execution.inputs.get("draft");
    draft_lint::prepare(draft, output, value)
}

// Bind validation to the exact port consumed by the frozen decision, never
// to a model's choice of field names or a hard-coded reviewer step name.
pub(in crate::domains) fn validate_delivery_port(
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    port: &str,
    value: &Value,
) -> Result<()> {
    let execution = &resources.execution;
    for consumer in &resources.instance.plan.document.steps {
        if !consumer.tags.iter().any(|t| t == "decision-audit:findings") {
            continue;
        }
        if let Some(devdesk_domain::InputBinding::Source { source }) =
            consumer.inputs.get("findings")
            && source.step == execution.step
            && source.port == port
            && source.pointer.is_empty()
        {
            super::coverage::review(value)?;
        }
        if consumer.node_id == execution.node_id
            && port == "result"
            && let Some(audit) = execution.inputs.get("findings")
        {
            super::coverage::validate(audit, value)?;
        }
    }
    Ok(())
}

pub(in crate::domains) fn lint_delivery(
    _engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    delivery_ref: &str,
    value: &Value,
) -> Result<Vec<String>> {
    if let Some(step) = resources
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.node_id == resources.execution.node_id)
    {
        for (port, spec) in &step.outputs {
            if spec.delivery_ref == delivery_ref
                && !spec.content_checks
                && let Err(error) = validate_delivery_port(resources, port, value)
            {
                return Ok(vec![error.message]);
            }
        }
    }
    if !managed_steps(&resources.instance.plan.document.steps)
        || !value.is_object()
        || value["verification"]["kind"] != "service"
        || !value["blueprint"]["items"].is_array()
    {
        return Ok(Vec::new());
    }
    let mut issues = Vec::new();
    if let Err(error) = check_service_route(value) {
        issues.push(error.message);
    }
    if let Err(error) = check_public_rejection_reasons(value) {
        issues.push(error.message);
    }
    if let Err(error) = super::case_files::check(value) {
        issues.push(error.message);
    }
    issues.extend(draft_lint::issues(value));
    issues.extend(super::acceptance_criteria::manifest_issues(value));
    issues.extend(super::acceptance_criteria::material_issues(value));
    issues.extend(super::acceptance_criteria::page_issues(value));
    issues.extend(blueprint_issues(
        &resources.instance.plan.document.steps,
        value,
    ));
    if let Err(error) = check_service_namespace(value) {
        issues.push(error.message);
    }
    let contract = &value["contract"];
    if !["business_id", "service", "version"]
        .iter()
        .all(|k| contract[*k] == value["verification"][*k])
    {
        issues
            .push("contract 与 verification 的 business_id、service、version 必须完全一致".into());
    }
    let brief = resources.execution.inputs.get("brief");
    // The H1 gate's change-scope rule on the same baseline the brief carries.
    if let Some(baseline) = brief
        .map(|b| &b["baseline"])
        .filter(|b| b["source"].is_object())
        && value.get("extension").is_some()
        && let Err(error) = super::extension::check_merge(baseline, value)
    {
        issues.push(error.message);
    }
    let extend = brief.map_or_else(
        || value.get("extension").is_some(),
        |b| b.get("baseline").is_some(),
    );
    if let Some(brief) = brief {
        if extend != brief.get("business").is_some() || extend != value.get("extension").is_some() {
            issues.push(
                "扩展字段 extension 必须与接入申请的基线状态（新建/增设/修改）保持一致".into(),
            );
        }
        if brief.get("intent").is_some()
            && (brief["frontend"] != contract["frontend"]
                || brief["delivery_modes"] != contract["delivery_modes"]
                || !matches!(
                    (
                        brief["intent"].as_str(),
                        value["extension"]["intent"].as_str()
                    ),
                    (Some("create"), None)
                        | (Some("add"), Some("extend"))
                        | (Some("modify"), Some("modify"))
                ))
        {
            issues.push(
                "服务契约的 frontend、delivery_modes 或 extension.intent 与接入申请（brief）不符"
                    .into(),
            );
        }
    }
    if extend {
        let baseline = contract["baseline_commit"].as_str().unwrap_or_default();
        if baseline.len() != 40
            || !baseline.bytes().all(|b| b.is_ascii_hexdigit())
            || value["extension"]["commit"].as_str() != Some(baseline)
        {
            issues.push("增设或修改已有服务时，contract.baseline_commit 必填且必须与 extension.commit 的 40 位提交哈希一致".into());
        }
    } else if let Some(baseline) = contract.get("baseline_commit").and_then(Value::as_str)
        && (baseline.len() != 40 || !baseline.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        issues.push(
            "若填写 contract.baseline_commit，必须是 40 位十六进制提交哈希；新建服务无基线时可省略"
                .into(),
        );
    }
    if let Err(error) = validate_cases(&value["verification"], extend) {
        issues.push(error.message);
    }
    if let Some(draft) = resources.execution.inputs.get("draft") {
        if draft["verification"] != value["verification"]
            || draft["extension"] != value["extension"]
        {
            issues.push("验收约定或增量范围与独立复核的设计不一致，请退回设计和复核".into());
        } else if let Err(error) = check_service_draft(draft, value) {
            issues.push(error.message);
        }
    }
    Ok(issues)
}
/// The H1 gate's blueprint rules, read from the same frozen `decision-map:`
/// step tags the gate uses, so a producer's `spec.lint` gives the refusal the
/// gate would give (for example a `reference` item without `refs`).
fn blueprint_issues(steps: &[devdesk_domain::StepDefinition], value: &Value) -> Vec<String> {
    steps
        .iter()
        .flat_map(|s| s.tags.iter())
        .filter_map(|t| t.strip_prefix("decision-map:"))
        .filter_map(|rule| super::coverage::mapped(rule, value).err())
        .map(|error| error.message)
        .collect()
}

pub(super) fn decision_tag(unified: bool) -> &'static str {
    if unified {
        "required-decision:definition"
    } else {
        "required-decision:requirements"
    }
}
pub(super) fn relevant(definition: &Value, method: &str) -> bool {
    definition["blueprint"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| {
            item["method"] == method
                && definition.get("extension").is_none_or(|ext| {
                    ["added", "changed"].iter().any(|k| {
                        ext[k]
                            .as_array()
                            .is_some_and(|ids| ids.contains(&item["id"]))
                    })
                })
        })
}

pub(super) fn validate_cases(plan: &Value, extension: bool) -> Result<()> {
    let service = plan["kind"] == "service";
    if service {
        text(plan, "business_id")?;
        text(plan, "service")?;
        text(&plan["pilot"], "source")?;
        text(&plan["pilot"], "subject")?;
        require(
            plan["version"].as_u64().is_some_and(|v| v > 0)
                && plan["first"]["input"].is_object()
                && plan["first"]["expected"].is_object()
                && plan["pilot"]
                    .get("ttl_seconds")
                    .is_none_or(|v| v.as_u64().is_some_and(|n| (60..=86400).contains(&n))),
            "试点服务版本、期限或首单预期无效",
        )?;
    } else {
        for k in ["workflow_ref", "input_type", "output_type"] {
            text(plan, k)?;
        }
    }
    let cases = plan["cases"]
        .as_array()
        .ok_or_else(|| err("invalid_params", "缺少试装样例"))?;
    let fields = plan["result_fields"]
        .as_array()
        .ok_or_else(|| err("invalid_params", "缺少首单核验字段"))?;
    require(
        !fields.is_empty()
            && fields
                .iter()
                .all(|s| s.as_str().is_some_and(|k| !k.trim().is_empty())),
        "需要实际结果字段",
    )?;
    if service {
        require(
            fields
                .iter()
                .all(|key| !plan["first"]["expected"][key.as_str().unwrap()].is_null()),
            "首单预期必须逐项覆盖核验字段",
        )?;
    }
    for kind in ["positive", "negative", "holdout", "regression"] {
        if kind == "regression" && !extension {
            continue;
        }
        require(
            cases.iter().any(|v| v["kind"] == kind),
            format!("缺少验收样例 {kind}"),
        )?;
    }
    for (i, case) in cases.iter().enumerate() {
        if let Some(entry) = case.get("entry") {
            require(
                case["kind"] == "regression" && extension,
                "仅扩展回归允许指定原业务入口",
            )?;
            if service {
                text(entry, "service")?;
                require(
                    entry["version"].as_u64().is_some_and(|n| n > 0),
                    "原业务服务版本无效",
                )?;
            } else {
                for k in ["standard_ref", "workflow_ref", "input_type", "output_type"] {
                    text(entry, k)?;
                }
            }
        }
        let keys = if case.get("entry").is_some() {
            case["entry"]["result_fields"]
                .as_array()
                .filter(|k| !k.is_empty())
                .ok_or_else(|| err("invalid_params", "缺少原业务核验字段"))?
        } else {
            fields
        };
        require(
            matches!(
                case["kind"].as_str(),
                Some("positive" | "negative" | "holdout" | "regression")
            ) && case["input"].is_object()
                && !cases[..i].iter().any(|v| same_submission(v, case, service))
                && if case["kind"] == "negative" {
                    case["expected"] == json!({}) && text(case, "reason").is_ok()
                } else {
                    keys.iter().all(|f| {
                        case["expected"]
                            .get(f.as_str().unwrap_or_default())
                            .is_some_and(|v| !v.is_null())
                    })
                },
            "试装样例须独立（同一服务允许用不同预期验证连续重交），正例应覆盖所有核验字段，拒绝样例不得有产物",
        )?;
    }
    Ok(())
}

/// A stateful service can require an identical second submission, e.g. to
/// exercise a daily sequence. This exception is for a later regression with
/// different expected data, never for a holdout or a duplicate positive.
fn same_submission(a: &Value, b: &Value, service: bool) -> bool {
    if service
        && a["kind"] == "positive"
        && b["kind"] == "regression"
        && a["expected"].as_object().is_some_and(|fields| {
            fields
                .iter()
                .any(|(key, first)| b["expected"].get(key).is_some_and(|next| first != next))
        })
    {
        return false;
    }
    a["input"] == b["input"]
        && a["files"] == b["files"]
        && a["responses"] == b["responses"]
        && !(service
            && a["interaction_mode"].is_string()
            && b["interaction_mode"].is_string()
            && a["interaction_mode"] != b["interaction_mode"])
        && (!service || a["entry"] == b["entry"])
}
/// Items in this change marked `method=platform`: a capability L0/L1 lacks.
fn missing_platform_items(definition: &Value) -> Vec<String> {
    definition["blueprint"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            item["method"] == "platform"
                && definition.get("extension").is_none_or(|ext| {
                    ["added", "changed"].iter().any(|k| {
                        ext[k]
                            .as_array()
                            .is_some_and(|ids| ids.contains(&item["id"]))
                    })
                })
        })
        .map(|item| item["id"].as_str().unwrap_or("?").to_owned())
        .collect()
}

fn check_service_route(definition: &Value) -> Result<()> {
    let missing = missing_platform_items(definition);
    require(
        missing.is_empty(),
        format!(
            "先核对本次变更依赖的平台能力，补齐后重新复核：{} 标为 method=platform，表示 L0/L1 平台缺少、须新建的能力，会阻断签署。复用平台现有能力（如 OCR recognize、表格写出）请改为 method=reference，并在 refs 写出所用平台能力修订（如 builtin-tool-material-process:4）；须由领域包代码实现的改为 method=domain",
            missing.join("、")
        ),
    )?;
    let development = relevant(definition, "domain");
    match definition["delivery_route"].as_str() {
        Some("delegated") => require(
            development,
            "委托研发须在本次设计的新增或变更范围列明实际待开发领域项（method=domain）",
        ),
        Some("direct") => require(
            !development && definition.get("extension").is_none(),
            "直接装配仅适用于无待开发领域项的新包，增量业务须复核实际变更和研发路线",
        ),
        _ => Err(err("invalid_params", "未选择受管交付路线")),
    }
}

// The trial matches a literal public error fragment. A delegated implementer
// receives the signed contract, never the private examples or review notes.
pub(super) fn check_public_rejection_reasons(definition: &Value) -> Result<()> {
    if definition["delivery_route"] != "delegated" {
        return Ok(());
    }
    let public = definition["contract"]["exceptions"]
        .as_str()
        .unwrap_or_default();
    for case in definition["verification"]["cases"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if case["kind"] != "negative" {
            continue;
        }
        require(
            case["reason"]
                .as_str()
                .is_some_and(|fragment| !fragment.trim().is_empty() && public.contains(fragment)),
            "反例 reason 须是签署契约 exceptions 中对外返回的错误码或原文片段。核验说明和内部引用请留在复核记录",
        )?;
    }
    Ok(())
}

pub(super) fn check_service_namespace(definition: &Value) -> Result<()> {
    let domain = text(&definition["blueprint"], "domain")?;
    let service = text(&definition["contract"], "service")?;
    let prefix = format!("{domain}.");
    require(
        service.starts_with(&prefix) && service.len() > prefix.len(),
        format!(
            "服务标识 contract.service（{service}）必须以领域标识加点号开头（{domain}.<服务名>），并与 verification.service 保持一致"
        ),
    )
}

fn is_cjk_or_fullwidth(ch: char) -> bool {
    matches!(
        ch,
        '\u{3000}'..='\u{303F}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FFEF}'
    )
}

fn normalize_prose_whitespace(raw: &str) -> String {
    let lines: Vec<String> = raw
        .replace("\r\n", "\n")
        .split('\n')
        .map(|line| {
            let trimmed = line.trim();
            let mut out = String::with_capacity(trimmed.len());
            let mut pending_space = false;
            let mut last_char: Option<char> = None;
            for ch in trimmed.chars() {
                if ch.is_whitespace() {
                    pending_space = !out.is_empty();
                    continue;
                }
                if pending_space {
                    let drop_space =
                        last_char.is_some_and(is_cjk_or_fullwidth) || is_cjk_or_fullwidth(ch);
                    if !drop_space {
                        out.push(' ');
                    }
                    pending_space = false;
                }
                out.push(ch);
                last_char = Some(ch);
            }
            out
        })
        .collect();
    lines.join("\n")
}

fn is_prose_key(key: &str) -> bool {
    matches!(
        key,
        "facts"
            | "changes"
            | "summary"
            | "title"
            | "rules"
            | "boundaries"
            | "inputs"
            | "outputs"
            | "notes"
            | "acceptance"
            | "evidence"
            | "name"
            | "question"
            | "answer"
            | "reference"
    )
}

fn is_strict_machine_key(key: &str) -> bool {
    matches!(
        key,
        "service"
            | "version"
            | "business_id"
            | "frontend"
            | "delivery_modes"
            | "service_schema"
            | "requires_rpc"
            | "exceptions"
            | "baseline_commit"
            | "package_dir"
            | "mode"
            | "revision"
            | "id"
            | "method"
            | "links"
            | "refs"
            | "verification"
            | "extension"
            | "model_revision"
            | "delivery_route"
    )
}

fn first_diff_path(
    draft: &Value,
    definition: &Value,
    path: &str,
    prose_ok: bool,
) -> Option<String> {
    if draft == definition {
        return None;
    }
    match (draft, definition) {
        (Value::String(a), Value::String(b)) if prose_ok => {
            if normalize_prose_whitespace(a) == normalize_prose_whitespace(b) {
                None
            } else {
                Some(path.to_owned())
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Some(path.to_owned());
            }
            for (index, (left, right)) in a.iter().zip(b.iter()).enumerate() {
                let child = format!("{path}[{index}]");
                if let Some(diff) = first_diff_path(left, right, &child, prose_ok) {
                    return Some(diff);
                }
            }
            None
        }
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                let child = format!("{path}.{key}");
                let child_prose = if is_strict_machine_key(key) {
                    false
                } else if is_prose_key(key) {
                    true
                } else {
                    prose_ok
                };
                match (a.get(key), b.get(key)) {
                    (Some(left), Some(right)) => {
                        if let Some(diff) = first_diff_path(left, right, &child, child_prose) {
                            return Some(diff);
                        }
                    }
                    _ => return Some(child),
                }
            }
            None
        }
        _ => Some(path.to_owned()),
    }
}

fn check_service_draft(draft: &Value, definition: &Value) -> Result<()> {
    let mut changed = Vec::new();
    let mut diffs = Vec::new();
    for key in [
        "blueprint",
        "contract",
        "model_revision",
        "changes",
        "delivery_route",
    ] {
        let prose_ok = is_prose_key(key);
        if let Some(path) = first_diff_path(&draft[key], &definition[key], key, prose_ok) {
            changed.push(key);
            diffs.push(path);
        }
    }
    require(
        changed.is_empty(),
        format!(
            "签署稿与独立复核的设计不一致，请核对 {}（差异字段：{}）",
            changed.join("、"),
            diffs.join("、")
        ),
    )
}

pub(super) fn validate_definition(
    workspace: &Workspace,
    engine: &Engine,
    step: &StepExecution,
    definition: &Value,
) -> Result<()> {
    let brief = step
        .inputs
        .get("brief")
        .ok_or_else(|| err("invalid_params", "缺少接入申请"))?;
    let extend = brief.get("baseline").is_some();
    require(
        extend == brief.get("business").is_some()
            && extend == definition.get("extension").is_some()
            && step.inputs.get("draft").is_some_and(|d| {
                d["verification"] == definition["verification"]
                    && d["extension"] == definition["extension"]
            }),
        "验收约定或增量范围与独立复核的设计不一致，请退回设计和复核",
    )?;
    if definition["verification"]["kind"] == "service" {
        let contract = &definition["contract"];
        check_service_draft(&step.inputs["draft"], definition)?;
        check_service_route(definition)?;
        check_public_rejection_reasons(definition)?;
        super::case_files::check(definition)?;
        let mut unfit = super::acceptance_criteria::manifest_issues(definition);
        unfit.extend(draft_lint::issues(definition));
        unfit.extend(super::acceptance_criteria::material_issues(definition));
        unfit.extend(super::acceptance_criteria::page_issues(definition));
        require(unfit.is_empty(), unfit.join("；"))?;
        check_service_namespace(definition)?;
        require(
            ["business_id", "service", "version"]
                .iter()
                .all(|k| contract[*k] == definition["verification"][*k])
                && (brief.get("intent").is_none()
                    || (brief["frontend"] == contract["frontend"]
                        && brief["delivery_modes"] == contract["delivery_modes"]
                        && matches!(
                            (
                                brief["intent"].as_str(),
                                definition["extension"]["intent"].as_str()
                            ),
                            (Some("create"), None)
                                | (Some("add"), Some("extend"))
                                | (Some("modify"), Some("modify"))
                        ))),
            "服务契约、意图、变更或模型修订与复核依据不符",
        )?;
    }
    if extend {
        extension::preconfirm(workspace, engine, step, definition)?;
    }
    validate_cases(&definition["verification"], extend)
}

pub(super) fn authorization(engine: &Engine, root: &str, id: &str) -> Result<Option<Value>> {
    let row = match engine.read_domain_entity(id) {
        Err(e) if e.code == "not_found" => return Ok(None),
        other => other?,
    };
    let h = WorkflowHeaderFacts::read(engine, root)?;
    let mut refs = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .filter(|s| {
            s.tags
                .iter()
                .any(|t| t == "decision-source:current-definition")
        })
        .flat_map(|s| &s.tags)
        .filter_map(|t| t.strip_prefix("delegation-grant:"));
    let grant_type = refs
        .next()
        .ok_or_else(|| err("permission_denied", "原计划未声明研发授权类型"))?;
    require(refs.next().is_none(), "研发授权类型必须唯一")?;
    let data = &row["data"];
    require(
        data["kind"] == "workflow.delegation.authorization"
            && row["type_ref"] == grant_type
            && row["revision"] == 1
            && row["origin"].is_null()
            && data["confirmation"] == id
            && data["root"] == root
            && data["scope"] == "synthetic_only"
            && text(data, "environment").is_ok()
            && text(data, "destination").is_ok(),
        "研发授权与本次签署不符，请核对授权原件",
    )?;
    Ok(Some(data.clone()))
}

struct DelegationEntryStatus {
    ready: bool,
    expected_revision: u64,
    existing_sources: Vec<String>,
    type_ref: String,
    workflow_ref: String,
}

fn default_delegation_workflow_ref(
    packages: &DomainPackages,
    destination: &str,
    provider: Option<&DelegationProvider>,
) -> String {
    let Some(provider) = provider else {
        return String::new();
    };
    let Ok(Some(catalog)) = packages.template_catalog(&provider.domain_id) else {
        return String::new();
    };
    let type_ref = provider.type_ref.as_str();
    // Highest bound revision wins; catalog order carries no meaning.
    let bound = catalog
        .records
        .iter()
        .filter(|record| {
            record.r#type == "workflow" && record.definition_id == provider.workflow_family
        })
        .filter(|record| {
            let candidate = format!("{}:{}", record.definition_id, record.version);
            packages
                .workflow_binding(destination, type_ref, &candidate)
                .ok()
                .flatten()
                .is_some()
        })
        .max_by_key(|record| record.version)
        .map(|record| format!("{}:{}", record.definition_id, record.version));
    bound
        .or_else(|| catalog.defaults["workflow_ref"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The provider package's own default entry workflow, shown before any entry is published.
fn package_default_workflow_ref(provider: Option<&DelegationProvider>) -> String {
    provider
        .map(|provider| provider.default_workflow_ref.clone())
        .unwrap_or_default()
}

fn check_delegation_entry_status(
    workspace: &Workspace,
    packages: &DomainPackages,
    source_project_id: &str,
    destination: &str,
    entry_name: &str,
) -> DelegationEntryStatus {
    let provider = packages.delegation_provider(entry_name).ok().flatten();
    let default_type_ref = provider
        .as_ref()
        .map(|provider| provider.type_ref.clone())
        .unwrap_or_default();
    let default_workflow_ref =
        default_delegation_workflow_ref(packages, destination, provider.as_ref());
    let Ok(target) = workspace.project_engine(Some(destination)) else {
        return DelegationEntryStatus {
            ready: false,
            expected_revision: 0,
            existing_sources: Vec::new(),
            type_ref: default_type_ref,
            workflow_ref: default_workflow_ref,
        };
    };
    let key = format!("entry:{entry_name}");
    let Ok(Some(row)) = devdesk_core::workflow_delegation::get(&target, &key) else {
        return DelegationEntryStatus {
            ready: false,
            expected_revision: 0,
            existing_sources: Vec::new(),
            type_ref: default_type_ref,
            workflow_ref: default_workflow_ref,
        };
    };
    let existing_sources: Vec<String> = row.value["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let type_ref = row.value["type_ref"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or(default_type_ref);
    let workflow_ref = row.value["workflow_ref"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or(default_workflow_ref);
    let ready = row.value["name"] == entry_name
        && row.value["origin_field"] == "origin"
        && row.value["result_ports"] == json!(["result"])
        && existing_sources.iter().any(|s| s == source_project_id);
    DelegationEntryStatus {
        ready,
        expected_revision: row.revision,
        existing_sources,
        type_ref,
        workflow_ref,
    }
}

/// Every dependency binding of the project's services with its status
/// (`bound`, `missing`, `stale`), keyed by consumer service and version.
fn dependency_bindings(workspace: &Workspace, project: &str) -> Vec<(String, u64, Vec<Value>)> {
    let Ok(packages) = workspace.domain_packages() else {
        return Vec::new();
    };
    let Ok((_, _, services)) = packages.service_catalog(project) else {
        return Vec::new();
    };
    services
        .iter()
        .filter_map(|svc| {
            let id = svc["id"].as_str()?;
            let version = svc["version"].as_u64()?;
            let deps = crate::services::binding_status(workspace, project, id, version).ok()?;
            (!deps.is_empty()).then(|| (id.to_owned(), version, deps))
        })
        .collect()
}

pub(super) fn delegation_authorization_block_reason(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<String> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    if !managed(&h) {
        return None;
    }
    let step_def = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == resources.execution.step)?;
    let requires_grant = step_def
        .tags
        .iter()
        .any(|t| t == "decision-source:current-definition")
        && step_def
            .tags
            .iter()
            .any(|t| t.starts_with("delegation-grant:"));
    if !requires_grant {
        return None;
    }
    let (confirmation_id, definition) = signed_output(engine, &h, decision_tag(true)).ok()?;
    let needs_delegation = if definition["verification"]["kind"] == "service" {
        definition["delivery_route"] == "delegated"
    } else {
        relevant(&definition, "domain")
    };
    if !needs_delegation {
        return None;
    }
    // A reinstalled package leaves the approved bindings naming the old
    // package; the delegation cannot go out until they are authorized again.
    if dependency_bindings(workspace, &h.instance.project_id)
        .iter()
        .any(|(_, _, deps)| deps.iter().any(|d| d["status"] == "stale"))
    {
        return Some(
            "软件开发包或领域接入包已重装，原服务绑定已失效，请在研发委托授权面板一键重新授权后继续"
                .into(),
        );
    }
    let entry_name = if definition["contract"].is_object() {
        super::super::handoff::SERVICE_ENTRY
    } else {
        super::super::handoff::ENTRY
    };
    match authorization(engine, &h.record.id, &confirmation_id) {
        Ok(None) => Some(
            "等待项目负责人完成研发委托授权后继续（需先配置目标软件开发服务绑定、发布委托接单入口并签署独立研发授权）"
                .into(),
        ),
        Ok(Some(grant)) => {
            let destination = grant["destination"].as_str()?;
            let packages = workspace.domain_packages().ok()?;
            let entry_status = check_delegation_entry_status(
                workspace,
                packages,
                &h.instance.project_id,
                destination,
                entry_name,
            );
            if !entry_status.ready {
                Some(format!(
                    "目标研发项目尚未发布委托接单入口（{entry_name}）或未授权当前项目，请先发布接单入口后再继续"
                ))
            } else {
                None
            }
        }
        Err(error) => Some(format!(
            "研发委托授权记录无效或与当前 H1 不匹配，请核对并重新签署研发委托授权（{}）",
            error.message
        )),
    }
}

pub(super) fn delegation_authorization_block_details(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<Value> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    if !managed(&h) {
        return None;
    }
    let step_def = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == resources.execution.step)?;
    if !step_def
        .tags
        .iter()
        .any(|t| t == "decision-source:current-definition")
    {
        return None;
    }
    let grant_type = step_def
        .tags
        .iter()
        .find_map(|t| t.strip_prefix("delegation-grant:"))?;
    let (confirmation_id, definition) = signed_output(engine, &h, decision_tag(true)).ok()?;
    let needs_delegation = if definition["verification"]["kind"] == "service" {
        definition["delivery_route"] == "delegated"
    } else {
        relevant(&definition, "domain")
    };
    if !needs_delegation {
        return None;
    }
    let entry_name = if definition["contract"].is_object() {
        super::super::handoff::SERVICE_ENTRY
    } else {
        super::super::handoff::ENTRY
    };
    let packages = workspace.domain_packages().ok()?;
    let (authorization_exists, authorized_destination, authorized_environment, authorization_error) =
        match authorization(engine, &h.record.id, &confirmation_id) {
            Ok(None) => (false, None, None, None),
            Ok(Some(grant)) => {
                let dest = grant["destination"].as_str()?.to_owned();
                let env = grant["environment"].as_str().map(str::to_owned);
                let status = check_delegation_entry_status(
                    workspace,
                    packages,
                    &h.instance.project_id,
                    &dest,
                    entry_name,
                );
                if status.ready {
                    return None;
                }
                (true, Some(dest), env, None)
            }
            Err(error) => (false, None, None, Some(error.message)),
        };
    let (domain_id, domain_epoch) = packages.project_binding(&h.instance.project_id).ok()??;
    let locked_destination = authorized_destination.clone().or_else(|| {
        definition
            .get("extension")
            .and_then(|ext| ext.get("engineering"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    });
    let provider = packages.delegation_provider(entry_name).ok().flatten();
    let mut candidate_projects = Vec::new();
    for pid in provider
        .as_ref()
        .map(|provider| packages.projects(&provider.domain_id).unwrap_or_default())
        .unwrap_or_default()
    {
        if workspace.global.project_removed(&pid).unwrap_or(false) {
            continue;
        }
        let title = workspace
            .global
            .project(&pid)
            .ok()
            .flatten()
            .map(|p| p.title)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| pid.clone());
        let status = check_delegation_entry_status(
            workspace,
            packages,
            &h.instance.project_id,
            &pid,
            entry_name,
        );
        candidate_projects.push(json!({
            "id": pid,
            "title": title,
            "entry_ready": status.ready,
            "entry_expected_revision": status.expected_revision,
            "entry_existing_sources": status.existing_sources,
            "entry_type_ref": status.type_ref,
            "entry_workflow_ref": status.workflow_ref,
        }));
    }
    let suggested_destination = locked_destination.clone().or_else(|| {
        candidate_projects
            .first()
            .and_then(|p| p["id"].as_str().map(str::to_owned))
    });
    let primary_entry = suggested_destination.as_deref().map(|dest| {
        check_delegation_entry_status(
            workspace,
            packages,
            &h.instance.project_id,
            dest,
            entry_name,
        )
    });
    let service_bindings: Vec<Value> = dependency_bindings(workspace, &h.instance.project_id)
        .into_iter()
        .map(|(service, version, deps)| {
            json!({"service": service, "version": version, "dependencies": deps})
        })
        .collect();
    let bindings_stale = service_bindings.iter().any(|s| {
        s["dependencies"]
            .as_array()
            .is_some_and(|deps| deps.iter().any(|d| d["status"] == "stale"))
    });
    Some(json!({
        "root": h.record.id,
        "confirmation_id": confirmation_id,
        "grant_type": grant_type,
        "domain_id": domain_id,
        "domain_epoch": domain_epoch,
        "scope": "synthetic_only",
        "environment": authorized_environment.unwrap_or_else(|| "managed".to_owned()),
        "authorization_exists": authorization_exists,
        "authorization_error": authorization_error,
        "entry_name": entry_name,
        "entry_ready": primary_entry.as_ref().is_some_and(|s| s.ready),
        "entry_expected_revision": primary_entry.as_ref().map_or(0, |s| s.expected_revision),
        "entry_existing_sources": primary_entry.as_ref().map(|s| s.existing_sources.clone()).unwrap_or_default(),
        "entry_type_ref": primary_entry.as_ref().map(|s| s.type_ref.clone()).unwrap_or_else(|| provider.as_ref().map(|p| p.type_ref.clone()).unwrap_or_default()),
        "entry_workflow_ref": primary_entry.as_ref().map(|s| s.workflow_ref.clone()).unwrap_or_else(|| package_default_workflow_ref(provider.as_ref())),
        "provider_domain": provider.as_ref().map(|p| p.domain_id.clone()),
        "suggested_destination": suggested_destination,
        "locked_destination": locked_destination,
        "candidate_projects": candidate_projects,
        "service_bindings": service_bindings,
        "bindings_stale": bindings_stale,
    }))
}

pub(in crate::domains) fn inspect(
    engine: &Engine,
    request: &PlatformToolRequest,
    result: &mut Value,
) -> Result<()> {
    let h = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    if managed(&h)
        && let Ok((id, _)) = approved(engine, &h.record.id, decision_tag(true))
    {
        result["authorization"] = authorization(engine, &h.record.id, &id)?.unwrap_or(Value::Null);
    }
    Ok(())
}

fn authorize_offer(grant: &Value, def: &Value, args: &Value) -> Result<()> {
    require(
        !relevant(def, "platform"),
        "平台依赖尚未就绪，请单独受理并重新复核",
    )?;
    require(
        grant["destination"] == args["destination"]
            && super::super::handoff::managed(&args["entry"])
            && (def["verification"]["kind"] != "service" || def["delivery_route"] == "delegated")
            && (args["entry"] == super::super::handoff::SERVICE_ENTRY)
                == def["contract"].is_object()
            && def
                .get("extension")
                .is_none_or(|ext| ext["engineering"] == grant["destination"]),
        "请按本次授权使用原目标项目和已签定义对应的研发入口",
    )?;
    require(
        args["request_key"] == def["blueprint"]["domain"],
        "request_key 必须使用本次已签 blueprint.domain 的实际值",
    )?;
    require(
        args["data"]["materials"] == json!([]),
        "data.materials 必须显式提供空数组 []，只允许公开合成说明，禁止转交原件和留样",
    )?;
    Ok(())
}

pub(super) fn offer(
    engine: &Engine,
    member: &WorkflowHeaderFacts,
    root: &WorkflowHeaderFacts,
    request: &PlatformToolRequest,
) -> Result<OfferBasis> {
    let run = &root.record.id;
    let execution = member
        .instance
        .steps
        .iter()
        .find(|s| s.id == request.step_execution_id())
        .ok_or_else(|| err("permission_denied", "缺少发起委托的工程操作"))?;
    require(
        member.record.id == *run
            && root.instance.plan.document.steps.iter().any(|s| {
                s.key == execution.step
                    && s.tags
                        .iter()
                        .any(|t| t == "decision-source:current-definition")
            }),
        "仅本次接入的工程操作可发起委托",
    )?;
    let (id, def) = approved(engine, run, decision_tag(true))?;
    let grant = authorization(engine, run, &id)?.ok_or_else(|| {
        err(
            "permission_denied",
            "请在当前事项的领域包定义中另行授权研发项目",
        )
    })?;
    let mut input = grant.clone();
    input["definition"] = execution
        .inputs
        .get("definition")
        .cloned()
        .unwrap_or(Value::Null);
    verify_definition_offer(&input, &request.arguments, &id, &def)?;
    authorize_offer(&grant, &def, &request.arguments)?;
    let value = signed_requirements_input(engine, run, &execution.id)?;
    require(
        value["authorization_digest"] == configuration_hash(&grant),
        "授权已变化，请重新核对",
    )?;
    super::super::handoff::require_new_revision(engine, run, &request.arguments, &value)?;
    Ok(OfferBasis {
        value,
        guards: vec![
            decisions::active(engine, &id)?,
            ResourceVersion {
                resource: ResourceKey::new(
                    "governance",
                    domain_entity_key(&request.project_id, &id),
                ),
                revision: 1,
            },
        ],
    })
}

pub(super) fn check_baseline(
    workspace: &Workspace,
    definition: &Value,
    candidate: &Value,
) -> Result<()> {
    let current = fingerprint(
        workspace,
        text(candidate, "domain")?,
        text(candidate, "title")?,
    )?;
    require(
        current == candidate["baseline"]
            && current["active"]["digest"] == definition["extension"]["digest"],
        "上线目标、试点或原包基线已变化，须重新复核",
    )?;
    Ok(())
}
pub(super) fn check_decision(tag: &str, decision: &Value, candidate: &Value) -> Result<()> {
    require(
        text(decision, "build_id")? == text(candidate, "build_id")?,
        "签署引用了其他构建，请按当前试装回执重新核实",
    )?;
    if tag == "acceptance" {
        require(
            decision["checks"].as_array().is_some_and(|v| {
                !v.is_empty()
                    && v.iter()
                        .all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty()))
            }),
            "验收缺少独立核验依据",
        )?;
    } else {
        require(
            decision["requirements_confirmation"] == candidate["requirements"]
                && decision["open"] == json!([]),
            "上线依据已失效或仍有未决项",
        )?;
    }
    Ok(())
}
pub(super) fn check_trial(engine: &Engine, candidate: &Value, definition: &Value) -> Result<()> {
    let trial = &candidate["trial"];
    let (signed, refs) = retests::effective(engine, text(candidate, "requirements")?, definition)?;
    let effective = deciding_cases(&signed, candidate.get("acceptance_criteria"));
    require(
        trial.get("retests").cloned().unwrap_or_else(|| json!([])) == refs,
        "复测清单已变化，请按原签条款和新增反例重新试装",
    )?;
    let plan = &effective["verification"];
    let sample: MaterialRef =
        serde_json::from_value(candidate["sample"].clone()).map_err(storage)?;
    let bytes = engine.read_material(&sample)?;
    sample.verify(&bytes)?;
    if plan["kind"] == "service" {
        require(
            candidate["manifest"]["contract_sha256"] == configuration_hash(&definition["contract"])
                && candidate["manifest"]["permission_digest"] == candidate["review_digest"]
                && definition["delivery_route"] == candidate["implementation"]["route"],
            "试装契约、权限或研发路径与已签定义不符",
        )?;
        super::service_trial::check(candidate, plan, trial)?;
        require(
            trial["first_files"] == super::service_trial::first_files(&effective, trial)?,
            "首单文件摘要与实际试装证据不符",
        )?;
    }
    for row in trial["cases"].as_array().into_iter().flatten() {
        for (field, reference) in row["products"].as_object().into_iter().flatten() {
            let material: MaterialRef =
                serde_json::from_value(reference.clone()).map_err(storage)?;
            require(
                material.project_id == sample.project_id
                    && material.purpose == "trial"
                    && row["actual"][field]["sha256"] == material.sha256,
                "试装成品与验收回执不一致",
            )?;
            material.verify(&engine.read_material(&material)?)?;
        }
    }
    require(
        trial["passed"] == true
            && trial["archive_sha256"] == candidate["archive"]["sha256"]
            && trial["definition_sha256"] == configuration_hash(definition)
            && candidate["plan"] == definition["verification"]
            && trial["workflow_ref"] == plan["workflow_ref"]
            && trial["trial_workflow_ref"]
                == plan.get("trial_entry").unwrap_or(plan)["workflow_ref"]
            && trial["cases"]
                .as_array()
                .zip(plan["cases"].as_array())
                .is_some_and(|(actual, expected)| {
                    actual.len() == expected.len()
                        && actual.iter().zip(expected).all(|(a, b)| {
                            a["passed"] == true
                                && a["kind"] == b["kind"]
                                && a["workflow_ref"]
                                    == b.get("entry")
                                        .or_else(|| plan.get("trial_entry"))
                                        .unwrap_or(plan)["workflow_ref"]
                        })
                })
            && serde_json::from_slice::<Value>(&bytes).ok().as_ref() == Some(trial),
        "隔离试装结果或候选与本次定义不一致",
    )
}

pub(in crate::domains) fn completion(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
) -> Result<Vec<ResourceVersion>> {
    if !managed(root) {
        return Ok(vec![]);
    }
    let view =
        controller_status(engine, root)?.ok_or_else(|| err("blocked", "尚未取得发布回执"))?;
    require(view["state"] == "handed_over", "尚未核实目标激活和首单交接")?;
    let key = format!("job:{}", text(&view, "release_id")?);
    let job = engine
        .store
        .extension_state_get(NS, &key)?
        .ok_or_else(|| err("blocked", "缺少发布原件"))?;
    let mut reads = vec![ResourceVersion {
        resource: ResourceKey::extension_state(NS, &key),
        revision: job.revision,
    }];
    require(
        job.value["state"] == "handed_over"
            && verified(engine, &root.record.id, &job.value["candidate"])?
                == job.value["approvals"],
        "签署或首单凭证已变化",
    )?;
    for id in job.value["approvals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        reads.push(decisions::active(engine, id)?);
    }
    let review = root
        .instance
        .steps
        .iter()
        .find(|s| {
            s.status == StepExecutionStatus::Completed
                && root.instance.plan.document.steps.iter().any(|d| {
                    d.key == s.step && d.tags.iter().any(|t| t == "release-handover:verified")
                })
        })
        .ok_or_else(|| err("blocked", "独立验收岗尚未核实首单"))?;
    let output = review
        .outputs
        .get("result")
        .ok_or_else(|| err("blocked", "缺少首单复核"))?;
    let doc = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    let result = &doc.data["value"];
    require(
        doc.immutable
            && doc.data["execution_id"] == review.id
            && result["passed"] == true
            && result["release_id"] == view["release_id"]
            && result["execution_id"] == view["first"]["root"]
            && result["sha256"] == view["first"]["sha256"],
        "首单独立复核与实际交接凭证不符",
    )?;
    Ok(reads)
}

fn compile(model: &Value, root: &std::path::Path, archive: &std::path::Path) -> Result<Vec<u8>> {
    let sdk = sdk_root()?;
    let source = root.join("source");
    let path = root.join("model.json");
    fs::write(&path, serde_json::to_vec(model).map_err(storage)?).map_err(storage)?;
    let mut cmd = Process::new("node");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("DEVDESK_PYTHON", python(&sdk))
        .env("HOME", root)
        .current_dir(root)
        .arg(sdk.join("cli/devdesk-domain.mjs"))
        .arg("compile-model")
        .arg(path);
    if model["kind"] != "service" {
        cmd.arg("--record-workbench");
    }
    cmd.arg("--out").arg(&source);
    execute(cmd, vec![], 128 * 1024)?;
    super::super::handoff::archive(
        &source,
        archive,
        std::env::var_os("DEVDESK_DOMAIN_SIGN_KEY").as_deref(),
    )
}

/// The cases that decide whether a delegated delivery is accepted: exactly the
/// tests stored in its delegation contract. Without a delegation, every signed
/// case decides.
fn deciding_cases(signed: &Value, criteria: Option<&Value>) -> Value {
    let mut out = signed.clone();
    if let Some(tests) = criteria
        .map(|c| &c["verification"])
        .filter(|t| t.is_object())
    {
        out["verification"] = tests.clone();
    }
    out
}

/// The trial of a build. A delegated delivery whose acceptance receipt binds to
/// what was received adopts it; any other build runs the trial here. For a
/// delegated delivery the returned record states which happened and why.
fn delivery_trial(
    engine: &Engine,
    project: &str,
    archive: &std::path::Path,
    effective: &Value,
    delegated: Option<(&Value, &Value)>,
    bytes: &[u8],
    trust: crate::domains::protocol::Trust,
) -> Result<(Value, Option<Value>)> {
    let adopted = match delegated {
        Some((package, criteria)) => Some(super::receipt::adopt(
            package,
            criteria,
            &MaterialRef::digest(bytes),
            &crate::domains::trial_toolchain::current()?,
            trust,
        )),
        None => None,
    };
    if let (Some(Ok(build)), Some((package, _))) = (&adopted, delegated) {
        let products = archive
            .parent()
            .ok_or_else(|| err("storage", "缺少试装目录"))?
            .join("products");
        super::receipt::materialize(engine, project, package, &products)?;
        let record = json!({"mode": "adopted",
            "receipt": configuration_hash(&package["acceptance_receipt"]),
            "trust": if trust == crate::domains::protocol::Trust::Internal { "internal" } else { "external" },
            "toolchain": package["acceptance_receipt"]["toolchain"]});
        return Ok((build.clone(), Some(record)));
    }
    // A delegated delivery that fails its contract's tests was refused before any
    // effect; the implementing side has to change it.
    let build = trial(archive, effective, true).map_err(|error| {
        if delegated.is_some() {
            let mut refused = err(devdesk_core::UPSTREAM_DEFECT_CODE, error.message.clone())
                .technical_not_applied();
            refused.context = error.context;
            refused
        } else {
            error
        }
    })?;
    let record = adopted
        .map(|outcome| json!({"mode": "rerun", "reason": outcome.err().unwrap_or_default()}));
    Ok((build, record))
}

/// Runs only the hold-out cases and reports the outcome without refusing.
fn holdout_outcome(archive: &std::path::Path, signed: &Value) -> Value {
    let mut only = signed.clone();
    if let Some(cases) = only["verification"]["cases"].as_array_mut() {
        cases.retain(|case| case["kind"] == "holdout");
    }
    if only["verification"]["cases"]
        .as_array()
        .is_none_or(Vec::is_empty)
    {
        return json!({"passed": true, "cases": 0});
    }
    if let Some(object) = only["verification"].as_object_mut() {
        object.remove("first");
    }
    // The hold-out run only reports pass/fail; it must not claim the main
    // trial's product directory (a second capture fails on the existing one).
    match trial(archive, &only, false) {
        Ok(result) => {
            // Never send private inputs or expected values to the developer.
            let Some(cases) = result["trial"]["cases"].as_array() else {
                return json!({"passed":false,"reason":"缺少留验结果"});
            };
            let scores: Vec<_> = cases.iter().filter_map(|c| c.get("ocr")).collect();
            let mut proof = json!({"passed":result["trial"]["passed"] == true,"cases":cases.len()});
            proof["project"] = result["trial"]["project"].clone();
            proof["receipts"] = Value::Array(cases.iter().map(|case|json!({
                "request_id":case["request_id"],"input_sha256":case["input_sha256"],
                "sequence":case["actual"]["sequence"].as_u64(),"recognition":case["recognition"],
                "passed":case["passed"]
            })).collect());
            if !scores.is_empty() {
                proof["ocr"] = json!(scores);
                proof["quality_review_required"] =
                    json!(scores.iter().any(|s| s["matched"] != s["total"]));
            }
            proof
        }
        Err(error) => json!({"passed": false, "reason": error.message}),
    }
}

fn trial(archive: &std::path::Path, definition: &Value, capture: bool) -> Result<Value> {
    let sdk = sdk_root()?;
    let root = archive
        .parent()
        .ok_or_else(|| err("storage", "缺少试装目录"))?;
    let mut cmd = Process::new(python(&sdk));
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("LANG", "en_US.UTF-8")
        .env("HOME", root)
        .env("DEVDESK_SDK", &sdk)
        .env("DEVDESK_PYTHON", python(&sdk))
        .args(["-E", "-B"])
        .arg(sdk.join("lib/materials/domain_trial.py"))
        .envs(devdesk_adapters::local_ocr::trial_env())
        .envs(crate::domains::trial_toolchain::browser_env())
        .current_dir(root);
    if let Some(endpoint) = crate::material_processor::docker_endpoint() {
        cmd.env("DOCKER_HOST", endpoint);
    }
    let request = json!({"archive":archive,"capture":capture,"host":std::env::current_exe().map_err(storage)?,
        "ocr_review_archive_sha256": std::env::var("DEVDESK_OCR_REVIEW_ARCHIVE_SHA256").ok(),
        "domain":definition["blueprint"]["domain"],"verification":definition["verification"]});
    let reply: Value = serde_json::from_slice(&crate::material_processor::execute_with_timeout(
        cmd,
        serde_json::to_vec(&request).map_err(storage)?,
        4 * 1024 * 1024,
        std::time::Duration::from_secs(300),
    )?)
    .map_err(storage)?;
    require(reply["ok"] == true, "隔离试装未通过")
        .map_err(|e| e.with_context("trial", reply["error"].clone()))?;
    Ok(reply["result"].clone())
}

pub(super) fn prepare(
    workspace: &Workspace,
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Value> {
    let p = &request.arguments;
    let run = &request.instance_id;
    let project = &request.project_id;
    let (proof, definition) = approved(engine, run, decision_tag(true))?;
    let basis = signed_requirements_input(engine, run, request.step_execution_id())?;
    require(
        devdesk_core::tool_selected("package.prepare.managed", request.definition_ref.as_deref())?
            && p["definition"] == definition
            && proof == basis["confirmation_id"]
            && p["review"]["passed"] == true
            && (definition["verification"]["kind"] != "service"
                || definition["delivery_route"] == p["implementation"]["route"])
            && !relevant(&definition, "platform"),
        "请复核已签定义、平台依赖和工程交付",
    )?;
    let domain = text(&definition["blueprint"], "domain")?;
    let extend = definition.get("extension").is_some();
    validate_cases(&definition["verification"], extend)?;
    let title = text(p, "title")?;
    let key = build_key(request);
    if let Some(record) = engine.store.extension_state_get(NS, &key)? {
        require(
            record.value["requirements"] == proof
                && record.value["implementation"] == p["implementation"],
            "原构建依据已变化",
        )?;
        super::super::handoff::require_current(engine, run, &record.value["implementation"])?;
        check_trial(engine, &record.value, &definition)?;
        return Ok(record.value);
    }
    let baseline = fingerprint(workspace, domain, title)?;
    require(
        baseline["active"]["digest"] == definition["extension"]["digest"]
            && extend == baseline["active"].is_object(),
        "新建不能覆盖既有领域，扩展必须使用已复核的活动基线",
    )?;
    let scratch = crate::materials::scratch(engine)?;
    let archive = scratch.path().join("candidate.zip");
    let packages = workspace.domain_packages()?;
    let artifact = implementation(engine, request)?;
    let bytes = if let Some(package) = &artifact {
        let reference: MaterialRef =
            serde_json::from_value(package["archive"].clone()).map_err(storage)?;
        require(reference.project_id == *project, "受托制品不属于本项目")?;
        let bytes = engine.read_material(&reference)?;
        reference.verify(&bytes)?;
        fs::write(&archive, &bytes).map_err(storage)?;
        bytes
    } else {
        let model = &p["implementation"]["model"];
        require(
            !extend
                && (definition["verification"]["kind"] == "service")
                    == (model["kind"] == "service")
                && !relevant(&definition, "domain")
                && model["domain"]["id"] == domain
                && model["domain"]["revision"] == definition["blueprint"]["revision"],
            "直接装配需要完整且匹配的 SDK 声明，已有工程或代码变更须委托研发",
        )?;
        compile(model, scratch.path(), &archive)?
    };
    let review = packages.review(&bytes)?;
    if let Some(prior) = baseline["active"]["digest"].as_str() {
        packages.check_release_successor(domain, prior, &bytes)?;
    }
    let plan = &definition["verification"];
    let restoring_pilot = plan["kind"] == "service" && !extend && baseline["projects"] != json!([]);
    let mut delegated_criteria: Option<Value> = None;
    // The services this switch leaves exactly as they are may keep working
    // through it; every other service of the package has to drain first.
    let steady = match baseline["active"]["digest"].as_str() {
        Some(active) if plan["kind"] == "service" => {
            json!(packages.steady_services(domain, active, &bytes)?)
        }
        _ => json!([]),
    };
    if plan["kind"] == "service" {
        crate::services::release::preflight(
            &baseline,
            plan,
            &crate::services::release::in_flight(workspace, &baseline)?,
            &steady,
        )?;
        let criteria = super::acceptance_for(engine, request, &definition)?
            .ok_or_else(|| err("blocked", "已签定义没有可验收的服务契约"))?;
        let contract = packages.service_manifest_against(&bytes, &criteria)?;
        super::service_trial::contract(&contract, &criteria)?;
        if artifact.is_some() {
            delegated_criteria = Some(criteria);
        }
        if restoring_pilot {
            require(
                impact::restored_pilot(
                    decisions::jobs(engine)?.iter().map(|row| &row.value),
                    &baseline,
                    run,
                    &proof,
                    &MaterialRef::digest(&bytes),
                    plan,
                ),
                "仅能恢复本流程、同一签署与同一制品回退后留存的唯一试点",
            )?;
            crate::services::release::require_inactive_pilot(workspace, &baseline, plan)?;
        }
        if let Some(change) = definition.get("extension") {
            packages.check_business_successor(change, &bytes)?;
        }
    }
    let (signed, retests) = retests::effective(engine, &proof, &definition)?;
    let mut effective = deciding_cases(&signed, delegated_criteria.as_ref());
    // The trial submits each case's files: read them from the sealed materials.
    effective["verification"] =
        super::case_files::resolve(engine, project, &effective["verification"])?;
    let mut signed = signed;
    signed["verification"] = super::case_files::resolve(engine, project, &signed["verification"])?;
    let (mut build, acceptance) = delivery_trial(
        engine,
        project,
        &archive,
        &effective,
        artifact.as_ref().zip(delegated_criteria.as_ref()),
        &bytes,
        super::delegated_trust(engine, request)?,
    )?;
    // Hold-out cases stay with the delegating side and never refuse a delivery
    // that meets its contract. Their outcome is kept for the delegating side,
    // which sends a change delegation when one fails.
    let holdout = delegated_criteria
        .as_ref()
        .map(|_| holdout_outcome(&archive, &signed));
    require(
        build["archive_sha256"] == MaterialRef::digest(&bytes) && build["domain"]["id"] == domain,
        "实际试装归档与候选不符",
    )?;
    if plan["kind"] == "service" {
        build["permissions"] = review["service_permissions"].clone();
        build["permission_digest"] = review["review_digest"].clone();
        build["contract_sha256"] = json!(configuration_hash(&definition["contract"]));
    }
    if let Some(package) = &artifact {
        bind_delegated_archive(&mut build, package, &bytes, &review)?;
    }
    build["domain"]["revision"] = definition["blueprint"]["revision"].clone();
    build["source"] = artifact.unwrap_or_else(
        || json!({"model_sha256":configuration_hash(&p["implementation"]["model"])}),
    );
    build["previous"] =
        json!({"archive_sha256":baseline["active"]["digest"],"retained":build["retained"]});
    if !restoring_pilot {
        impact::validate_preflight(&baseline, &build)?;
    }
    if plan["kind"] != "service" {
        impact::check_pilot_driver(workspace, &baseline)?;
    }
    let mut result = build["trial"].take();
    if let Some(acceptance) = acceptance {
        result["acceptance"] = acceptance;
    }
    // The trial project is disposable. Preserve verified file bytes as
    // new immutable material in the originating intake project.
    for (row, case) in result["cases"].as_array_mut().into_iter().flatten().zip(
        effective["verification"]["cases"]
            .as_array()
            .into_iter()
            .flatten(),
    ) {
        let expected = if plan["kind"] == "service" {
            super::service_trial::case_fields(plan, case, row)?
        } else {
            case["expected"].as_object().cloned().unwrap_or_default()
        };
        let signed = expected
            .iter()
            .filter_map(|(key, value)| value.get("$sha256").map(|v| (key, v)));
        for (key, value) in signed {
            let sha = value
                .as_str()
                .ok_or_else(|| err("invalid_params", "试装文件摘要无效"))?;
            require(
                is_digest(sha) && row["actual"][key]["sha256"] == sha,
                "试装成品摘要与签署不同",
            )?;
            let source = scratch.path().join("products").join(sha);
            let data = fs::read(source).map_err(storage)?;
            require(MaterialRef::digest(&data) == sha, "试装文件与签署摘要不同")?;
            let name = text(&row["actual"][key], "name")?;
            let reference = engine.seal_material(project, name, "trial", &data)?;
            row["products"][key] = json!(reference);
        }
    }
    if retests != json!([]) {
        result["retests"] = retests;
    }
    result["definition_sha256"] = json!(configuration_hash(&definition));
    if plan["kind"] == "service" {
        let files = super::service_trial::first_files(&effective, &result)?;
        if files.is_object() {
            result["first_files"] = files;
        }
    }
    let sample = engine.seal_material(
        project,
        "trial.json",
        "trial",
        &serde_json::to_vec(&result).map_err(storage)?,
    )?;
    let package = candidate_archive(
        engine,
        project,
        build["source"].get("archive").map(|_| &build["source"]),
        &bytes,
    )?;
    let mut prepared = json!({"build_id":key,"requirements":proof,"domain":domain,"title":title,"archive":package,
        "manifest":build,"review_digest":review["review_digest"],"signature":review["signature"]["status"],
        "baseline":baseline,"trial":result,"sample":sample,"plan":definition["verification"],"implementation":p["implementation"]});
    if let Some(criteria) = delegated_criteria {
        // The candidate is read by agents (verify, hand-over): it names the
        // case files, it does not embed them.
        prepared["acceptance_criteria"] = super::case_files::named(&criteria);
    }
    if let Some(outcome) = holdout {
        prepared["holdout_cases"] = outcome;
    }
    prepared["steady_services"] = steady;
    check_baseline(workspace, &definition, &prepared)?;
    let _guard = decisions::guard(run)?;
    check_trial(engine, &prepared, &definition)?;
    decisions::active(engine, &proof)?;
    Ok(engine
        .store
        .extension_state_put(NS, &key, Some(0), &prepared)?
        .value)
}

pub(super) fn first(target: &Engine, job: &Value, result: &Value) -> Result<Option<Value>> {
    let plan = &job["candidate"]["plan"];
    let Some(root) = result["origin"]["root_id"].as_str() else {
        return Ok(None);
    };
    let flow = WorkflowHeaderFacts::read(target, root)?;
    let source = &flow.instance;
    if flow.record.created_at < job["opened_at"].as_u64().unwrap_or(u64::MAX)
        || source.status != StepExecutionStatus::Completed
        || source.workflow_ref != plan["workflow_ref"]
    {
        return Ok(None);
    }
    let chosen = source
        .plan
        .work_configuration_ref
        .as_deref()
        .ok_or_else(|| err("blocked", "首单缺少冻结的项目配置"))?;
    if chosen != text(&job["adopted"], "id")? {
        let snapshot = target.store.configuration_snapshot()?;
        let work = snapshot.state.configuration(chosen)?;
        require(
            work.r#type == "work_configuration"
                && work.definition_id == source.owner_id
                && work.data["source_configuration_ref"] == job["adopted"]["id"],
            "首单未按已批准的项目配置启动",
        )?;
    }
    let id = text(result, "id")?;
    let stored = target.read_domain_entity(id)?;
    let owner = target.read_domain_entity(&source.owner_id)?;
    require(
        source.root_instance_id == root
            && source.project_id == job["project"]
            && owner["type_ref"] == plan["input_type"]
            && stored["origin"]["root_id"] == root
            && stored["type_ref"] == plan["output_type"]
            && stored["data"] == result["data"]
            && json!(source.plan.standard_ref) == job["configuration"]["standard_ref"]
            && source.workflow_ref == job["configuration"]["workflow_ref"],
        "首单来源、项目、实际流程或结果不同",
    )?;
    let mut files = Vec::new();
    for name in plan["result_fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let value = &stored["data"][name];
        require(!value.is_null(), "首单缺少约定字段")?;
        if value.get("material_id").is_some() {
            let reference: MaterialRef = serde_json::from_value(value.clone()).map_err(storage)?;
            require(
                reference.project_id == source.project_id,
                "首单文件超出试点范围",
            )?;
            reference.verify(&target.read_material(&reference)?)?;
            let Some(receipt) = target
                .store
                .extension_state_get("devdesk.material.received.v1", &reference.material_id)?
            else {
                return Ok(None);
            };
            require(
                receipt.value["sha256"] == reference.sha256
                    && receipt.value["revision"] == reference.revision
                    && receipt.value["size"] == reference.size
                    && text(&receipt.value, "subject").is_ok()
                    && text(&receipt.value, "transfer_id").is_ok()
                    && receipt.value["project_id"] == source.project_id
                    && receipt.value["material_id"] == reference.material_id
                    && receipt.value["received_at"]
                        .as_u64()
                        .is_some_and(|t| t >= flow.record.created_at),
                "首单文件未按本版取件",
            )?;
            files.push(reference.sha256);
        }
    }
    Ok(Some(
        json!({"root":root,"batch":source.owner_id,"entity":id,"standard_ref":source.plan.standard_ref,
        "workflow_ref":source.workflow_ref,"work_configuration_ref":source.plan.work_configuration_ref,
        "project_configuration_id":job["adopted"]["id"],"sha256":configuration_hash(&stored["data"]),"files":files,
        "received_at":now(),"verified_at":now()}),
    ))
}

pub(super) fn progress(h: &WorkflowHeaderFacts, driver: &Value) -> Value {
    let plan = &h.instance.plan;
    let doc = &plan.document;
    let mut current = None;
    let mut stages = vec![];
    for stage in &doc.stages {
        let mut done = true;
        let mut active = false;
        for def in doc.steps.iter().filter(|s| s.stage == stage.key) {
            let Some(step) = h.instance.steps.iter().find(|s| s.step == def.key) else {
                done = false;
                continue;
            };
            if matches!(
                step.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Skipped
            ) {
                continue;
            }
            done = false;
            if current.is_none() {
                active = true;
                current = Some(
                    json!({"operation":def.name,"role":doc.responsible_role(def),"status":step.status}),
                );
            }
        }
        stages.push(json!({"name":stage.name,"current":active,"done":done}));
    }
    json!({"current":current,"stages":stages,"mode":driver["data"]["mode"],"coordinator":doc.orchestrator_role_ref,
        "standard_ref":plan.standard_ref,"workflow_ref":h.instance.workflow_ref,"status":h.instance.status,"paused":h.instance.paused})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the standalone domain SDK and Node"]
    fn compile_public_sdk_record_package() {
        let root = tempfile::tempdir().unwrap();
        let model: Value = serde_json::from_slice(
            &fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/domain-models/intake-register.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let bytes = compile(&model, root.path(), &root.path().join("candidate.zip")).unwrap();
        assert!(bytes.starts_with(b"PK"));
    }

    // spec.lint gives the producer the H1 gate's blueprint refusal, read from
    // the frozen signing step's tag; a plan without that tag adds nothing.
    #[test]
    fn lint_reports_the_gate_blueprint_rules_of_the_frozen_plan() {
        let step = |tags: Value| -> devdesk_domain::StepDefinition {
            serde_json::from_value(json!({"key":"definition","name":"H1","stage":"delivery",
                "executor":{"type":"agent","role_ref":"r:1"},"tags":tags}))
            .unwrap()
        };
        let item = json!({"id":"D03.input","title":"输入","owner":"业务方","method":"reference",
            "evidence":"样例","acceptance":"测试","links":[],"refs":[]});
        let draft =
            json!({"blueprint":{"domain":"pile","revision":1,"mode":"light","items":[item]}});
        let gated = [step(json!(["decision-map:blueprint:D03"]))];
        let issues = blueprint_issues(&gated, &draft);
        assert_eq!(issues, vec!["D03.input 未指定引用".to_owned()]);
        assert!(blueprint_issues(&[step(json!([]))], &draft).is_empty());
        let mut fixed = draft.clone();
        fixed["blueprint"]["items"][0]["refs"] = json!(["platform.upload"]);
        assert!(blueprint_issues(&gated, &fixed).is_empty());
    }

    #[test]
    fn service_route_requires_development_in_the_current_scope_before_signature() {
        let mut definition = json!({"delivery_route":"delegated","blueprint":{"items":[
            {"id":"old","method":"workflow"},{"id":"new","method":"na"}]}});
        assert!(check_service_route(&definition).is_err());
        definition["delivery_route"] = json!("direct");
        check_service_route(&definition).unwrap();
        definition["blueprint"]["items"][0]["method"] = json!("domain");
        assert!(check_service_route(&definition).is_err());
        definition["delivery_route"] = json!("delegated");
        check_service_route(&definition).unwrap();
        definition["extension"] = json!({"added":["new"],"changed":[]});
        assert!(check_service_route(&definition).is_err());
        definition["blueprint"]["items"][1]["method"] = json!("domain");
        check_service_route(&definition).unwrap();
        definition["blueprint"]["items"][1]["method"] = json!("platform");
        let refusal = check_service_route(&definition).unwrap_err().message;
        // The refusal names the item and the marking that reuses a platform capability.
        assert!(
            refusal.contains("new") && refusal.contains("method=reference"),
            "{refusal}"
        );
    }

    #[test]
    fn service_namespace_must_start_with_domain_prefix_before_signature() {
        let mut definition = json!({
            "blueprint": {"domain": "pile-driving"},
            "contract": {"service": "pile-daily-report"}
        });
        let error = check_service_namespace(&definition).unwrap_err();
        assert!(error.message.contains("pile-driving."));
        definition["contract"]["service"] = json!("pile-driving.");
        assert!(check_service_namespace(&definition).is_err());
        definition["contract"]["service"] = json!("pile-driving.pile-daily-report");
        check_service_namespace(&definition).unwrap();
    }

    #[test]
    fn delegated_trial_errors_must_be_public_before_signature() {
        let mut definition = json!({
            "delivery_route":"delegated",
            "contract":{"exceptions":"Invalid rows report INVALID_ROW with a row number"},
            "verification":{"cases":[
                {"kind":"positive"},
                {"kind":"negative","reason":"INVALID_ROW"},
                {"kind":"negative","reason":"Internal reviewer note 459"}
            ]}
        });
        let error = check_public_rejection_reasons(&definition).unwrap_err();
        assert!(!error.message.contains("459"));
        definition["verification"]["cases"][2]["reason"] = json!("Invalid rows");
        check_public_rejection_reasons(&definition).unwrap();
        definition["verification"]["cases"][1]["reason"] = json!(" ");
        assert!(check_public_rejection_reasons(&definition).is_err());
        definition["delivery_route"] = json!("direct");
        check_public_rejection_reasons(&definition).unwrap();
    }

    #[test]
    fn signature_preflight_rejects_rewritten_blueprint_contract_or_change_log() {
        let draft = json!({"contract":{"exceptions":"Reject invalid rows"},"changes":["Group by area"],"model_revision":3,"delivery_route":"delegated"});
        let mut signed = draft.clone();
        signed["resolutions"] =
            json!([{"id":"M4","topic":"exceptions","resolution":"No partial delivery"}]);
        check_service_draft(&draft, &signed).unwrap();
        signed["blueprint"] = json!({"items":[{"id":"new","method":"domain"}]});
        let error = check_service_draft(&draft, &signed).unwrap_err();
        assert!(error.message.contains("blueprint"));
        signed.as_object_mut().unwrap().remove("blueprint");
        signed["contract"]["exceptions"] = json!("Different internal text");
        signed["changes"] = json!(["Added new clause"]);
        let error = check_service_draft(&draft, &signed).unwrap_err();
        assert!(
            error.message.contains("contract、changes")
                && error.message.contains("contract.exceptions")
                && !error.message.contains("internal")
        );
    }

    #[test]
    fn signature_preflight_ignores_insignificant_prose_whitespace_but_keeps_machine_fields_strict()
    {
        let draft = json!({
            "blueprint": {
                "mode": "light",
                "items": [{
                    "id": "D05.rules",
                    "method": "domain",
                    "acceptance": "按新加坡时间UTC+8汇总",
                    "evidence": "补件业务补充.txt"
                }]
            },
            "contract": {
                "service": "work-area-summary.summarize",
                "version": 1,
                "business_id": "shift-summary",
                "exceptions": "duplicate id / source lost",
                "facts": [{
                    "question": "业务日如何切分？",
                    "answer": "按新加坡时间 UTC+8 自然日切分",
                    "reference": "申请人第一轮答复与补件业务补充.txt（访谈 notes decisions）"
                }]
            },
            "changes": ["按业务日与工区汇总数量"],
            "model_revision": 2,
            "delivery_route": "delegated"
        });
        let mut spaced = draft.clone();
        spaced["contract"]["facts"][0]["reference"] =
            json!("申请人第一轮答复与补件 业务补充.txt（访谈 notes decisions） ");
        spaced["blueprint"]["items"][0]["acceptance"] = json!("按新加坡时间 UTC+8 汇总");
        spaced["changes"] = json!([" 按业务日与工区 汇总数量 "]);
        check_service_draft(&draft, &spaced).unwrap();

        let mut changed_exception = draft.clone();
        changed_exception["contract"]["exceptions"] = json!("duplicate  id / source lost");
        let err = check_service_draft(&draft, &changed_exception).unwrap_err();
        assert!(err.message.contains("contract.exceptions"));

        let mut changed_fact = draft.clone();
        changed_fact["contract"]["facts"][0]["reference"] =
            json!("申请人第二轮答复与补件业务补充.txt（访谈 notes decisions）");
        let err = check_service_draft(&draft, &changed_fact).unwrap_err();
        assert!(err.message.contains("contract.facts[0].reference"));
    }

    #[test]
    fn independent_cases_and_old_business_regression() {
        let mut plan = json!({"workflow_ref":"pkg.register:1","input_type":"pkg.letter:1","output_type":"pkg.record:1",
            "result_fields":["category"],"cases":[
                {"kind":"positive","input":{"id":1},"expected":{"category":0}},
                {"kind":"negative","input":{"id":2},"reason":"拒绝","expected":{}},
                {"kind":"holdout","input":{"id":3},"expected":{"category":"分类"}}]});
        validate_cases(&plan, false).unwrap();
        assert!(validate_cases(&plan, true).is_err());
        plan["cases"].as_array_mut().unwrap().push(json!({"kind":"regression","input":{"id":4},"expected":{"title":"旧业务"},
            "entry":{"standard_ref":"pkg.std:1","workflow_ref":"pkg.old:1","input_type":"pkg.old_input:1","output_type":"pkg.old_record:1","result_fields":["title"]}}));
        validate_cases(&plan, true).unwrap();
        for (index, field, value) in [
            (0, "expected", json!({})),
            (1, "reason", json!("")),
            (1, "expected", json!({"output":1})),
            (2, "input", json!({"id":1})),
            (3, "entry", Value::Null),
        ] {
            let mut bad = plan.clone();
            bad["cases"][index][field] = value;
            assert!(validate_cases(&bad, true).is_err());
        }
    }

    #[test]
    fn cases_that_submit_different_files_under_one_input_are_independent() {
        let file = |sha: char| json!([{"material_id":"m","name":"a.png","sha256":sha.to_string().repeat(64)}]);
        let mut plan = json!({"workflow_ref":"pkg.register:1","input_type":"pkg.letter:1","output_type":"pkg.record:1",
            "result_fields":["category"],"cases":[
                {"kind":"positive","input":{"operation":"submit"},"files":file('a'),"expected":{"category":0}},
                {"kind":"negative","input":{"operation":"cancel"},"reason":"拒绝","expected":{}},
                {"kind":"holdout","input":{"operation":"submit"},"files":file('b'),"expected":{"category":0}}]});
        validate_cases(&plan, false).unwrap();
        plan["cases"][2]["files"] = file('a');
        assert!(validate_cases(&plan, false).is_err());
        plan["cases"][2]["responses"] = json!([{"role":"reviewer","action":"confirm","answer":{}}]);
        validate_cases(&plan, false).unwrap();
    }

    #[test]
    fn a_service_can_test_the_next_identical_submission_without_a_dummy_field() {
        let first = json!({"kind":"positive","input":{},"expected":{"sequence":"01"}});
        let mut next = json!({"kind":"regression","input":{},"expected":{"sequence":"02"}});
        assert!(!same_submission(&first, &next, true));
        assert!(same_submission(&first, &next, false));
        next["kind"] = json!("holdout");
        assert!(same_submission(&first, &next, true));
        next["kind"] = json!("regression");
        next["expected"] = first["expected"].clone();
        assert!(same_submission(&first, &next, true));
    }

    #[test]
    fn engineering_authorization_is_scoped_to_project_key_and_synthetic_data() {
        let grant = json!({"destination":"software"});
        let mut definition =
            json!({"blueprint":{"domain":"incoming","items":[{"id":"D01","method":"domain"}]}});
        let request = json!({"entry":"sdk.domain-package.v1","destination":"software","request_key":"incoming","data":{"materials":[]}});
        authorize_offer(&grant, &definition, &request).unwrap();
        for (key, value) in [
            ("entry", json!("other")),
            ("request_key", json!("another")),
            ("destination", json!("new")),
            ("data", json!({"materials":["real"]})),
        ] {
            let mut wrong = request.clone();
            wrong[key] = value;
            assert!(authorize_offer(&grant, &definition, &wrong).is_err());
        }
        for (field, bad) in [
            ("data.materials", json!({})),
            ("data.materials", json!({"materials":["private-case"]})),
            ("request_key", json!("private-case")),
        ] {
            let mut wrong = request.clone();
            wrong[if field == "request_key" {
                field
            } else {
                "data"
            }] = bad;
            let diagnostic = authorize_offer(&grant, &definition, &wrong)
                .unwrap_err()
                .message;
            assert!(diagnostic.contains(field) && !diagnostic.contains("private-case"));
        }
        definition["blueprint"]["items"][0]["method"] = json!("platform");
        assert!(authorize_offer(&grant, &definition, &request).is_err());
    }

    #[test]
    fn identical_zip_does_not_carry_approvals_to_another_build() {
        let mut approval = json!({"archive_sha256":"same","build_id":"old","checks":["record"],"requirements_confirmation":"original","open":[]});
        let candidate = json!({"archive_sha256":"same","build_id":"new","requirements":"original"});
        for tag in ["acceptance", "release"] {
            assert!(check_decision(tag, &approval, &candidate).is_err());
        }
        approval["build_id"] = json!("new");
        check_decision("acceptance", &approval, &candidate).unwrap();
        check_decision("release", &approval, &candidate).unwrap();
        approval["requirements_confirmation"] = json!("withdrawn");
        assert!(check_decision("release", &approval, &candidate).is_err());
    }
}

#[cfg(test)]
mod acceptance_tests {
    use super::*;

    #[test]
    fn a_delegated_delivery_is_decided_by_its_contract_tests_only() {
        let signed = json!({"verification":{"kind":"service","cases":[
            {"kind":"positive"},{"kind":"holdout"}]}});
        let criteria = json!({"verification":{"kind":"service","cases":[{"kind":"positive"}]}});
        assert_eq!(
            deciding_cases(&signed, Some(&criteria))["verification"],
            criteria["verification"]
        );
        // Without a delegation every signed case still decides.
        assert_eq!(deciding_cases(&signed, None), signed);
    }

    #[test]
    fn a_contract_without_hold_out_cases_reports_nothing_to_hold_out() {
        let signed = json!({"verification":{"kind":"service","cases":[{"kind":"positive"}]}});
        assert_eq!(
            holdout_outcome(std::path::Path::new("/nonexistent/c.zip"), &signed)["passed"],
            true
        );
    }
}
