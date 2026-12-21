//! Explicit reusable capabilities, visibility and configuration reference checks.
use crate::governance::reference;
use crate::*;

pub(crate) fn role_record<'a>(s: &'a ProjectState, key: &str) -> Result<&'a ConfigurationRecord> {
    s.governance
        .iter()
        .filter(|r| r.r#type == "role" && r.id == key)
        .max_by_key(|r| r.version)
        .ok_or_else(|| err("not_found", format!("Role 不存在: {key}")))
}
pub(crate) fn team_manager_role<'a>(
    s: &'a ProjectState,
    key: &str,
) -> Result<&'a ConfigurationRecord> {
    team_manager_role_with_domain(s, key, None)
}

pub(crate) fn team_manager_role_with_domain<'a>(
    s: &'a ProjectState,
    key: &str,
    domain: Option<(&str, &str)>,
) -> Result<&'a ConfigurationRecord> {
    if let Some((project, manager)) = domain {
        let scope = Scope::project(project);
        let role = declared_workflow_role(s, key, &scope)?;
        let manager = declared_workflow_role(s, manager, &scope)?;
        require(
            role.definition_id == manager.definition_id,
            "只有本领域声明的团队主管可以管理项目和编排流程",
        )?;
        return Ok(role);
    }
    let role = role_record(s, key)?;
    let defaults = current_template_defaults(s)
        .ok_or_else(|| err("configuration_required", "团队主管角色未配置"))?;
    let manager = role_record(s, &text(&defaults, "orchestrator_role_ref")?)?;
    require(
        role.definition_id == manager.definition_id,
        "只有团队主管角色可以管理项目和编排流程",
    )?;
    Ok(role)
}

pub(crate) fn workflow_orchestration_role<'a>(
    state: &'a ProjectState,
    workflow: &ConfigurationRecord,
    legacy_role: Option<&str>,
) -> Result<&'a ConfigurationRecord> {
    if let Some(role) = workflow.data["orchestrator_role_ref"].as_str() {
        return declared_workflow_role(state, role, &workflow.scope);
    }
    let defaults = current_template_defaults(state).unwrap_or(Value::Null);
    let role = legacy_role
        .or_else(|| defaults["orchestrator_role_ref"].as_str())
        .ok_or_else(|| err("configuration_required", "工作流尚未声明编排 Role"))?;
    team_manager_role(state, role)
}

pub(crate) fn declared_workflow_role<'a>(
    state: &'a ProjectState,
    reference: &str,
    scope: &Scope,
) -> Result<&'a ConfigurationRecord> {
    let role = role_record(state, reference)?;
    let available = if scope.is_global() {
        role.scope.is_global()
    } else {
        visible(state, role, scope.project_id())
    };
    require(
        available && !retired(state, role),
        "工作流声明的编排 Role 对此范围不可用",
    )?;
    Ok(role)
}

