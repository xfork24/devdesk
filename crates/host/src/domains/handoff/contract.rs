//! The service form of the managed SDK handoff uses the existing immutable
//! definition and grant. Neither the service child nor the offer supplies H1.
use super::*;

fn text<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| err("invalid_params", format!("委托依据缺少 {key}")))
}

pub(super) fn validate(ticket: &Value) -> Result<()> {
    let req = &ticket["request"];
    let data = &req["data"];
    let basis = &ticket["source_basis"];
    let contract = &basis["contract"];
    let change = &basis["extension"];
    let baseline = match contract.get("baseline_commit") {
        None | Some(Value::Null) => None,
        Some(_) => Some(text(contract, "baseline_commit")?),
    };
    let key = text(req, "request_key")?;
    let method = text(data, "service")?
        .rsplit_once('.')
        .map(|(_, name)| name);
    if method == Some("package-repair") || data.get("repair_of").is_some() {
        let prior = &data["repair_of"];
        require(
            method == Some("package-repair")
                && text(prior, "delegation_id").is_ok_and(is_digest)
                && text(prior, "report_digest").is_ok_and(is_digest)
                && text(prior, "defect").is_ok(),
            "修复委托须用 package-repair，data.repair_of 必须含已交付原票 delegation_id、原回报 report_digest 和非空缺陷说明 defect。请先用 query.workflow_delegation 核对原票和最新修订，勿盲目重发或改用 package-change",
        )?;
    }
    let expected = if data.get("repair_of").is_some() {
        "package-repair"
    } else if change["intent"] == "modify" {
        "package-change"
    } else {
        "package-delivery"
    };
    require(
        method == Some(expected),
        "data.service 与本次签署的业务意图不符，修复时须同时传 data.repair_of",
    )?;
    require(
        data["materials"] == json!([])
            && !["origin", "repository_ref", "target_branch"]
                .iter()
                .any(|k| data.get(k).is_some()),
        "服务委托须传 data.materials=[]，不得传 origin、repository_ref 或 target_branch",
    )?;
    let service_id = text(contract, "service")?;
    require(
        service_id.starts_with(&format!("{key}.")),
        format!(
            "服务契约中的 contract.service（{service_id}）必须以领域标识加点号开头（{key}.<服务名>），否则无法通过委托研发与领域包命名空间校验；请退回定义阶段修正 contract.service 与 verification.service 后重签 H1"
        ),
    )?;
    require(
        text(basis, "confirmation_id").is_ok()
            && text(basis, "output_id").is_ok()
            && text(basis, "authorization_digest").is_ok_and(is_digest)
            && text(basis, "digest").is_ok_and(is_digest)
            && text(contract, "business_id").is_ok()
            && contract["version"].as_u64().is_some_and(|v| v > 0)
            && baseline.is_none_or(|b| b.len() == 40 && b.bytes().all(|c| c.is_ascii_hexdigit()))
            && [
                "inputs",
                "outputs",
                "permissions",
                "interactions",
                "exceptions",
                "files",
                "cancellation",
                "first_use",
            ]
            .iter()
            .all(|k| text(contract, k).is_ok())
            && matches!(
                contract["frontend"].as_str(),
                Some("headless" | "internal" | "external" | "workbench")
            )
            && contract["delivery_modes"].as_array().is_some_and(|m| {
                !m.is_empty()
                    && m.iter()
                        .all(|v| matches!(v.as_str(), Some("none" | "interactive")))
            })
            && data.get("contract").is_none_or(|v| v == contract),
        "服务委托须核对原 H1、授权摘要和服务契约，data.contract 由平台按签署依据附加",
    )?;
    require(
        text(data, "acceptance").is_ok(),
        "data.acceptance 须为非空文本，请逐项说明公开验收条件，不能转交测试清单或留验数据",
    )?;
    if !change.is_null() {
        require(
            change["domain"] == key
                && change["business"] == contract["business_id"]
                && baseline.is_some_and(|b| change["commit"] == b)
                && text(change, "digest").is_ok_and(is_digest)
                && change["engineering"] == req["destination"]
                && change["package_path"] == path(data)?,
            "服务变更必须引用原业务、原包和授权源码位置",
        )?;
    }
    Ok(())
}

