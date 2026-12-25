//! Explicit adapters. Discovery does not authorize arbitrary RPCs, workflow tools or signatures.
use super::*;
use devdesk_adapters::domain_packages::DomainPackages;
use devdesk_core::{ExtensionToolResult, PlatformExtension, PlatformToolRequest};
use devdesk_domain::{GLOBAL_DISCUSSION_NAMESPACE as GLOBAL, MaterialRef, ToolPermission};
use std::sync::Arc;

pub(super) fn authorize(c: &CapabilityCall<'_>, r: &Value) -> Result<()> {
    let Some(id) = r["tool"].as_str() else {
        return Ok(());
    };
    let name = r["contract"]["qualified_name"]
        .as_str()
        .unwrap_or("material.process");
    let permissions = c
        .session
        .runtime_binding
        .as_ref()
        .and_then(|b| b.permissions.as_ref())
        .ok_or_else(|| err("permission_denied", "缺少权限锁"))?;
    if let Some(refs) = permissions
        .binding_lock
        .as_ref()
        .and_then(|l| l.harness.profile.policy.tool_refs.as_ref())
    {
        require(refs.iter().any(|v| v == id), "Profile 未允许目标工具修订")?;
    }
    for policy in [&permissions.harness.policy, &permissions.sandbox.policy] {
        if let ToolPermission::Restricted { allow, deny } = &policy.tools {
            let matches = |s: &String| s == id || s == name;
            require(
                !deny.iter().any(matches) && (allow.is_empty() || allow.iter().any(matches)),
                "目标工具不在许可范围",
            )?;
        }
    }
    Ok(())
}

