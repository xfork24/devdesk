//! The H1 rules. `spec.lint` on a design or signing draft, the pending
//! decision a person sees and the signing gate all call `issues`, so none of
//! them can accept what another refuses. The gate adds only what cannot be
//! known earlier: whether the live package baseline moved since the interview.
//! Rules: `docs/design/service-package-acceptance.md`.
use super::*;
use crate::domains::release::rules::Rule;
use devdesk_domain::StepDefinition;

/// Whether a value is a service design these rules judge.
pub(super) fn applies(value: &Value) -> bool {
    value.is_object()
        && value["verification"]["kind"] == "service"
        && value["blueprint"]["items"].is_array()
}

/// The frozen plan names the rules its delivery types can express
/// (`definition-rules:` tag), so an older plan is never asked for a field its
/// design type refuses.
pub(super) fn selected(steps: &[StepDefinition], rule: &str) -> bool {
    steps
        .iter()
        .flat_map(|s| &s.tags)
        .filter_map(|t| t.strip_prefix("definition-rules:"))
        .flat_map(|list| list.split(','))
        .any(|name| name == rule)
}

fn signing(steps: &[StepDefinition], step: &str) -> bool {
    steps
        .iter()
        .any(|s| s.key == step && s.tags.iter().any(|t| t == decision_tag(true)))
}

type Inputs = std::collections::BTreeMap<String, Value>;

/// Every H1 rule the value breaks, each with its rule id and how to fix it.
pub(super) fn issues(
    steps: &[StepDefinition],
    step: &str,
    inputs: &Inputs,
    value: &Value,
) -> Vec<String> {
    let (brief, draft) = (inputs.get("brief"), inputs.get("draft"));
    let mut found = Vec::new();
    let mut check = |result: Result<()>| found.extend(result.err().map(|e| e.message));
    if signing(steps, step) {
        check(Rule::S1.require(brief.is_some(), "缺少接入申请"));
        check(Rule::S1.require(draft.is_some(), "缺少已通过独立复核的设计稿"));
    }
    let extend = brief.map_or_else(
        || value.get("extension").is_some(),
        |b| b.get("baseline").is_some(),
    );
    if value["verification"]["kind"] == "service" {
        check(check_service_route(value));
        check(check_public_rejection_reasons(value));
        check(super::super::case_files::check(
            value,
            selected(steps, "signed-workbook-source"),
        ));
        check(check_service_namespace(value));
        let contract = &value["contract"];
        check(
            Rule::S5.require(
                ["business_id", "service", "version"]
                    .iter()
                    .all(|k| contract[*k] == value["verification"][*k]),
                "contract 与 verification 的 business_id、service、version 必须完全一致",
            ),
        );
        // A local operator belongs to no customer organization; whether the
        // named account is one is checked with the request's own submitter.
        let pilot = &value["verification"]["pilot"];
        check(Rule::S5.require(
            pilot["source"] != crate::services::release::LOCAL_SOURCE
                || pilot["organization"].is_null(),
            "试点人员在本机工作台办理时，verification.pilot 写 source=\"host\" 和操作员账号，不写 organization",
        ));
        check(check_brief(brief, value));
        check(check_baseline_commit(value, extend));
        found.extend(draft_lint::issues(value));
        found.extend(operation_calls::issues(value));
        found.extend(signed_workbook::issues(
            value,
            selected(steps, "signed-workbook-source"),
            selected(steps, "signed-workbook-trial"),
        ));
        found.extend(super::super::quality::policy_issues(
            value,
            selected(steps, "quality-policy"),
        ));
        if selected(steps, "result-table") {
            found.extend(main_table::issues(value));
        }
        found.extend(super::super::acceptance_criteria::manifest_issues(value));
        found.extend(super::super::acceptance_criteria::material_issues(value));
        found.extend(super::super::acceptance_criteria::page_issues(value));
    }
    found.extend(blueprint_issues(steps, value));
    let mut check = |result: Result<()>| found.extend(result.err().map(|e| e.message));
    check(Rule::S6.require(
        brief.is_none_or(|b| {
            extend == b.get("business").is_some() && extend == value.get("extension").is_some()
        }),
        "扩展字段 extension 必须与接入申请的基线状态（新建/增设/修改）保持一致",
    ));
    if let Some(baseline) = brief
        .map(|b| &b["baseline"])
        .filter(|b| b["source"].is_object())
        && value.get("extension").is_some()
    {
        check(Rule::S7.cite(super::super::extension::check_merge(baseline, value)));
    }
    check(validate_cases(&value["verification"], extend));
    if let Some(draft) = draft {
        check(check_service_draft(draft, value));
    }
    found
}

