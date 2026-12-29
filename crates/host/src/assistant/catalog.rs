//! A projection of current Host registrations. No persistent second registry.
use super::*;
use crate::material_processor::material_operations;
use devdesk_core::domain_protocol::Capabilities;

pub(super) fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub(super) fn rows(app: &App, operator: &str) -> Result<Vec<Value>> {
    let w = app.workspace()?;
    let packages = w.domain_packages()?;
    let overview = crate::domains::services_overview(&w, packages)?;
    let mut rows = vec![];
    for domain in items(&overview["domains"]) {
        for service in items(&domain["services"]) {
            let id = string(service, "id")?;
            let internal = service["internal"] == true;
            rows.push(json!({"reference":format!("service:{id}@{}",service["version"]),"layer":"L2","title":service["title"],"description":service["contract"]["description"],"domain":domain["domain"],"package":domain["package"]["digest"],"projects":domain["projects"],"service":service,"route":if internal {"delegation_only"} else {"submit"}}));
        }
        rows.push(json!({"reference":format!("domain:{}",domain["domain"].as_str().unwrap_or_default()),"layer":"L3","title":domain["domain"],"route":"workbench","projects":domain["projects"],"businesses":domain["businesses"],"package":domain["package"]}));
    }
    for (view, title) in [
        ("operations", "工作与待办"),
        ("services", "领域服务"),
        ("packages", "领域管理"),
    ] {
        rows.push(json!({"reference":format!("workbench:{view}"),"title":title,"layer":"L3","route":"workbench","url":format!("/?view={view}")}));
    }
    let (_, discovery) = Capabilities::current_with_discovery();
    let discovery = json!(discovery);
    for kind in ["handlers", "rpc"] {
        for (name, info) in discovery[kind].as_object().into_iter().flatten() {
            rows.push(json!({"reference":format!("{kind}:{name}"),"layer":info["layer"].as_str().unwrap_or("L0"),"title":name,"route":"inspect_only","contract":info}));
        }
    }
    let installed = packages.external_extensions()?;
    for ext in devdesk_core::registered_platform_extensions() {
        let Some(bundle) = ext.configuration_bundle() else {
            continue;
        };
        let active = items(&installed["extensions"]).any(|e| {
            e["id"] == ext.id()
                && e["status"] == "active"
                && e["review"]["signature"]["status"] == "trusted"
        });
        for record in bundle.entries.into_iter().filter(|r| r.r#type == "tool") {
            let def: devdesk_domain::ToolDefinition =
                serde_json::from_value(record.data.clone())
                    .map_err(|e| err("invalid_contract", e.to_string()))?;
            let handler = def.handler_id();
            let semantics = &discovery["handlers"][handler];
            let safe = active
                && ext.execution_revision().is_some()
                && def.implementation == "platform"
                && def.runtime.is_none()
                && def.capabilities.is_empty()
                && semantics["read_only_agent_call"] == true
                && semantics["requires_network"] == false
                && semantics["requires_runtime_lease"] == false
                && ext
                    .descriptors()
                    .iter()
                    .any(|d| !d.privileged && d.handlers.iter().any(|h| h.name == handler));
            rows.push(json!({"reference":format!("tool:{}",record.id),"layer":"L1","title":record.name,"description":def.description.as_deref().or_else(||def.input_schema["description"].as_str()),"route":if safe {"extension"}else{"workflow_only"},"handler":handler,"source":ext.id(),"revision":ext.execution_revision(),"tool":record.id,"contract":record.data,"semantics":semantics}));
        }
    }
    let l1 = crate::domains::l1::catalog(false);
    for group in items(&l1["extensions"]) {
        rows.push(json!({"reference":format!("extension:{}",group["reference"].as_str().unwrap_or_default()),"layer":"L1","title":group["id"],"route":"inspect_only","contract":group}));
    }
    let material_tools = devdesk_core::tool_selection("material.process.assistant")?;
    let [material_tool] = material_tools.as_slice() else {
        return Err(err("invalid_template", "助手必须选定一个材料处理工具"));
    };
    for service in items(&l1["materials"]["services"]) {
        for op in items(&service["operations"]).filter_map(Value::as_str) {
            let contract = material_operations::operation(op);
            rows.push(json!({"reference":format!("material:{op}"),"layer":"L1","title":service["name"],"description":service["description"],"operation":op,"route":if contract["produces"].is_null() {"material"} else {"workflow_only"},"contract":contract,"tool":material_tool,"input":"prepare 只传 reference 和 input，省略 project_id 与 mode。无参数请传空对象。自动绑定本轮附件，不传 operation 或 command_id。识别前执行 material:ocr_options 查询可用方案，显式选择时 input 带 ocr 对象，例如 {\"ocr\":{\"profile\":\"…\",\"policy_revision\":\"…\"}}，两项都取自查询结果。"}));
        }
    }
    let models = devdesk_core::registered_text_recognition();
    for row in rows
        .iter_mut()
        .filter(|r| r["operation"] == "recognize" || r["operation"] == "ocr_options")
    {
        row["providers"] = json!(
            models
                .iter()
                .map(|m| json!({"profile":m["profile"],"model":m["model"],"extension":m["extension"]}))
                .collect::<Vec<_>>()
        );
        row["provider_revision"] = json!(hash(&models));
    }
    improvement::register(&mut rows);
    delivery::register(app, operator, &mut rows);
    rows.sort_by_key(|r| {
        (
            matches!(r["route"].as_str(), Some("inspect_only" | "workflow_only")),
            r["reference"].as_str().unwrap_or_default().to_owned(),
        )
    });
    Ok(rows)
}