pub(in crate::domains) fn feature(ticket: &Value, data: &mut Value) -> Result<()> {
    validate(ticket)?;
    let basis = &ticket["source_basis"];
    let directory = path(data)?.to_owned();
    let context = &data["implementation_context"];
    let instructions = context
        .as_str()
        .or_else(|| context["instructions"].as_str())
        .unwrap_or_default();
    // Keep the existing Feature delivery schema and all in-flight workflow
    // revisions. The Host projects the signed contract and live L0/L1 platform
    // capabilities into its frozen inputs so delegated L2 development reuses
    // platform primitives instead of reimplementing them.
    let mut facts = json!({"service":data["service"],"contract":basis["contract"],"confirmation_id":basis["confirmation_id"],
        "definition_digest":basis["digest"],"source_digest":basis["extension"]["digest"],
        "source_version":basis["extension"]["version"],"intent":basis["extension"]["intent"],
        "platform":platform_reuse_summary()});
    // The candidate check compares the package manifest's top-level id with the signed domain, so
    // the developer must be told the exact value instead of inheriting an older package's id.
    if let Some(domain) = basis["public_blueprint"]["domain"].as_str() {
        facts["manifest_domain_id"] = json!(domain);
    }
    if let Some(scope) = blueprint_reuse_scope(&basis["public_blueprint"]) {
        facts["blueprint_scope"] = scope;
    }
    let guidance = "项目经理核对已签契约与公开判据，矛盾走原追问。请在 PRD 中向设计、规划与评审明确分工。新开发的业务领域包必须充分复用 platform 中的 L0 概念（Skill 沉淀岗位提示词并在 catalog 能力的 skills 字段里绑定、输出走版本化 Delivery+Spec 并在能力或步骤的 spec_refs 里绑定；domain.json 的顶层 id 必须等于 facts.manifest_domain_id（已有清单的 id 不同时，改成该 id，不要沿用旧 id；runtime.handlers 的每个键也必须以该 id 加点开头，旧包遗留的处理器改名或删除）；domain.json 的 services 只允许 id、version、title、handler、modes、input_schema 等 SDK 清单字段，不得写入 required_skill_refs 之类的自定义字段、核心推理用 Agent、能力经服务注册暴露）与 L1 扩展组/平台处理器及 SDK 契约，对照 blueprint_scope 仅在 L2 实现领域专有逻辑；禁止在领域包内重复实现平台能力，遇真实 L0/L1 缺口须回传确认，权限遵循最小声明。每个 Task 必须有独立可验证的产品增量，先证实原行为失败，再实现、复测和合入。单点修复保持一个 Task。纯回归、合入后受管构建与接入方留验列作验收条件，勿另建开发任务。交付 L2、业务标识与获准 L3，保留旧版并说明迁移回退。核实真实测试命令、权限、源码和候选回归，覆盖正反例、兼容与取消。禁止用原型或手工包替代合入及受管构建。";
    let questions = r#"补问通过 needs_input，summary 只写 @question {"question":"单个公开问题"}。已签事实逐字使用 facts.question。不要夹带历史、编号、路径、答复或下一问。"#;
    let repair = if data.get("repair_of").is_some() {
        let commit = text(ticket, "service_baseline")?;
        require(
            commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "原交付修复基线无效",
        )?;
        facts["service_baseline"] = json!(commit);
        "修复从 service_baseline 指定的原交付提交开始，保留其全部行为。contract.baseline_commit 仅是 H1 签署时的基线。需求、设计、开发和复测须核对修复起点。\n"
    } else {
        ""
    };
    let frozen = format!("{instructions}\n{guidance}\n{questions}\n{repair}{facts}");
    let chars = frozen.chars().count();
    require(
        chars <= 12288,
        format!(
            "工程说明与签署契约合计 {chars} 字，超过 12288 字上限，请缩短工程说明并保留完整签署契约"
        ),
    )?;
    data["implementation_context"] = json!({"package_path":directory,"instructions":frozen});
    for key in ["service", "contract"] {
        data.as_object_mut()
            .ok_or_else(|| err("invalid_params", "无效工程说明"))?
            .remove(key);
    }
    Ok(())
}