pub(super) fn checked_issues(
    workspace: &Workspace,
    engine: &Engine,
    project: &str,
    steps: &[StepDefinition],
    step: &StepExecution,
    value: &Value,
) -> Vec<String> {
    let mut found = issues(steps, &step.step, &step.inputs, value);
    if selected(steps, "signed-workbook-source") {
        found.extend(signed_workbook::sealed_sources(
            workspace,
            engine,
            project,
            &step.workflow_instance_id,
            value,
        ));
    }
    found
}

fn check_brief(brief: Option<&Value>, value: &Value) -> Result<()> {
    let Some(brief) = brief.filter(|b| b.get("intent").is_some()) else {
        return Ok(());
    };
    let contract = &value["contract"];
    Rule::S6.require(
        brief["frontend"] == contract["frontend"]
            && brief["delivery_modes"] == contract["delivery_modes"]
            && matches!(
                (
                    brief["intent"].as_str(),
                    value["extension"]["intent"].as_str()
                ),
                (Some("create"), None)
                    | (Some("add"), Some("extend"))
                    | (Some("modify"), Some("modify"))
            ),
        "服务契约的 frontend、delivery_modes 或 extension.intent 与接入申请（brief）不符",
    )
}

fn check_baseline_commit(value: &Value, extend: bool) -> Result<()> {
    let stated = value["contract"].get("baseline_commit");
    let commit = stated.and_then(Value::as_str).unwrap_or_default();
    let valid = commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit());
    if extend {
        Rule::S8.require(
            valid && value["extension"]["commit"].as_str() == Some(commit),
            "增设或修改已有服务时，contract.baseline_commit 必填且必须与 extension.commit 的 40 位提交哈希一致",
        )
    } else {
        Rule::S8.require(
            stated.is_none_or(Value::is_null) || valid,
            "若填写 contract.baseline_commit，必须是 40 位十六进制提交哈希；新建服务无基线时可省略",
        )
    }
}

/// The signing gate: the same rules, plus the live baseline of an extension.
pub(in crate::domains::release) fn validate_definition(
    workspace: &Workspace,
    engine: &Engine,
    steps: &[StepDefinition],
    step: &StepExecution,
    definition: &Value,
) -> Result<()> {
    let project = engine.store.project_id().unwrap_or_default();
    let found = checked_issues(workspace, engine, &project, steps, step, definition);
    require(found.is_empty(), found.join("；"))?;
    if definition.get("extension").is_some() {
        Rule::S7.cite(extension::preconfirm(workspace, engine, step, definition))?;
    }
    Ok(())
}

/// The H1 gate's blueprint rules, read from the same frozen `decision-map:`
/// step tags the gate uses, so a producer's `spec.lint` gives the refusal the
/// gate would give (for example a `reference` item without `refs`).
fn blueprint_issues(steps: &[StepDefinition], value: &Value) -> Vec<String> {
    steps
        .iter()
        .flat_map(|s| s.tags.iter())
        .filter_map(|t| t.strip_prefix("decision-map:"))
        .filter_map(|rule| super::coverage::mapped(rule, value).err())
        .map(|error| Rule::S2.issue(error.message))
        .collect()
}

pub(in crate::domains::release) fn relevant(definition: &Value, method: &str) -> bool {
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

pub(in crate::domains::release) fn validate_cases(plan: &Value, extension: bool) -> Result<()> {
    Rule::S11.cite(case_matrix(plan, extension))
}

fn case_matrix(plan: &Value, extension: bool) -> Result<()> {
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
            fields.iter().all(|key| {
                let key = key.as_str().unwrap();
                !plan["first"]["expected"][key].is_null()
                    || plan["first"]["workbook_sources"][key]["kind"] == "trial"
            }),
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
        trial_case(i, cases, keys, service)?;
    }
    Ok(())
}

