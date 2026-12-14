//! Typed source edges. Free text, literal inputs and example JSON never create dependencies.
use crate::*;
use serde_json::json;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationEdge {
    pub from: Id,
    pub path: String,
    pub relation: String,
    pub expected_type: String,
    pub to: Id,
}
pub fn configuration_edges(record: &ConfigurationRecord) -> Result<Vec<ConfigurationEdge>> {
    let mut edges = Vec::new();
    let mut add = |path: String, kind: &str, value: &Value| -> Result<()> {
        if value.is_null() {
            return Ok(());
        }
        let items: Vec<_> = match value {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("{path}/{i}"), v))
                .collect(),
            v => vec![(path, v)],
        };
        for (path, item) in items {
            let target = item.as_str().ok_or_else(|| {
                err(
                    "invalid_reference",
                    format!("{} {path}: 引用必须为字符串", record.id),
                )
            })?;
            parse_source_reference(target)
                .map_err(|e| err(&e.code, format!("{} {path}: {}", record.id, e.message)))?;
            edges.push(ConfigurationEdge {
                from: record.id.clone(),
                relation: if kind == "workflow" && record.r#type == "workflow" {
                    "subflow"
                } else {
                    "reference"
                }
                .into(),
                path,
                expected_type: kind.into(),
                to: target.into(),
            });
        }
        Ok(())
    };
    for (key, value) in &record.refs {
        let kind = match key.as_str() {
            "skills" => "skill",
            "tools" => "tool",
            "spec_refs" => "spec",
            "root_workflow_refs" | "default_workflow_ref" => "workflow",
            "base_standard_ref" => "standard",
            "model_providers" => "model_provider",
            "model_catalog_ref" => "model_catalog",
            "harness_ref" => "harness",
            "model_ref" => "model",
            "role_ref" | "role_refs" => "role",
            "capability_ref" => "capability",
            "rsi_agent_ref" => "agent",
            "sandbox_ref" => "sandbox",
            _ => return Err(err("invalid_reference", format!("未知引用字段 {key}"))),
        };
        add(format!("/{key}"), kind, value)?;
    }
    let data = &record.data;
    match record.r#type.as_str() {
        "workflow" => {
            let _: WorkflowDefinition = record.decode()?;
            add(
                "/data/orchestrator_role_ref".into(),
                "role",
                &data["orchestrator_role_ref"],
            )?;
            for (i, stage) in data["stages"].as_array().into_iter().flatten().enumerate() {
                add(
                    format!("/data/stages/{i}/default_role_ref"),
                    "role",
                    &stage["default_role_ref"],
                )?;
            }
            for (i, step) in data["steps"].as_array().into_iter().flatten().enumerate() {
                for (key, kind) in [
                    ("role_ref", "role"),
                    ("tool_ref", "tool"),
                    ("workflow_ref", "workflow"),
                ] {
                    add(
                        format!("/data/steps/{i}/executor/{key}"),
                        kind,
                        &step["executor"][key],
                    )?;
                }
                for key in ["harness_permission_ref", "sandbox_permission_ref"] {
                    add(
                        format!("/data/steps/{i}/{key}"),
                        "permission_profile",
                        &step[key],
                    )?;
                }
                for (key, kind) in [("required_skill_refs", "skill"), ("spec_refs", "spec")] {
                    add(format!("/data/steps/{i}/{key}"), kind, &step[key])?;
                }
                for (name, port) in step["outputs"].as_object().into_iter().flatten() {
                    add(
                        format!("/data/steps/{i}/outputs/{name}/delivery_ref"),
                        "delivery_type",
                        &port["delivery_ref"],
                    )?;
                }
                add(
                    format!("/data/steps/{i}/access/tool_refs"),
                    "tool",
                    &step["access"]["tool_refs"],
                )?;
            }
            for (name, port) in data["inputs"].as_object().into_iter().flatten() {
                add(
                    format!("/data/inputs/{name}/delivery_ref"),
                    "delivery_type",
                    &port["delivery_ref"],
                )?;
            }
        }
        "permission_profile" => {
            add(
                "/data/policy/tool_refs".into(),
                "tool",
                &data["policy"]["tool_refs"],
            )?;
        }
        "model_catalog" => {
            for (i, p) in data["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                add(
                    format!("/data/providers/{i}/provider_ref"),
                    "model_provider",
                    &p["provider_ref"],
                )?;
            }
        }
        "tool" | "integration_binding" => {
            add(
                "/data/integration_ref".into(),
                "integration",
                &data["integration_ref"],
            )?;
        }
        "agent_instance" => {
            add(
                "/data/agent_revision_id".into(),
                "agent",
                &data["agent_revision_id"],
            )?;
        }
        "permission_binding" => {
            add(
                "/data/permission_revision_id".into(),
                "permission_profile",
                &data["permission_revision_id"],
            )?;
            let kind = if data["target"]["kind"] == "harness" {
                "harness"
            } else {
                "sandbox"
            };
            add(
                "/data/target/revision_id".into(),
                kind,
                &data["target"]["revision_id"],
            )?;
        }
        "project_configuration" | "work_configuration" => {
            for (key, kind) in [
                ("workflow_ref", "workflow"),
                ("standard_ref", "standard"),
                ("harness_permission_ref", "permission_profile"),
                ("sandbox_permission_ref", "permission_profile"),
                ("sandbox_ref", "sandbox"),
                ("orchestrator_role_ref", "role"),
            ] {
                add(format!("/data/{key}"), kind, &data[key])?;
            }
            for (role, agent) in data["role_agent_bindings"]
                .as_object()
                .into_iter()
                .flatten()
            {
                add(
                    format!("/data/role_agent_bindings/{role}/role"),
                    "role",
                    &json!(role),
                )?;
                add(format!("/data/role_agent_bindings/{role}"), "agent", agent)?;
            }
        }
        "integration_project_configuration" => {
            for (key, binding) in data.as_object().into_iter().flatten() {
                add(format!("/data/{key}"), "integration_binding", binding)?;
            }
        }
        "standard_derivation" => {
            add(
                "/data/base_standard_ref".into(),
                "standard",
                &data["base_standard_ref"],
            )?;
            for (i, source) in data["override_sources"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let kind = source["kind"].as_str().unwrap_or("");
                require(
                    ["workflow", "delivery_type", "spec"].contains(&kind),
                    "规范覆盖来源类型无效",
                )?;
                add(
                    format!("/data/override_sources/{i}/reference"),
                    kind,
                    &source["reference"],
                )?;
            }
        }
        "skill_package" => {
            for (i, tool) in data["requires_tools"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if tool
                    .as_str()
                    .is_some_and(|v| parse_source_reference(v).is_ok())
                {
                    add(format!("/data/requires_tools/{i}"), "tool", tool)?;
                }
            }
        }
        _ => {}
    }
    Ok(edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_examples_are_not_dependencies_and_nested_ports_are() {
        let source=SourceDefinition{r#type:"workflow".into(),identity:"flow".into(),revision:1,name:"Flow".into(),scope:Scope::global(),refs:References::new(),data:json!({"schema_version":999,"stages":[],"steps":[{"key":"one","name":"Literal spec:1","stage":"","executor":{"type":"control"},"task_instructions":"skill:7","inputs":{"example":{"type":"constant","value":{"tool_ref":"fake:1"}}},"outputs":{"report":{"delivery_ref":"delivery:2"}}}]})}.into_record().unwrap();
        let edges = configuration_edges(&source).unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].to, "delivery:2");
        assert_eq!(edges[0].expected_type, "delivery_type");
    }
}