pub(super) fn candidate(ticket: &Value, manifest: &Value, proof: &mut Value) -> Result<()> {
    let basis = &ticket["source_basis"];
    let contract = &basis["contract"];
    let id = &contract["service"];
    let version = &contract["version"];
    let declared = |s: &Value| s["id"] == *id && s["version"] == *version;
    let service = manifest["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| declared(s))
        .ok_or_else(|| err("invalid_params", "候选缺少已签服务或版本"))?;
    let business = manifest["businesses"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| b["id"] == contract["business_id"])
        .ok_or_else(|| err("invalid_params", "候选缺少已签业务"))?;
    let modes = contract["delivery_modes"]
        .as_array()
        .ok_or_else(|| err("invalid_params", "缺少交付模式"))?;
    require(
        manifest["id"] == ticket["request"]["request_key"]
            && text(manifest, "version").is_ok()
            && service["internal"] != true
            && service["handler"].is_string()
            && service["modes"].as_array().is_some_and(|actual| {
                actual.len() == modes.len() && modes.iter().all(|mode| actual.contains(mode))
            })
            && business["services"]
                .as_array()
                .is_some_and(|items| items.iter().any(declared))
            && (!matches!(contract["frontend"].as_str(), Some("headless" | "external"))
                || business["entry"].is_null()),
        "候选业务归属、交付模式或前端超出已签范围",
    )?;
    proof["candidate"] = json!({"business_id":contract["business_id"],"service":id,"service_version":version,
        "version":manifest["version"],"commit":proof["commit"],"baseline_commit":contract["baseline_commit"],
        "permissions_digest":configuration_hash(&manifest["requires"]),
        "contract_digest":configuration_hash(contract),"service_digest":configuration_hash(service),
        "confirmation_id":basis["confirmation_id"],"definition_digest":basis["digest"]});
    Ok(())
}

#[cfg(test)]
#[path = "contract_tests.rs"]
mod tests;

/// Only public identifiers and dependencies belong in a redistributable ZIP.
/// H1 evidence, input text and acceptance examples stay in the source project.
pub(in crate::domains) fn public_blueprint(plan: &Value) -> Value {
    let items=plan["items"].as_array().into_iter().flatten().map(|item|{
        let safe_refs = |list:&Value| list.as_array().into_iter().flatten().filter_map(Value::as_str)
            .filter(|id|id.len()<=180 && id.bytes().all(|c|c.is_ascii_alphanumeric()||b"-._:".contains(&c)))
            .map(str::to_owned).collect::<Vec<_>>();
        let id=&item["id"];
        json!({"id":id,"title":id,"method":item["method"],"owner":"业务负责人",
               "evidence":"原签署定义","acceptance":"按已签服务契约验收","links":safe_refs(&item["links"]),"refs":safe_refs(&item["refs"])})
    }).collect::<Vec<Value>>();
    json!({"domain":plan["domain"],"revision":plan["revision"],"mode":plan["mode"],"items":items})
}

fn platform_reuse_summary() -> Value {
    let caps = devdesk_core::domain_protocol::Capabilities::current();
    let extensions: Vec<String> = caps
        .extensions
        .iter()
        .map(|ext| format!("{}/{}", ext.id, ext.version))
        .collect();
    const REUSABLE: &[&str] = &[
        "material.process",
        "materials.capture",
        "entities.create",
        "entities.patch",
        "spec.lint",
        "workflow.service",
        "workflow.delegation.offer",
        "workflow.delegation.adopt",
    ];
    let handlers: Vec<&str> = REUSABLE
        .iter()
        .copied()
        .filter(|name| caps.platform_handlers.iter().any(|h| h == name))
        .collect();
    json!({
        "domain_protocol": caps.domain_protocol,
        "package_format": caps.package_format,
        "l0": ["model", "harness", "sandbox", "role", "capability", "agent", "skill", "tool", "delivery", "spec", "workflow", "standard", "service_registry"],
        "l1_extensions": extensions,
        "handlers": handlers,
    })
}

fn blueprint_reuse_scope(public: &Value) -> Option<Value> {
    let items = public.get("items")?.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut reused = Vec::new();
    let mut domain = Vec::new();
    let mut platform_gaps = Vec::new();
    for item in items.iter().take(48) {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        let Some(method) = item["method"].as_str() else {
            continue;
        };
        match method {
            "reference" | "configuration" | "skill" | "workflow" => {
                let refs: Vec<&str> = item["refs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(4)
                    .collect();
                if refs.is_empty() {
                    reused.push(id.to_owned());
                } else {
                    reused.push(format!("{id}({})", refs.join(",")));
                }
            }
            "domain" => domain.push(id.to_owned()),
            "platform" => platform_gaps.push(id.to_owned()),
            _ => {}
        }
    }
    let mut scope = serde_json::Map::new();
    if !reused.is_empty() {
        scope.insert("reused".into(), json!(reused));
    }
    if !domain.is_empty() {
        scope.insert("domain".into(), json!(domain));
    }
    if !platform_gaps.is_empty() {
        scope.insert("platform_gaps".into(), json!(platform_gaps));
    }
    (!scope.is_empty()).then_some(Value::Object(scope))
}