/// Names the case and the one condition it breaks: a combined message made
/// its reader change parts of the case that were right.
fn trial_case(i: usize, cases: &[Value], keys: &[Value], service: bool) -> Result<()> {
    let case = &cases[i];
    let kind = case["kind"].as_str().unwrap_or_default();
    let name = format!("第 {} 个试装样例（{kind}）", i + 1);
    require(
        matches!(kind, "positive" | "negative" | "holdout" | "regression"),
        format!("{name}的 kind 须为 positive、negative、holdout 或 regression"),
    )?;
    require(
        case["input"].is_object(),
        format!("{name}的 input 须为对象"),
    )?;
    if let Some(first) = cases[..i]
        .iter()
        .position(|v| same_submission(v, case, service))
    {
        return Err(err(
            "invalid_params",
            format!(
                "{name}与第 {} 个的提交内容相同，试装样例须各自独立。同一服务要验证连续重交时，用 regression 并给出与 positive 不同的预期",
                first + 1
            ),
        ));
    }
    if kind == "negative" {
        require(
            case["expected"] == json!({}),
            format!("{name}是拒绝样例，没有产物，expected 须为空对象"),
        )?;
        return require(
            text(case, "reason").is_ok(),
            format!("{name}须在 reason 写明拒绝原因"),
        );
    }
    let missing: Vec<_> = keys
        .iter()
        .map(|key| key.as_str().unwrap_or_default())
        .filter(|key| case["expected"].get(*key).is_none_or(Value::is_null))
        .collect();
    require(
        missing.is_empty(),
        format!("{name}的 expected 缺少核验字段：{}", missing.join("、")),
    )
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
    Rule::S3.require(
        missing.is_empty(),
        format!(
            "先核对本次变更依赖的平台能力，补齐后重新复核：{} 标为 method=platform，表示 L0/L1 平台缺少、须新建的能力，会阻断签署。复用平台现有能力（如 OCR recognize、表格写出）请改为 method=reference，并在 refs 写出所用平台能力修订（如 builtin-tool-material-process:4）；须由领域包代码实现的改为 method=domain",
            missing.join("、")
        ),
    )?;
    let development = relevant(definition, "domain");
    match definition["delivery_route"].as_str() {
        Some("delegated") => Rule::S3.require(
            development,
            "委托研发须在本次设计的新增或变更范围列明实际待开发领域项（method=domain）",
        ),
        Some("direct") => Rule::S3.require(
            !development && definition.get("extension").is_none(),
            "直接装配仅适用于无待开发领域项的新包，增量业务须复核实际变更和研发路线",
        ),
        _ => Rule::S3.require(false, "未选择受管交付路线"),
    }
}

// The trial matches a literal public error fragment. A delegated implementer
// receives the signed contract, never the private examples or review notes.
pub(in crate::domains::release) fn check_public_rejection_reasons(
    definition: &Value,
) -> Result<()> {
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
        Rule::S12.require(
            case["reason_exact"].is_null() || case["reason_exact"].is_boolean(),
            "反例的 reason_exact 只能是 true 或 false",
        )?;
        Rule::S12.require(
            case["reason"]
                .as_str()
                .is_some_and(|fragment| !fragment.trim().is_empty() && public.contains(fragment)),
            "反例 reason 须是签署契约 exceptions 中对外返回的错误码或原文片段。核验说明和内部引用请留在复核记录",
        )?;
    }
    Ok(())
}