/// Every controller keeps the role admitted at creation. Workspace controllers
/// are checked against the configured team role when they are opened.
pub(crate) fn admitted_controller_role<'a>(
    state: &'a ProjectState,
    controller: &WorkflowController,
) -> Result<&'a ConfigurationRecord> {
    declared_workflow_role(
        state,
        &controller.role_ref,
        &Scope::project(&controller.project_id),
    )
}
pub fn visible(s: &ProjectState, r: &ConfigurationRecord, project: Option<&str>) -> bool {
    if project.is_none() {
        return true;
    }
    if r.r#type == "role" {
        let current = r;
        return current.decode::<RoleDefinition>().ok().is_some_and(|role| {
            role.visibility.as_ref().map_or_else(
                || {
                    current
                        .scope
                        .visible_from(&Scope::project(project.unwrap()))
                },
                |v| v.permits(project),
            )
        });
    }
    if !r.scope.visible_from(&Scope::project(project.unwrap())) {
        return false;
    }
    if r.r#type == "agent" {
        if let Some(key) = reference_value(&r.refs, "role_ref").as_str()
            && !role_record(s, key).is_ok_and(|r| visible(s, r, project))
        {
            return false;
        }
        if let Some(key) = reference_value(&r.refs, "capability_ref").as_str()
            && !s.configuration(key).is_ok_and(|r| visible(s, r, project))
        {
            return false;
        }
    }
    true
}
pub(crate) fn normalize_agent(s: &ProjectState, refs: &References, scope: &Scope) -> Result<()> {
    reference(s, &reference_id(refs, "role_ref")?, "role", scope)?;
    reference(
        s,
        &reference_id(refs, "capability_ref")?,
        "capability",
        scope,
    )?;
    Ok(())
}
pub(crate) fn validate_capability(
    s: &ProjectState,
    refs: &References,
    scope: &Scope,
) -> Result<()> {
    let skills = reference_list(refs, "skills")?;
    let tools = reference_list(refs, "tools")?;
    let model_ref = reference_id(refs, "model_ref")?;
    let harness_ref = reference_id(refs, "harness_ref")?;
    if refs.contains_key("role_refs") {
        for role in reference_list(refs, "role_refs")? {
            reference(s, &role, "role", scope)?;
        }
    }
    if refs.contains_key("spec_refs") {
        for spec in reference_list(refs, "spec_refs")? {
            reference(s, &spec, "spec", scope)?
                .decode::<ConfiguredSpecification>()?
                .validate()?;
        }
    }
    for skill in &skills {
        if let Some(r) = s
            .governance
            .iter()
            .find(|r| r.r#type == "skill_package" && r.definition_id == *skill)
        {
            let package: SkillPackage = r.decode()?;
            for dependency in &package.requires_tools {
                require(
                    tools.iter().any(|id| {
                        id == dependency
                            || s.configuration(id)
                                .is_ok_and(|r| r.definition_id == *dependency)
                    }),
                    format!("Skill 缺少工具依赖: {dependency}"),
                )?;
            }
        }
    }
    let model: ModelDefinition = reference(s, &model_ref, "model", scope)?.decode()?;
    let harness_record = reference(s, &harness_ref, "harness", scope)?;
    let harness: HarnessDefinition = harness_record.decode()?;
    require(
        !model.model.trim().is_empty() && !model.provider.trim().is_empty(),
        "Model 后端与标识不能为空",
    )?;

    s.resolve_model_connection(&model, harness_record)?;

    for tool in &tools {
        let record = reference(s, tool, "tool", scope)?;
        if record.data["integration_ref"].is_string() {
            let t: ExternalTool = record.decode()?;
            t.validate()?;
            reference(s, &t.integration_ref, "integration", scope)?;
            require(
                driver_supports(&harness.provider, "external-tools"),
                "此 Harness 尚不支持外部工具",
            )?;
            continue;
        }
        let t: ToolDefinition = record.decode()?;
        if t.implementation == "platform" {
            require(
                driver_supports(&harness.provider, "platform-tools"),
                "此 Harness 尚不支持平台工具桥",
            )?;
            require(
                crate::handler_registry::handler_known(t.handler_id()),
                "平台工具处理器不可用",
            )?;
            require(
                !crate::definition_categories(&t).contains(&ToolCategory::Internal),
                "内部工具只由内核或扩展调用，不能提供给 Agent",
            )?;
            continue;
        }
        if t.implementation == "domain" {
            // It reaches the provider through the same bridge a platform tool does.
            require(
                driver_supports(&harness.provider, "platform-tools"),
                "此 Harness 尚不支持平台工具桥",
            )?;
            require(
                t.handler.as_deref().is_some_and(|h| !h.trim().is_empty()),
                "领域工具缺少处理器",
            )?;
            continue;
        }
        require(
            t.implementation == "harness.native",
            "Tool 尚无可执行处理器",
        )?;
        require(
            t.harness_provider
                .as_ref()
                .is_none_or(|p| p == &harness.provider),
            "原生工具组不适用于所选 Harness",
        )?;
        require(
            t.capabilities
                .iter()
                .all(|c| harness.capabilities.contains(c)),
            "Harness 不支持 Tool 所需能力",
        )?;
    }
    for skill in &skills {
        require(
            s.definitions
                .iter()
                .any(|d| &d.id == skill && d.family == "skill")
                || s.governance
                    .iter()
                    .any(|r| &r.id == skill && r.r#type == "skill" && r.scope.visible_from(scope)),
            "Skill 修订不存在",
        )?;
    }
    Ok(())
}
pub(crate) fn references(s: &ProjectState, source: &ConfigurationRecord) -> Vec<Value> {
    reference_users(s, source, false)
}
pub(crate) fn integration_reference_users(
    s: &ProjectState,
    source: &ConfigurationRecord,
) -> Vec<Value> {
    reference_users(s, source, true)
}
fn reference_users(s: &ProjectState, source: &ConfigurationRecord, recursive: bool) -> Vec<Value> {
    let targets: std::collections::BTreeSet<_> = s
        .governance
        .iter()
        .filter(|r| r.r#type == source.r#type && r.definition_id == source.definition_id)
        .map(|r| r.id.clone())
        .collect();
    fn uses(
        s: &ProjectState,
        r: &ConfigurationRecord,
        targets: &std::collections::BTreeSet<String>,
        recursive: bool,
        seen: &mut std::collections::BTreeSet<String>,
    ) -> bool {
        let Ok(edges) = configuration_edges(r) else {
            return false;
        };
        edges.iter().any(|edge| {
            resolve_configuration_edge(s, edge).is_ok_and(|target| targets.contains(&target.id))
                || (recursive
                    && seen.insert(edge.to.clone())
                    && s.configuration(&edge.to)
                        .is_ok_and(|target| uses(s, target, targets, true, seen)))
        })
    }
    s.governance
        .iter()
        .filter(|r| {
            r.id != source.id
                && !retired(s, r)
                && !(s.governance.iter().any(|n| {
                    n.r#type == r.r#type
                        && n.definition_id == r.definition_id
                        && n.version > r.version
                }))
        })
        .filter(|r| uses(s, r, &targets, recursive, &mut Default::default()))
        .map(|r| json!({"id":r.id,"name":r.name,"type":r.r#type,"scope":r.scope}))
        .collect()
}
pub(crate) fn ensure_unreferenced(s: &ProjectState, source: &ConfigurationRecord) -> Result<()> {
    let refs = references(s, source);
    require(
        refs.is_empty(),
        format!(
            "请先替换在用引用: {}",
            refs.iter()
                .filter_map(|r| r["name"].as_str())
                .collect::<Vec<_>>()
                .join("、")
        ),
    )
}
impl Engine {
    pub(crate) fn configuration_query(&self, method: &str, p: &Value) -> Option<Result<Value>> {
        if !["query.configuration_references", "query.capabilities"].contains(&method) {
            return None;
        }
        Some((|| {
            let catalog = self.store.configuration_snapshot()?;
            let s = catalog.state.as_ref();
            if method == "query.configuration_references" {
                return Ok(json!({"references":references(s,s.configuration(&text(p,"id")?)?)}));
            }
            let rows: Vec<_> = s
                .governance
                .iter()
                .filter(|r| {
                    r.r#type == "capability"
                        && (p["include_archived"] == true || !catalog.is_archived(r))
                        && !retired(s, r)
                        && visible(s, r, p["project_id"].as_str())
                })
                .filter(|r| {
                    !s.governance.iter().any(|n| {
                        n.r#type == r.r#type
                            && n.definition_id == r.definition_id
                            && n.version > r.version
                            && (p["include_archived"] == true || template_record_current(s, n))
                    })
                })
                .collect();
            Ok(json!({"records":rows,"total":rows.len()}))
        })())
    }
}

pub fn project_configuration_references(
    s: &ProjectState,
    source: &ConfigurationRecord,
) -> Vec<Value> {
    reference_users(s, source, true)
        .into_iter()
        .filter(|r| {
            [
                "project_configuration",
                "work_configuration",
                "integration_project_configuration",
            ]
            .contains(&r["type"].as_str().unwrap_or(""))
                || (source.r#type == "workflow"
                    && r["scope"]
                        .as_str()
                        .is_some_and(|scope| scope.starts_with("project:")))
        })
        .collect()
}

pub fn retired(s: &ProjectState, r: &ConfigurationRecord) -> bool {
    r.is_deleted_workflow_draft()
        || s.governance.iter().any(|t| {
            (t.r#type == "agent_instance_retirement" && t.definition_id == r.definition_id)
                || (t.r#type == "role_retirement" && t.definition_id == r.definition_id)
                || (t.r#type == "configuration_retirement"
                    && s.configuration(&t.definition_id).is_ok_and(|source| {
                        source.r#type == r.r#type && source.definition_id == r.definition_id
                    }))
        })
}

/// Model provider sources are pure facts; only the public id must be unique.
pub(crate) fn validate_model_provider(
    s: &ProjectState,
    data: &Value,
    exclude: Option<&str>,
) -> Result<()> {
    validate_source_data("model_provider", &References::new(), data)?;
    let provider: ProviderFacts = serde_json::from_value(data.clone())
        .map_err(|e| err("invalid_configuration", e.to_string()))?;
    require(
        !s.governance.iter().any(|r| {
            r.r#type == "model_provider"
                && Some(r.definition_id.as_str()) != exclude
                && r.data["id"] == json!(provider.id)
        }),
        "服务商标识已被其他源使用",
    )?;
    Ok(())
}

/// Catalog sources must only reference published model providers.
pub(crate) fn validate_model_catalog(s: &ProjectState, data: &Value, scope: &Scope) -> Result<()> {
    validate_source_data("model_catalog", &References::new(), data)?;
    let catalog: ModelCatalogDefinition = serde_json::from_value(data.clone())
        .map_err(|e| err("invalid_configuration", e.to_string()))?;
    for provider in &catalog.providers {
        reference(s, &provider.provider_ref, "model_provider", scope)?;
    }
    Ok(())
}

/// Harness sources declare their model providers and the catalog verified for their build.
pub(crate) fn validate_harness(
    s: &ProjectState,
    refs: &References,
    data: &Value,
    scope: &Scope,
) -> Result<()> {
    let h: HarnessDefinition = serde_json::from_value(data.clone())
        .map_err(|e| err("invalid_configuration", e.to_string()))?;
    require(
        h.recipe_digest.as_ref().is_none_or(|digest| {
            known_harness_provider(&h.provider)
                && digest.len() == 64
                && digest.bytes().all(|b| b.is_ascii_hexdigit())
        }),
        "无效的固定 Harness 配方",
    )?;
    require(
        known_harness_provider(&h.provider) && !h.runtime_version.is_empty(),
        "无效 Harness 或运行版本",
    )?;
    validate_source_data("harness", refs, data)?;
    require(
        h.capabilities
            .iter()
            .all(|c| driver_supports(&h.provider, c)),
        "Harness 声明了实际驱动没有的能力",
    )?;
    require(h.installation.is_some(), "Harness 必须声明安装输入")?;
    let mut provider_ids = std::collections::BTreeSet::new();
    for provider_ref in &reference_list(refs, "model_providers")? {
        let provider: ProviderFacts =
            reference(s, provider_ref, "model_provider", scope)?.decode()?;
        require(
            provider.harness == h.provider,
            "Harness 引用了不属于它的 Model 服务商",
        )?;
        require(
            provider_ids.insert(provider.id.clone()),
            "Harness 服务商引用重复",
        )?;
    }
    if let Some(catalog_ref) = reference_value(refs, "model_catalog_ref").as_str() {
        let catalog: ModelCatalogDefinition =
            reference(s, catalog_ref, "model_catalog", scope)?.decode()?;
        catalog.validate()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_domain_manager_requires_the_declared_and_visible_role() {
        let mut state = ProjectState::default();
        for (identity, scope) in [
            ("domain-manager", Scope::project("pilot")),
            ("other-manager", Scope::global()),
        ] {
            state.governance.push(crate::governance::record(
                "role",
                identity.into(),
                scope,
                identity.into(),
                1,
                None,
                json!({"instructions":"Coordinate the pilot."}),
                true,
            ));
        }

        let manager = "domain-manager:1";
        let declaration = Some(("pilot", manager));
        assert_eq!(
            team_manager_role_with_domain(&state, manager, declaration)
                .unwrap()
                .id,
            manager
        );
        assert!(team_manager_role_with_domain(&state, "other-manager:1", declaration).is_err());
        assert!(team_manager_role_with_domain(&state, manager, Some(("other", manager))).is_err());
    }
}