fn validate_materials(input: &Value, files: &[MaterialRef]) -> Result<()> {
    if input.is_object()
        && let Ok(m) = serde_json::from_value::<MaterialRef>(input.clone())
    {
        require(
            files.iter().any(|f| json!(f) == json!(m)),
            "仅允许本轮已绑定的附件",
        )?;
    }
    for value in input
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .chain(catalog::items(input))
    {
        validate_materials(value, files)?;
    }
    Ok(())
}
fn extension(r: &Value, v: &Value) -> Result<(Arc<dyn PlatformExtension>, PlatformToolRequest)> {
    let ext = devdesk_core::extension_for_handler(string(r, "handler")?)
        .ok_or_else(|| err("stale", "扩展已撤下"))?;
    require(
        ext.id() == string(r, "source")? && ext.execution_revision() == r["revision"].as_str(),
        "扩展已变化",
    )?;
    let req=serde_json::from_value(json!({"definition_ref":r["tool"],"execution_id":v["id"],"instance_id":v["id"],"owner_id":v["turn"],"project_id":GLOBAL,"definition":r["contract"],"arguments":v["args"]["input"]})).map_err(|e|err("invalid_params",e.to_string()))?;
    Ok((ext, req))
}
pub(super) fn prepare(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &mut Value) -> Result<()> {
    authorize(c, r)?;
    let a = c.arguments;
    let input = &a["input"];
    validate_materials(input, &c.materials)?;
    if r["route"] == "delegation_only" {
        return Err(err(
            "permission_denied",
            "内部服务只能由已绑定的上游流程发起，请查询上游操作进度",
        ));
    }
    if r["route"] != "submit" {
        require(
            a.get("project_id")
                .is_none_or(|id| id == r.get("project").unwrap_or(&json!(GLOBAL)))
                && a.get("mode").is_none_or(|mode| mode == "none"),
            "非领域服务请省略 project_id 和 mode，只传 reference 与 input",
        )?;
    }
    match string(r, "route")? {
        "extension" => {
            let (ext, req) = extension(r, v)?;
            DomainPackages::validate_service(&req.definition.input_schema, input)?;
            let plan = ext.prepare_tool(&c.engine.extension_context(Some(GLOBAL)), &req)?;
            require(
                plan.changes.is_empty() && plan.read_set == Default::default(),
                "需要工作流执行",
            )?;
            v["plan"] = plan.plan;
        }
        "material" => {
            let op = string(r, "operation")?;
            let mut p = input.clone();
            require(
                ["command_id", "project_id", "operation", "calibration"]
                    .iter()
                    .all(|k| p.get(k).is_none()),
                "材料调用不允许覆盖目标或命令身份",
            )?;
            if p.get("materials").is_none() {
                p["materials"] = if matches!(op, "ocr_options" | "document_capabilities") {
                    json!([])
                } else {
                    json!(c.materials)
                };
            }
            let files: Vec<MaterialRef> = serde_json::from_value(p["materials"].clone())
                .map_err(|_| err("invalid_params", "附件引用无效"))?;
            require(
                files
                    .iter()
                    .all(|f| c.materials.iter().any(|g| json!(g) == json!(f))),
                "请使用本轮材料",
            )?;
            p["operation"] = json!(op);
            p["command_id"] = v["id"].clone();
            crate::material_processor::material_operations::admit(op, &p)?;
            if let Some(ocr) = input.get("ocr") {
                let models = devdesk_core::registered_text_recognition();
                let local = models.iter().any(|m| {
                    m["profile"] == ocr["profile"]
                        && m["endpoint"].as_str().is_some_and(|url| {
                            devdesk_adapters::local_ocr::loopback_endpoint(url).is_ok()
                        })
                });
                require(
                    op == "recognize"
                        && local
                        && ocr.as_object().is_some_and(|o| o.len() == 2)
                        && ocr["policy_revision"].is_string(),
                    "仅允许使用已核对修订的本机 OCR 配置",
                )?;
                v["status"] = json!("awaiting_approval");
            }
            v["target"] = p;
        }
        "submit" => {
            let s = &r["service"];
            let project = string(a, "project_id")?;
            require(
                catalog::items(&r["projects"])
                    .any(|p| p["project_id"] == project && p["current"] != false),
                "请选择当前绑定此包的项目",
            )?;
            let mut p = json!({"project_id":project,"service":s["id"],"version":s["version"],"request_key":v["id"],"input":input,"files":[]});
            let contract = crate::services::assistant(app, c.operator, "service.describe", &p)?;
            require(contract == s["contract"], "服务定义已改变")?;
            DomainPackages::validate_service(&contract["input_schema"], input)?;
            let modes = &contract["modes"];
            let mode = a.get("mode").unwrap_or(&modes[0]);
            require(catalog::items(modes).any(|m| m == mode), "模式无效")?;
            require(
                contract["min_files"].as_u64().unwrap_or_default() == 0,
                "此服务需要在项目调用页授权文件",
            )?;
            p["interaction_mode"] = mode.clone();
            let w = app.workspace()?;
            p["assistant_pin"] = json!({"package":r["package"],"bindings":crate::services::binding_status(&w,project,string(s,"id")?,s["version"].as_u64().ok_or_else(||err("invalid_params","无效版本"))?)?});
            v["target"] = p;
            v["status"] = json!("awaiting_approval");
        }
        "release" | "source" => release::prepare(app, c.operator, r, v)?,
        "delivery" => delivery::prepare(app, r, v)?,
        "drafts" => drafts::plan(app, r, v, &input["items"])?,
        _ => {
            return Err(err(
                "permission_denied",
                "只能通过原工作流、受托上游或工作台办理",
            ));
        }
    }
    Ok(())
}
pub(super) fn execute(app: &App, c: &CapabilityCall<'_>, r: &Value, v: &Value) -> Result<Value> {
    match string(r, "route")? {
        "material" => crate::material_processor::process(c.engine, GLOBAL, &v["target"]),
        "submit" => crate::services::assistant(app, c.operator, "service.submit", &v["target"]),
        "extension" => {
            let (ext, req) = extension(r, v)?;
            let result =
                ext.execute_tool(&c.engine.extension_context(Some(GLOBAL)), &req, &v["plan"])?;
            let ExtensionToolResult::Completed(output) = result else {
                return Err(err("pending", "请核对扩展执行状态"));
            };
            DomainPackages::validate_service(&req.definition.output_schema, &output)?;
            Ok(output)
        }
        "source" | "release" => release::execute(app, c, r, v),
        "delivery" => delivery::execute(app, c, r, v),
        "drafts" => drafts::create(app, c.operator, v),
        _ => Err(err("unsupported", "未授权执行")),
    }
}