pub(in crate::domains::release) fn check_service_namespace(definition: &Value) -> Result<()> {
    let domain = text(&definition["blueprint"], "domain")?;
    let service = text(&definition["contract"], "service")?;
    let prefix = format!("{domain}.");
    Rule::S4.require(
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
            | "requires_extensions"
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
        "verification",
        "extension",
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
    Rule::S17.require(
        changed.is_empty(),
        format!(
            "签署稿与独立复核的设计不一致，请退回设计和复核，核对 {}（差异字段：{}）",
            changed.join("、"),
            diffs.join("、")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(issues, vec!["[S2] D03.input 未指定引用".to_owned()]);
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

    /// A combined message once made its reader fill in the empty expectation
    /// of correct refusals and miss the one repeated case.
    #[test]
    fn a_wrong_trial_case_is_named_with_the_one_condition_it_breaks() {
        let plan = json!({"workflow_ref":"pkg.register:1","input_type":"pkg.letter:1","output_type":"pkg.record:1",
            "result_fields":["category","count"],"cases":[
                {"kind":"positive","input":{"id":1},"expected":{"category":0,"count":1}},
                {"kind":"negative","input":{"id":2},"reason":"拒绝","expected":{}},
                {"kind":"holdout","input":{"id":3},"expected":{"category":0,"count":1}}]});
        validate_cases(&plan, false).unwrap();
        for (index, field, value, said) in [
            (
                2,
                "input",
                json!({"id":1}),
                "第 3 个试装样例（holdout）与第 1 个的提交内容相同",
            ),
            (
                1,
                "expected",
                json!({"count":1}),
                "第 2 个试装样例（negative）是拒绝样例",
            ),
            (
                1,
                "reason",
                json!(""),
                "第 2 个试装样例（negative）须在 reason",
            ),
            (
                0,
                "expected",
                json!({"category":0}),
                "第 1 个试装样例（positive）的 expected 缺少核验字段：count",
            ),
            (
                0,
                "input",
                json!([]),
                "第 1 个试装样例（positive）的 input 须为对象",
            ),
        ] {
            let mut bad = plan.clone();
            bad["cases"][index][field] = value;
            let error = validate_cases(&bad, false).unwrap_err().to_string();
            assert!(error.contains(said), "{error}");
        }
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

    fn plan(tags: Value) -> Vec<StepDefinition> {
        serde_json::from_value(json!([
            {"key":"outline","name":"design","stage":"define","executor":{"type":"agent","role_ref":"r:1"}},
            {"key":"definition","name":"H1","stage":"define","executor":{"type":"agent","role_ref":"r:1"},"tags":tags}]))
        .unwrap()
    }

    #[test]
    fn workbook_gate_reports_each_invalid_source() -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            crate::Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters())?;
        let project = workspace.dispatch(
            "project.create",
            json!({"command_id":devdesk_core::id(),"payload":{"title":"Workbook fields"}}),
        )?;
        let project = project["id"].as_str().unwrap();
        let engine = workspace.project_engine(Some(project))?;
        let mut value = design();
        value["verification"]["first"]["workbook_sources"] = json!({
            "alpha":{"kind":"trial","case_index":99},
            "beta":{"kind":"generated","case_index":0,"generation_command":"no-such-command"}
        });
        let steps = plan(json!(["definition-rules:signed-workbook-source"]));
        let step = serde_json::from_value(json!({"id":"test","workflow_instance_id":"test",
            "workflow_revision_id":"test","path":"/outline","step":"outline","round":1,
            "sequence":1,"status":"running","input_digest":"","inputs":{},"outputs":{},"reason":""})).unwrap();
        let found = checked_issues(&workspace, &engine, project, &steps, &step, &value);
        assert!(
            found
                .iter()
                .any(|issue| issue.contains("workbook_sources.alpha")
                    && issue.contains("位置不存在"))
        );
        assert!(
            found
                .iter()
                .any(|issue| issue.contains("workbook_sources.beta")
                    && issue.contains("回执不可追溯"))
        );
        Ok(())
    }

    /// A design every rule accepts, for a service with files, recognition,
    /// a person's answer and state.
    fn design() -> Value {
        let file =
            |c: char| json!([{"material_id":"m","name":"a.pdf","sha256":c.to_string().repeat(64)}]);
        json!({
            "blueprint":{"domain":"scale","revision":1,"mode":"light","items":[
                {"id":"D06.read","title":"读取","owner":"业务方","method":"domain","evidence":"样例","acceptance":"测试","links":[],"refs":[],
                    "calls":[{"operation":"pdf_merge","files_per_call":4}]}]},
            "delivery_route":"delegated","model_revision":1,"changes":[],
            "contract":{"business_id":"weigh","service":"scale.weigh","version":1,"frontend":"headless",
                "delivery_modes":["interactive"],"exceptions":"UNIT_UNKNOWN 单位不认识","requires_rpc":["query.domain.entity","domain.entity.put"],
                "service_schema":{"input_schema":{"type":"object"},"output_schema":{"type":"object"},"min_files":1,"max_files":3,
                    "materials":["recognize","pdf_merge"],
                    "interactions":[{"role":"approver","actions":["approve"]}],
                    "operations":{"load":{"kind":"query","target":"query.domain.entity","effect":"state_get","fixed":{"type_ref":"scale.ledger:1"}},
                        "save":{"kind":"command","target":"domain.entity.put","effect":"state_put","fixed":{"type_ref":"scale.ledger:1"}}}}},
            "verification":{"kind":"service","business_id":"weigh","service":"scale.weigh","version":1,
                "pilot":{"source":"s","subject":"u"},"result_fields":["entries"],
                "quality_policy":{"min_samples":1,"min_field_accuracy":0.5,"max_unflagged_errors":0},
                "first":{"input":{"n":0},"expected":{"entries":[{"weight":"1"}]},"files":file('a')},
                "cases":[{"kind":"positive","input":{"n":1},"expected":{"entries":[{"weight":"1"}]},"files":file('a')},
                    {"kind":"negative","input":{"n":2},"expected":{},"reason":"UNIT_UNKNOWN","files":file('b')},
                    {"kind":"holdout","input":{"n":3},"expected":{"entries":[{"weight":"9"}]},"files":file('c')}]}})
    }

    const TAGS: [&str; 3] = [
        "required-decision:definition",
        "decision-map:blueprint:D06",
        "definition-rules:quality-policy,result-table",
    ];

    fn brief() -> Value {
        json!({"intent":"create","frontend":"headless","delivery_modes":["interactive"]})
    }

    fn rules_broken(step: &str, brief: &Value, draft: &Value, value: &Value) -> Vec<String> {
        let inputs = Inputs::from([
            ("brief".into(), brief.clone()),
            ("draft".into(), draft.clone()),
        ]);
        issues(&plan(json!(TAGS)), step, &inputs, value)
    }

    fn ids(found: &[String]) -> std::collections::BTreeSet<&str> {
        found
            .iter()
            .map(|m| m.trim_start_matches('[').split(']').next().unwrap())
            .collect()
    }

    /// One wrong value per rule, checked as a designer lints it and as the
    /// signing step does. The answers are the same rule by the same words.
    #[test]
    fn every_design_rule_refuses_its_own_defect_alike_at_design_and_signature() {
        let good = design();
        assert_eq!(
            rules_broken("definition", &brief(), &good, &good),
            Vec::<String>::new()
        );
        let mut proven = std::collections::BTreeSet::new();
        for (rule, pointer, bad) in [
            ("S2", "/blueprint/items/0/owner", json!("待定")),
            ("S3", "/delivery_route", json!("direct")),
            ("S4", "/contract/service", json!("weigh")),
            ("S5", "/verification/version", json!(2)),
            ("S6", "/contract/frontend", json!("external")),
            ("S8", "/contract/baseline_commit", json!("main")),
            ("S9", "/contract/service_schema/interactions", json!([])),
            ("S10", "/verification/cases/0/files", json!([])),
            ("S11", "/verification/cases/1/kind", json!("positive")),
            ("S12", "/verification/cases/1/reason", json!("内部说明")),
            ("S12", "/verification/cases/1/reason_exact", json!("是")),
            (
                "S13",
                "/verification/cases/2/files",
                good["verification"]["first"]["files"].clone(),
            ),
            (
                "S14",
                "/verification/first/responses",
                json!([{"role":"approver","action":"approve","answer":{"fixes":{"1:weight":"1"}}}]),
            ),
            (
                "S15",
                "/contract/service_schema/operations/save/fixed/type_ref",
                json!("ledger"),
            ),
            (
                "S16",
                "/contract/service_schema/operations/save/fixed/type_ref",
                json!("scale.other:1"),
            ),
            (
                "S18",
                "/verification/quality_policy",
                json!({"min_samples":1}),
            ),
            (
                "P1",
                "/contract/service_schema/materials/0",
                json!("application/pdf"),
            ),
            (
                "S20",
                "/contract/service_schema/ui",
                json!({"result":{"table":"lines"}}),
            ),
            ("P2", "/blueprint/items/0/calls/0/files_per_call", json!(9)),
        ] {
            let mut wrong = good.clone();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            let parent = wrong.pointer_mut(parent).unwrap();
            match parent {
                Value::Array(items) => items[key.parse::<usize>().unwrap()] = bad,
                other => other[key] = bad,
            }
            let linted = rules_broken("outline", &brief(), &wrong, &wrong);
            assert!(ids(&linted).contains(rule), "{rule} {pointer}: {linted:?}");
            assert_eq!(
                linted,
                rules_broken("definition", &brief(), &wrong, &wrong),
                "{rule}"
            );
            proven.insert(rule);
        }
        // A signing draft that changed after the review, and one without its inputs.
        let mut edited = good.clone();
        edited["contract"]["exceptions"] = json!("UNIT_UNKNOWN 换了说法");
        assert!(ids(&rules_broken("definition", &brief(), &good, &edited)).contains("S17"));
        let bare = issues(&plan(json!(TAGS)), "definition", &Inputs::new(), &good);
        assert_eq!(ids(&bare).into_iter().collect::<Vec<_>>(), ["S1"]);
        // An extension that ignores its baseline.
        let mut changed = good.clone();
        changed["extension"] = json!({"intent":"extend","business":"weigh"});
        let mut request = brief();
        request["baseline"] = json!({"source":{}});
        request["business"] = json!("weigh");
        let found = rules_broken("definition", &request, &changed, &changed);
        assert!(ids(&found).is_superset(&["S7", "S8"].into()), "{found:?}");
        // A page contract the platform page cannot draw.
        let mut page = good.clone();
        page["contract"]["frontend"] = json!("workbench");
        page["contract"]["service_schema"]["output_schema"] = json!({"properties":{"marks":{"type":"array",
            "items":{"properties":{"field":{},"confidence":{"type":"number"}}}}}});
        let mut request = brief();
        request["frontend"] = json!("workbench");
        assert!(ids(&rules_broken("definition", &request, &page, &page)).contains("P3"));
        proven.extend(["S1", "S7", "S17", "P3"]);
        assert_eq!(proven.len(), 22, "{proven:?}");
    }

    #[test]
    fn a_plan_frozen_before_the_quality_policy_is_not_asked_for_one() {
        let mut old = design();
        old["verification"]
            .as_object_mut()
            .unwrap()
            .remove("quality_policy");
        let inputs = Inputs::from([("brief".into(), brief()), ("draft".into(), old.clone())]);
        let check = |tags: Value| issues(&plan(tags), "definition", &inputs, &old);
        assert!(check(json!(TAGS[..2])).is_empty());
        assert_eq!(
            ids(&check(json!(TAGS))).into_iter().collect::<Vec<_>>(),
            ["S18"]
        );
    }

    fn replay(name: &str) -> Value {
        let root = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/replay/arch-utilities/onboarding"
        );
        let text = std::fs::read_to_string(format!("{root}/{name}.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["value"].clone()
    }

    /// The pilot's first design passed its own lint and its reviewer; a person
    /// found the defects at signature. The corrected design kept the short entity
    /// names that then failed at publication, and boxes whose schema does not say that
    /// they are shares of the picture.
    #[test]
    fn the_recorded_first_design_is_refused_and_the_second_only_for_names_and_boxes() {
        let lint = |value: &Value| issues(&plan(json!([])), "outline", &Inputs::new(), value);
        let first = lint(&replay("outline-r1"));
        let broken = ids(&first);
        for rule in ["S13", "S14", "S16"] {
            assert!(broken.contains(rule), "{rule}: {first:?}");
        }
        let second = lint(&replay("outline-r2"));
        assert_eq!(
            ids(&second).into_iter().collect::<Vec<_>>(),
            ["P3", "S15"],
            "{second:?}"
        );
    }
}