pub(super) fn search(rows: &[Value], c: &CapabilityCall<'_>) -> Result<Value> {
    let mut response = search_page(rows, c.arguments)?;
    response["attachments"] = json!(c.materials);
    Ok(response)
}

fn search_page(rows: &[Value], a: &Value) -> Result<Value> {
    let snapshot = hash(&rows);
    require(
        a.get("snapshot").is_none_or(|s| s == &snapshot),
        "目录已变化，请重新查询",
    )?;
    let query = a["query"].as_str().unwrap_or_default().to_lowercase();
    let start = a["cursor"].as_u64().unwrap_or(0) as usize;
    let matched: Vec<_> = rows
        .iter()
        .filter(|r| {
            if a.get("layer").is_some_and(|l| l != &r["layer"]) {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            let data = r.to_string().to_lowercase();
            query.split_whitespace().any(|term| data.contains(term))
        })
        .collect();
    let total = matched.len();
    let mut counts = std::collections::BTreeMap::new();
    let mut routes = std::collections::BTreeMap::new();
    for r in &matched {
        let layer = string(r, "layer")?;
        *counts.entry(layer).or_insert(0usize) += 1;
        let group = routes
            .entry(layer)
            .or_insert_with(std::collections::BTreeMap::new);
        *group.entry(string(r, "route")?).or_insert(0usize) += 1;
    }
    let internal: usize = routes
        .values()
        .filter_map(|group| group.get("delegation_only"))
        .sum();
    let page: Vec<_> = matched
        .into_iter()
        .skip(start)
        .take(24)
        .map(summary)
        .collect();
    let next = start.saturating_add(page.len());
    Ok(json!({
        "snapshot":snapshot,"total":total,"by_layer":counts,"routes_by_layer":routes,
        "filter_hint":"按层查询请传 layer。领域服务看 L2，宿主工具和材料看 L1。",
        "evidence_hint":"引用原始 reference、layer 和 route。仅 delegation_only 计入内部委托。名称相近的查询不代表同一操作。可受理、已执行和已部署分别核对；就绪诊断须有当前 describe 或执行回执依据。",
        "internal":internal,"items":page,"next_cursor":(next<total).then_some(next)
    }))
}

/// Document the wrapper separately from the target's own input schema.
pub(super) fn describe(mut row: Value) -> Value {
    row["prepare"] = match row["route"].as_str() {
        Some("submit") => json!({
            "required":["reference","project_id","input"],
            "optional":["mode"],
            "project_id":"选择当前绑定的项目",
            "modes":row["service"]["contract"]["modes"]
        }),
        Some("extension" | "material" | "delivery" | "drafts" | "improvement") => json!({
            "required":["reference","input"],
            "omit":["project_id","mode"]
        }),
        _ => Value::Null,
    };
    row
}

fn summary(r: &Value) -> Value {
    let mut row = json!({
        "reference":r["reference"], "title":r["title"],
        "route":r["route"], "layer":r["layer"]
    });
    if let Some(desc) = r["description"].as_str() {
        row["description"] = json!(desc.chars().take(160).collect::<String>());
    }
    if r["layer"] == "L2" {
        row["modes"] = r["service"]["contract"]["modes"].clone();
        row["published"] = r["service"]["published"].clone();
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_parameters_belong_to_the_route_not_the_previous_project() {
        let tool = describe(json!({"route":"extension"}));
        assert_eq!(tool["prepare"]["omit"], json!(["project_id", "mode"]));
        let service =
            describe(json!({"route":"submit","service":{"contract":{"modes":["interactive"]}}}));
        assert_eq!(service["prepare"]["modes"], json!(["interactive"]));
        assert!(
            service["prepare"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("project_id"))
        );
        for route in [
            "workflow_only",
            "inspect_only",
            "delegation_only",
            "workbench",
        ] {
            assert!(describe(json!({"route":route}))["prepare"].is_null());
        }
    }

    #[test]
    fn route_totals_are_scoped_to_the_filter_and_span_pages() {
        let mut rows: Vec<_> = (0..24)
            .map(|i| {
                json!({
                    "reference":format!("rpc:query.record{i}"),"layer":"L0","route":"inspect_only"
                })
            })
            .collect();
        rows.push(json!({"reference":"service:record@2","layer":"L2","route":"delegation_only"}));
        rows.push(json!({"reference":"tool:record:3","layer":"L1","route":"extension"}));
        let page = search_page(&rows, &json!({})).unwrap();
        assert_eq!(page["next_cursor"], 24);
        assert_eq!(page["internal"], 1);
        assert_eq!(
            page["routes_by_layer"],
            json!({
                "L0":{"inspect_only":24}, "L1":{"extension":1},"L2":{"delegation_only":1}
            })
        );
        let args = json!({"cursor":24,"snapshot":page["snapshot"]});
        let last = search_page(&rows, &args).unwrap();
        assert_eq!(last["routes_by_layer"], page["routes_by_layer"]);
        let filtered = search_page(&rows, &json!({"layer":"L0"})).unwrap();
        assert_eq!(filtered["internal"], 0);
        assert_eq!(
            filtered["routes_by_layer"],
            json!({"L0":{"inspect_only":24}})
        );
        rows[25]["route"] = json!("workflow_only");
        assert!(search_page(&rows, &args).is_err());
    }
}
