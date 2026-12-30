//! Standard publication and consumer selections. No independent quality policy lives here.
use crate::governance::{record, record_with_refs, reference};
use crate::*;
use std::collections::BTreeMap;

pub(crate) fn source_scope(scope: &Scope) -> Scope {
    scope
        .project_id()
        .map(Scope::project)
        .unwrap_or(Scope::global())
}

pub(crate) fn standard_archived(state: &ProjectState, reference: &str) -> bool {
    state
        .governance
        .iter()
        .rev()
        .find(|r| r.r#type == "standard_archive" && r.definition_id == reference)
        .map(|r| r.data["archived"] == true)
        .unwrap_or_else(|| {
            state
                .configuration(reference)
                .is_ok_and(|r| !template_record_current(state, r))
        })
}

pub(crate) fn capture_standard(
    state: &mut ProjectState,
    mut roots: Vec<Id>,
    scope: &Scope,
    name: &str,
) -> Result<ConfigurationRecord> {
    roots.sort();
    roots.dedup();
    let scope = source_scope(scope);
    let definition = ConfiguredStandard { schema_version: 4 };
    resolve_standard_sources(state, &roots, &scope)?;
    if let Some(existing) = state.governance.iter().find(|r| {
        r.r#type == "standard"
            && r.scope.visible_from(&scope)
            && *reference_value(&r.refs, "root_workflow_refs") == json!(roots)
            && r.data == json!(definition)
            && !standard_archived(state, &r.id)
    }) {
        return Ok(existing.clone());
    }
    let identity = format!(
        "standard.{}",
        configuration_hash(&json!({"scope":scope,"roots":roots}))
    );
    let version = state
        .governance
        .iter()
        .filter(|r| r.r#type == "standard" && r.definition_id == identity)
        .map(|r| r.version)
        .max()
        .unwrap_or(0)
        + 1;
    let row = record_with_refs(
        "standard",
        identity,
        scope,
        name.into(),
        version,
        None,
        {
            let mut refs = References::from([("root_workflow_refs".to_string(), json!(roots))]);
            if roots.len() == 1 {
                refs.insert("default_workflow_ref".into(), json!(roots[0]));
            }
            refs
        },
        json!(definition),
        true,
    );
    state.governance.push(row.clone());
    Ok(row)
}

pub(crate) fn work_configuration<'a>(
    state: &'a ProjectState,
    owner: &str,
) -> Option<&'a ConfigurationRecord> {
    state
        .governance
        .iter()
        .filter(|r| {
            r.r#type == "work_configuration"
                && r.definition_id == owner
                && r.data["execution_only"] != true
        })
        .max_by_key(|r| r.version)
}

impl Engine {
    pub(crate) fn select_work_update(
        &self,
        state: &mut ProjectState,
        work: &WorkReference,
        scope: &Scope,
        payload: &Value,
    ) -> Result<ConfigurationRecord> {
        let project = scope
            .project_id()
            .ok_or_else(|| err("project_required", "工作配置需要明确项目"))?;
        let inherited = current_work_configuration(state, work.id(), project).cloned();
        let mut resolved;
        let payload = if inherited.is_none() && payload.get("orchestration").is_none() {
            resolved = payload.clone();
            resolved["orchestration"] = self.release_orchestration(Some(project))?;
            &resolved
        } else {
            payload
        };
        select_work_configuration_for(state, work, scope, payload, inherited.as_ref())
    }
}

/// Pure configuration selection for an explicitly observed work owner. Runtime
/// existence, owner revisions and the no-workflow predicate are caller guards.
pub(crate) fn select_work_configuration_for(
    state: &mut ProjectState,
    work: &WorkReference,
    scope: &Scope,
    payload: &Value,
    inherited: Option<&ConfigurationRecord>,
) -> Result<ConfigurationRecord> {
    select_work_configuration_for_run(state, work, scope, payload, inherited, None, None)
}

pub(crate) fn role_runtime_bindings(value: &Value) -> Result<BTreeMap<Id, AgentRuntimeBinding>> {
    serde_json::from_value::<Option<_>>(value.clone())
        .map(Option::unwrap_or_default)
        .map_err(|e| err("invalid_params", format!("role_runtime_bindings 无效：{e}")))
}

/// `replaced` is the selected workflow whose place a planned one takes. It comes from the
/// stored planning request, never from the caller: services are granted by it.
pub(crate) fn select_work_configuration_for_run(
    state: &mut ProjectState,
    work: &WorkReference,
    scope: &Scope,
    payload: &Value,
    inherited: Option<&ConfigurationRecord>,
    execution_only: Option<&str>,
    replaced: Option<&str>,
) -> Result<ConfigurationRecord> {
    let owner = work.id();
    let data = inherited.map(|r| &r.data).unwrap_or(&Value::Null);
    let workflow = if let Some(workflow) = payload["workflow_ref"].as_str() {
        workflow.to_owned()
    } else if let Some(standard) = payload["standard_ref"].as_str() {
        standard_default_workflow(state, standard, scope)?
    } else {
        data["workflow_ref"]
            .as_str()
            .ok_or_else(|| err("work_configuration_required", "工作尚未选择入口 Workflow"))?
            .to_owned()
    };
    let standard = payload["standard_ref"]
        .as_str()
        .or_else(|| {
            (payload["workflow_ref"]
                .as_str()
                .is_none_or(|r| Some(r) == data["workflow_ref"].as_str()))
            .then(|| data["standard_ref"].as_str())
            .flatten()
        })
        .map(str::to_owned);
    let configured = work_selection_state(state, data, scope)?;
    reference(&configured, &workflow, "workflow", scope)?;
    let provenance = data["standard_provenance"].as_object().filter(|value| {
        value.get("base_standard_ref").and_then(Value::as_str) == standard.as_deref()
    });
    let base_workflow = data["standard_provenance"]["source_rewrites"]
        .as_object()
        .and_then(|rewrites| {
            rewrites
                .iter()
                .find(|(_, effective)| *effective == &workflow)
        })
        .map(|(base, _)| base.as_str())
        .or(replaced)
        .unwrap_or(&workflow);
    if let Some(standard) = &standard {
        let entry = if provenance.is_some() {
            base_workflow
        } else {
            &workflow
        };
        standard_entry(&configured, standard, entry, scope)?;
    }
    let bindings = payload
        .get("role_agent_bindings")
        .unwrap_or(&data["role_agent_bindings"])
        .clone();
    let bindings = if bindings.is_null() {
        json!({})
    } else {
        bindings
    };
    let runtime_bindings = role_runtime_bindings(
        payload
            .get("role_runtime_bindings")
            .unwrap_or(&data["role_runtime_bindings"]),
    )?;
    for (role_ref, binding) in &runtime_bindings {
        crate::configuration::role_record(state, role_ref)?;
        if let Some(harness_ref) = &binding.harness_ref {
            reference(state, harness_ref, "harness", scope)?;
        }
        if let Some(model_ref) = &binding.model_ref {
            reference(state, model_ref, "model", scope)?;
        }
        if let Some(agent_ref) = bindings
            .as_object()
            .and_then(|map| map.get(role_ref))
            .and_then(Value::as_str)
        {
            let composition = state.resolve_agent_with_runtime(agent_ref, Some(binding))?;
            crate::governance::validate_composition(state, &composition, scope)?;
        }
    }
    let context = payload
        .get("harness_permission_ref")
        .unwrap_or(&data["harness_permission_ref"])
        .clone();
    if let Some(id) = context.as_str() {
        let profile = reference(state, id, "permission_profile", scope)?.permission_profile()?;
        require(
            profile.target_kind == PermissionTargetKind::Harness,
            "工作需要 Harness Profile",
        )?;
    }
    let defaults = permission_selection(state)?;
    let sandbox = payload["sandbox_ref"]
        .as_str()
        .or_else(|| data["sandbox_ref"].as_str())
        .unwrap_or(&defaults.sandbox_ref)
        .to_owned();
    reference(state, &sandbox, "sandbox", scope)?;
    let sandbox_profile = payload
        .get("sandbox_permission_ref")
        .unwrap_or(&data["sandbox_permission_ref"])
        .clone();
    if let Some(id) = sandbox_profile.as_str() {
        let profile = reference(state, id, "permission_profile", scope)?.permission_profile()?;
        require(
            profile.target_kind == PermissionTargetKind::Sandbox,
            "工作需要 Sandbox Profile",
        )?;
    }
    let old = execution_only
        .is_none()
        .then(|| work_configuration(state, owner).cloned())
        .flatten();
    let orchestration = payload
        .get("orchestration")
        .or_else(|| data.get("orchestration"))
        .cloned()
        .unwrap_or_else(|| json!(OrchestrationSelection::default()));
    crate::workflow_driving::validate_selection(state, &orchestration, scope)?;
    let mut extension_configurations: BTreeMap<String, Value> = match payload
        .get("extension_configurations")
        .or_else(|| data.get("extension_configurations"))
        .filter(|v| !v.is_null())
    {
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| {
            err(
                "invalid_params",
                format!("extension_configurations 无效：{e}"),
            )
        })?,
        None => BTreeMap::new(),
    };
    let mut selection = json!({"orchestration":orchestration,"schema_version":1,"work":work,"standard_ref":standard,"workflow_ref":workflow,"base_workflow_ref":base_workflow,"standard_provenance":provenance,"role_agent_bindings":bindings,"harness_permission_ref":context,"sandbox_ref":sandbox,"sandbox_permission_ref":sandbox_profile,"source_configuration_ref":inherited.map(|r|json!(r.id)).or_else(||payload.get("source_configuration_ref").cloned())});
    for ext in crate::registered_engine_extensions() {
        for &(slot_key, provider_source) in ext.provided_configuration_slots() {
            let value = extension_configurations
                .get(slot_key)
                .filter(|v| !v.is_null())
                .or_else(|| payload.get(slot_key).filter(|v| !v.is_null()))
                .or_else(|| data.get(slot_key).filter(|v| !v.is_null()))
                .cloned()
                .unwrap_or(Value::Null);
            if !value.is_null() {
                ext.validate_provided_input(provider_source, &value)?;
                extension_configurations.insert(slot_key.to_owned(), value.clone());
            }
            selection[slot_key] = value;
        }
    }
    if !extension_configurations.is_empty() {
        selection["extension_configurations"] = json!(extension_configurations);
    }
    if !runtime_bindings.is_empty() {
        selection["role_runtime_bindings"] = json!(runtime_bindings);
    }
    if let Some(project) = scope
        .project_id()
        .and_then(|id| project_configuration(state, id))
    {
        selection["manager_turn_timeout_minutes"] = json!(
            project.data["manager_turn_timeout_minutes"]
                .as_u64()
                .unwrap_or(crate::workflow_driving::DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES)
        );
    }
    if let Some(old) = &old
        && old.data == selection
    {
        return Ok(old.clone());
    }
    if execution_only.is_some() {
        selection["execution_only"] = json!(true);
    }
    let mut row = record(
        "work_configuration",
        owner.into(),
        scope.clone(),
        "采用的规范".into(),
        old.as_ref().map_or(1, |r| r.version + 1),
        old.map(|r| r.id),
        selection,
        true,
    );
    row.id = match execution_only {
        Some(run) => format!(
            "work-configuration.{}.execution.{}:{}",
            owner, run, row.version
        ),
        None => format!("work-configuration.{}:{}", owner, row.version),
    };
    state.governance.push(row.clone());
    Ok(row)
}

/// Compile against the work's frozen execution selection, not the latest project default.
pub(crate) fn selection_state(state: &ProjectState, selection: &Value) -> ProjectState {
    let mut selected = state.clone();
    if let Ok(sources) =
        serde_json::from_value::<Vec<ConfigurationRecord>>(selection["workflow_sources"].clone())
    {
        for source in sources {
            if selected.configuration(&source.id).is_err() {
                selected.governance.push(source);
            }
        }
    }
    selected.governance.push(record(
        "project_configuration",
        "execution-selection".into(),
        Scope::global(),
        "执行选择".into(),
        u64::MAX,
        None,
        selection.clone(),
        true,
    ));
    selected
}

/// Resolve saved replacements in memory before compiling the work.
pub(crate) fn work_selection_state(
    state: &ProjectState,
    selection: &Value,
    scope: &Scope,
) -> Result<ProjectState> {
    let mut selected = selection_state(state, selection);
    if selection["work"].is_object() {
        let work = permission_selection(&selected)?;
        if permission_selection(state)? != work {
            for (role, agent) in selection["role_agent_bindings"]
                .as_object()
                .into_iter()
                .flatten()
            {
                let runtime: Option<AgentRuntimeBinding> =
                    serde_json::from_value(selection["role_runtime_bindings"][role].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                let composition = state
                    .resolve_agent_with_runtime(agent.as_str().unwrap_or(""), runtime.as_ref())?;
                resolve_scoped_permission_lock(state, &composition.harness_ref, &work)?;
            }
        }
    }
    let provenance = &selection["standard_provenance"];
    if let Some(base) = provenance["base_standard_ref"].as_str()
        && provenance["overrides"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
    {
        let project = scope
            .project_id()
            .ok_or_else(|| err("invalid_scope", "项目覆盖需要明确项目"))?;
        let resolved = crate::project_standards::materialize_project_standard(
            state,
            project,
            base,
            &provenance["overrides"],
        )?;
        for source in resolved.sources {
            if selected.configuration(&source.id).is_err() {
                selected.governance.push(source);
            }
        }
    }
    Ok(selected)
}

impl Engine {
    pub(crate) fn standard_command(
        &self,
        method: &str,
        c: &Command,
        state: &mut ProjectState,
    ) -> Result<Option<Value>> {
        if method == "standard.archive" {
            let source = state
                .configuration(c.target.as_deref().unwrap_or(""))?
                .clone();
            require(
                source.r#type == "standard"
                    && source.scope.project_id() == self.store.project_id().as_deref()
                    && c.expected_revision == Some(source.revision),
                "Standard 类型、维护范围或修订不匹配",
            )?;
            state.governance.push(record(
                "standard_archive",
                source.id.clone(),
                source.scope,
                source.name,
                1,
                None,
                json!({"archived":c.payload["archived"]!=false}),
                true,
            ));
            return Ok(Some(
                json!({"id":source.id,"archived":c.payload["archived"]!=false}),
            ));
        }
        if method == "work.configuration.update" {
            let owner = c
                .target
                .as_deref()
                .ok_or_else(|| err("invalid_params", "缺少工作引用"))?;
            let actual = state
                .projects
                .iter()
                .find(|r| r.id == owner)
                .map(|r| r.revision)
                .or_else(|| {
                    state.projects.iter().find_map(|project| {
                        let key = domain_entity_key(&project.id, owner);
                        state
                            .governance
                            .iter()
                            .find(|r| {
                                r.id == key
                                    && r.r#type == "domain_entity"
                                    && r.data["deleted"] != true
                            })
                            .map(|r| r.revision)
                    })
                });
            require(
                actual.is_some() && c.expected_revision == actual,
                "工作修订冲突",
            )?;
            require(
                !state
                    .governance
                    .iter()
                    .any(|r| r.r#type == "workflow_instance" && r.data["owner_id"] == owner),
                "工作已开始，请通过计划变更切换规范",
            )?;
            let work = work_reference(state, owner)?;
            let scope = work.scope(state)?;
            let row = self.select_work_update(state, &work, &scope, &c.payload)?;
            // Validate runtime compatibility without dispatching anything.
            let selected = work_selection_state(state, &row.data, &row.scope)?;
            let workflow = selected.configuration(row.data["workflow_ref"].as_str().unwrap())?;
            let bindings: BTreeMap<Id, Id> =
                serde_json::from_value(row.data["role_agent_bindings"].clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
            self.compile_configured_workflow(&selected, workflow, &row.scope, Some(&bindings))?;
            return Ok(Some(json!(row)));
        }
        if method != "standard.capture" {
            return Ok(None);
        }
        let p = &c.payload;
        let scope: Scope = serde_json::from_value(p.get("scope").cloned().unwrap_or_else(|| {
            self.store
                .project_id()
                .map(|p| json!(format!("project:{p}")))
                .unwrap_or(json!("global"))
        }))
        .map_err(|e| err("invalid_params", e.to_string()))?;
        require(
            scope.project_id() == self.store.project_id().as_deref(),
            "Standard 源可见范围与当前入口不一致",
        )?;
        let replacement = p["base_standard_ref"]
            .as_str()
            .map(|base| {
                require(
                    c.target.as_deref().is_none_or(|id| id == base),
                    "修订目标必须是基础 Standard",
                )?;
                crate::project_standards::replace_standard_sources(
                    state,
                    base,
                    &scope,
                    p.get("standard_overrides").unwrap_or(&json!([])),
                )
            })
            .transpose()?;
        let mut roots: Vec<Id> = if let Some(result) = &replacement {
            result.roots.clone()
        } else {
            serde_json::from_value(p["root_workflow_refs"].clone())
                .map_err(|e| err("invalid_params", e.to_string()))?
        };
        roots.sort();
        roots.dedup();
        let entry = if let Some(result) = &replacement {
            standard_default_workflow(state, p["base_standard_ref"].as_str().unwrap(), &scope)
                .ok()
                .map(|entry| result.rewrites.get(&entry).cloned().unwrap_or(entry))
        } else {
            p["default_workflow_ref"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| (roots.len() == 1).then(|| roots[0].clone()))
        };
        if let Some(entry) = &entry {
            require(roots.contains(entry), "默认启动入口必须属于所选根 Workflow")?;
        }
        let definition = ConfiguredStandard { schema_version: 4 };
        let _snapshot = resolve_standard_sources(state, &roots, &scope)?;
        let name = text(p, "name")?;
        let row = if let Some(base) = c.target.as_deref() {
            let previous = reference(state, base, "standard", &scope)?.clone();
            require(
                previous.scope == scope && c.expected_revision == Some(previous.revision),
                "Standard 修订冲突",
            )?;
            require(
                !state.governance.iter().any(|r| {
                    r.r#type == "standard"
                        && r.definition_id == previous.definition_id
                        && r.version > previous.version
                }),
                "Standard 已有新修订",
            )?;
            let row = record_with_refs(
                "standard",
                previous.definition_id,
                scope,
                name,
                previous.version + 1,
                Some(previous.id),
                {
                    let mut refs = References::from([(
                        "root_workflow_refs".to_string(),
                        json!(roots.clone()),
                    )]);
                    if let Some(entry) = &entry {
                        refs.insert("default_workflow_ref".into(), json!(entry));
                    }
                    refs
                },
                json!(definition),
                true,
            );
            state.governance.push(row.clone());
            row
        } else if replacement.is_some() {
            let mut refs = References::from([("root_workflow_refs".into(), json!(roots))]);
            if let Some(entry) = &entry {
                refs.insert("default_workflow_ref".into(), json!(entry));
            }
            let row = record_with_refs(
                "standard",
                format!("standard.{}", configuration_hash(&(&scope, &c.command_id))),
                scope.clone(),
                name,
                1,
                None,
                refs,
                json!(definition),
                true,
            );
            state.governance.push(row.clone());
            row
        } else {
            if let Some(entry) = &entry {
                let refs = References::from([
                    ("root_workflow_refs".into(), json!(roots)),
                    ("default_workflow_ref".into(), json!(entry)),
                ]);
                let identity = format!("standard.{}", configuration_hash(&(&scope, &refs)));
                if let Some(row) = state
                    .governance
                    .iter()
                    .find(|r| r.r#type == "standard" && r.definition_id == identity)
                    .cloned()
                {
                    row
                } else {
                    let row = record_with_refs(
                        "standard",
                        identity,
                        scope.clone(),
                        name.clone(),
                        1,
                        None,
                        refs,
                        json!(definition),
                        true,
                    );
                    state.governance.push(row.clone());
                    row
                }
            } else {
                capture_standard(state, roots, &scope, &name)?
            }
        };
        if let Some(mut result) = replacement {
            result.provenance["kind"] = json!("standard_revision");
            state.governance.push(record(
                "standard_derivation",
                row.id.clone(),
                row.scope.clone(),
                "规范快照来源与差异".into(),
                1,
                None,
                result.provenance,
                true,
            ));
        }
        Ok(Some(json!(row)))
    }

    pub(crate) fn standard_query(&self, method: &str, p: &Value) -> Option<Result<Value>> {
        if ![
            "standard.capture.preview",
            "query.standard",
            "query.standard_diff",
            "query.standard_usage",
            "query.work_standard_diff",
            "query.work_configuration",
            "query.standard_catalog",
            "query.project_standard_preview",
        ]
        .contains(&method)
        {
            return None;
        }
        Some((|| {
            let project = self
                .store
                .project_id()
                .or_else(|| p["project_id"].as_str().map(str::to_owned));
            if method == "query.work_configuration" {
                let owner = text(p, "owner_id")?;
                let start = p["view"] == "start";
                let mut view = self.store.work_configuration_view(
                    &owner,
                    project.as_deref(),
                    !start && p["view"] != "selection",
                )?;
                if start && view["configuration"].is_null() {
                    let project = project
                        .as_deref()
                        .ok_or_else(|| err("project_required", "启动配置需要明确项目"))?;
                    let catalog = self.store.configuration_snapshot()?;
                    view["configuration"] =
                        json!(current_work_configuration(&catalog.state, &owner, project));
                }
                return Ok(view);
            }
            let scope = project.map(Scope::project).unwrap_or(Scope::global());
            let limit = p["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize;
            let offset = p["offset"].as_u64().unwrap_or(0) as usize;
            if method == "query.standard_catalog" {
                let catalog = self.store.configuration_snapshot()?;
                let state = catalog.state.as_ref();
                let archived = |r: &ConfigurationRecord| {
                    standard_archived(state, &r.id) || catalog.is_historical_domain_source(r)
                };
                let rows = state
                    .governance
                    .iter()
                    .filter(|r| r.r#type == "standard" && r.scope.visible_from(&scope))
                    .filter(|r| catalog.is_listed(r))
                    .filter(|r| !catalog.is_retired(r))
                    .filter(|r| p["include_archived"] == true || !archived(r))
                    .map(|r| {
                        let mut value = json!(r);
                        value["archived"] = json!(archived(r));
                        value["default_workflow_ref"] =
                            standard_default_workflow(state, &r.id, &scope)
                                .ok()
                                .map_or(Value::Null, |id| json!(id));
                        value["workflow_refs"] = json!(
                            standard_snapshot(state, &r.id, &scope)?
                                .nodes
                                .into_iter()
                                .filter(|n| n.kind == "workflow")
                                .map(|n| n.reference)
                                .collect::<Vec<_>>()
                        );
                        Ok(value)
                    })
                    .collect::<Result<Vec<_>>>()?;
                return Ok(json!({"records":rows}));
            }
            let state = match method {
                "query.work_standard_diff" => self.store.standard_work_snapshot(None)?,
                "query.standard_usage" => {
                    self.store.standard_work_snapshot(Some(&text(p, "id")?))?
                }
                _ => self.store.configuration_snapshot()?.state.as_ref().clone(),
            };
            if method == "query.project_standard_preview" {
                return self.project_standard_preview(state, p);
            }
            if method == "standard.capture.preview" {
                if let Some(base) = p["base_standard_ref"].as_str() {
                    let mut candidate = state.clone();
                    let replacement = crate::project_standards::replace_standard_sources(
                        &mut candidate,
                        base,
                        &scope,
                        p.get("standard_overrides").unwrap_or(&json!([])),
                    )?;
                    let mut result = json!(replacement.snapshot);
                    result["provenance"] = replacement.provenance;
                    result["default_workflow_ref"] =
                        standard_default_workflow(&state, base, &scope)
                            .ok()
                            .map(|entry| replacement.rewrites.get(&entry).cloned().unwrap_or(entry))
                            .map_or(Value::Null, |entry| json!(entry));
                    return Ok(result);
                }
                let roots: Vec<Id> = serde_json::from_value(p["root_workflow_refs"].clone())
                    .map_err(|e| err("invalid_params", e.to_string()))?;
                return Ok(json!(resolve_standard_sources(&state, &roots, &scope)?));
            }
            if method == "query.standard_diff" {
                let mut left = standard_snapshot(&state, &text(p, "before_ref")?, &scope)?;
                let mut right = standard_snapshot(&state, &text(p, "after_ref")?, &scope)?;
                if let Some(entry) = p["before_workflow_ref"].as_str() {
                    left = standard_entry_snapshot(&left, entry)?;
                }
                if let Some(entry) = p["after_workflow_ref"].as_str() {
                    right = standard_entry_snapshot(&right, entry)?;
                }
                return Ok(diff_standard_snapshots(&left, &right));
            }
            if method == "query.work_standard_diff" {
                return compare_work_standards(&state, &state, p);
            }
            let id = text(p, "id")?;
            let snapshot = standard_snapshot(&state, &id, &scope)?;
            if method == "query.standard_usage" {
                let all: Vec<_> = state
                    .governance
                    .iter()
                    .filter(|r| {
                        [
                            "project_configuration",
                            "work_configuration",
                            "workflow_plan_revision",
                        ]
                        .contains(&r.r#type.as_str())
                            && r.data["standard_ref"] == id
                            && scope
                                .project_id()
                                .is_none_or(|project| r.scope.project_id() == Some(project))
                    })
                    .collect();
                return Ok(
                    json!({"records":all.iter().skip(offset).take(limit).collect::<Vec<_>>(),"total":all.len(),"offset":offset}),
                );
            }
            let mut result = json!(snapshot);
            result["total_nodes"] = json!(snapshot.nodes.len());
            result["total_edges"] = json!(snapshot.edges.len());
            result["nodes"] = json!(
                snapshot
                    .nodes
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .collect::<Vec<_>>()
            );
            result["edges"] = json!(
                snapshot
                    .edges
                    .iter()
                    .skip(p["edge_offset"].as_u64().unwrap_or(0) as usize)
                    .take(limit)
                    .collect::<Vec<_>>()
            );
            result["record"] = json!(state.configuration(&id)?);
            result["archived"] = json!(standard_archived(&state, &id));
            result["default_workflow_ref"] = standard_default_workflow(&state, &id, &scope)
                .ok()
                .map_or(Value::Null, |id| json!(id));
            result["provenance"] = state
                .governance
                .iter()
                .find(|r| r.r#type == "standard_derivation" && r.definition_id == id)
                .map_or(Value::Null, |r| r.data.clone());
            Ok(result)
        })())
    }
}

pub(crate) fn current_work_configuration<'a>(
    state: &'a ProjectState,
    owner: &str,
    project: &str,
) -> Option<&'a ConfigurationRecord> {
    work_configuration(state, owner).or_else(|| project_configuration(state, project))
}

pub(crate) fn project_configuration<'a>(
    state: &'a ProjectState,
    project: &str,
) -> Option<&'a ConfigurationRecord> {
    state
        .governance
        .iter()
        .filter(|r| r.r#type == "project_configuration" && r.definition_id == project)
        .max_by_key(|r| r.version)
}

pub(crate) fn work_configuration_view(
    state: &ProjectState,
    owner: &str,
    project: Option<&str>,
    include_history: bool,
) -> Result<Value> {
    let work = work_reference(state, owner)?;
    if let Some(project) = project {
        require(
            work.scope(state)?.project_id() == Some(project),
            "工作跨项目",
        )?;
    }
    let history = if include_history {
        state
            .governance
            .iter()
            .filter(|r| is_work_plan(state, r, owner))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    Ok(json!({"configuration":work_configuration(state, owner),"history":history}))
}

/// A replacement may change internals while preserving the exact external material contract.
pub(crate) fn check_invocation_contract(
    expected: &WorkflowDefinition,
    actual: &WorkflowDefinition,
) -> Result<()> {
    let output = |doc: &WorkflowDefinition| -> Result<BTreeMap<String, PortDefinition>> {
        let keys = doc.steps.iter().map(|s| s.key.as_str()).collect();
        doc.outputs
            .iter()
            .map(|(name, source)| Ok((name.clone(), doc.source(source, &keys)?.clone())))
            .collect()
    };
    if expected.inputs != actual.inputs || output(expected)? != output(actual)? {
        return Err(err(
            "invocation_contract_mismatch",
            "所选工作流程的输入输出合同与父调用不兼容",
        ));
    }
    Ok(())
}

pub(crate) fn is_work_root(state: &ProjectState, row: &ConfigurationRecord) -> bool {
    row.r#type == "workflow_instance"
        && (row.data["parent_execution_id"].is_null()
            || state.governance.iter().any(|invocation| {
                invocation.r#type == "workflow_invocation"
                    && invocation.data["child_instance_id"] == row.id
                    && invocation.data["member_identity"] == row.data["owner_id"]
            }))
}

pub(crate) fn current_work_instance<'a>(
    state: &'a ProjectState,
    owner: &str,
) -> Option<&'a ConfigurationRecord> {
    state
        .governance
        .iter()
        .rev()
        .find(|row| row.data["owner_id"] == owner && is_work_root(state, row))
}

fn is_work_plan(state: &ProjectState, row: &ConfigurationRecord, owner: &str) -> bool {
    row.r#type == "workflow_plan_revision"
        && row.data["owner_id"] == owner
        && row.data["instance_id"]
            .as_str()
            .and_then(|id| state.configuration(id).ok())
            .is_some_and(|instance| is_work_root(state, instance))
}

fn selected_work_record<'a>(
    state: &'a ProjectState,
    owner: &str,
) -> Option<&'a ConfigurationRecord> {
    current_work_instance(state, owner)
        .and_then(|r| {
            state
                .configuration(r.data["active_plan_revision_id"].as_str()?)
                .ok()
        })
        .or_else(|| work_configuration(state, owner))
        .or_else(|| project_configuration(state, owner))
}

/// A read-only view of an actual consumer, independently of its project's current defaults.
pub fn work_standard_selection(
    state: &ProjectState,
    owner: &str,
    historical: Option<&str>,
) -> Result<Value> {
    let work = work_reference(state, owner)?;
    let scope = work.scope(state)?;
    let source = if let Some(reference) = historical {
        let record = state.configuration(reference)?;
        require(
            record.r#type == "workflow_plan_revision" && record.data["owner_id"] == owner,
            "历史计划不属于该工作",
        )?;
        record
    } else {
        selected_work_record(state, owner)
            .ok_or_else(|| err("work_configuration_required", "工作尚未采用规范"))?
    };
    let standard = source.data["standard_ref"].as_str();
    let workflow = text(&source.data, "workflow_ref")?;
    if let Some(standard) = standard {
        let base = source.data["base_workflow_ref"]
            .as_str()
            .or_else(|| source.data["plan"]["base_workflow_ref"].as_str());
        if standard_entry(state, standard, &workflow, &scope).is_err() {
            standard_entry(state, standard, base.unwrap_or(&workflow), &scope)?;
        }
    }
    let is_plan = source.r#type == "workflow_plan_revision";
    let children = if historical.is_some() {
        state
            .governance
            .iter()
            .filter(|r| {
                r.r#type == "workflow_invocation" && r.data["parent_plan_revision_id"] == source.id
            })
            .map(|r| r.data.clone())
            .collect::<Vec<_>>()
    } else if is_plan {
        let parent = source.data["instance_id"]
            .as_str()
            .and_then(|id| state.configuration(id).ok());
        let executions = parent
            .and_then(|r| r.data["steps"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|e| e["id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        state.governance.iter().filter(|r|r.r#type=="workflow_instance" && r.data["parent_execution_id"].as_str().is_some_and(|id|executions.contains(id)))
            .map(|r|json!({"instance_id":r.id,"owner_id":r.data["owner_id"],"standard_ref":r.data["plan"]["standard_ref"],"workflow_ref":r.data["workflow_ref"],"plan_revision_id":r.data["active_plan_revision_id"]})).collect::<Vec<_>>()
    } else {
        vec![]
    };
    let history=state.governance.iter().filter(|r|is_work_plan(state,r,owner))
        .map(|r|json!({"plan_revision_id":r.id,"standard_ref":r.data["standard_ref"],"workflow_ref":r.data["workflow_ref"],"reason":r.data["reason"]})).collect::<Vec<_>>();
    let exceptions = state
        .governance
        .iter()
        .filter(|r| r.r#type == "workflow_waiver" && r.data["plan_revision_id"] == source.id)
        .map(|r| json!({"id":r.id,"data":r.data}))
        .collect::<Vec<_>>();
    Ok(
        json!({"work":work,"project_id":scope.project_id(),"selection_ref":source.id,"basis":if is_plan{"execution"}else{"configured"},"plan_revision_id":if is_plan{Some(&source.id)}else{None},"standard_ref":standard,"workflow_ref":workflow,"children":children,"children_basis":if historical.is_some(){"invocation_initial"}else{"current"},"history":history,"exceptions":exceptions}),
    )
}

pub fn compare_work_standards(
    before: &ProjectState,
    after: &ProjectState,
    params: &Value,
) -> Result<Value> {
    let left = work_standard_selection(
        before,
        &text(params, "before_owner_id")?,
        params["before_plan_revision_id"].as_str(),
    )?;
    let right = work_standard_selection(
        after,
        &text(params, "after_owner_id")?,
        params["after_plan_revision_id"].as_str(),
    )?;
    let resolve = |state: &ProjectState, selection: &Value| -> Result<_> {
        let scope = Scope::project(text(selection, "project_id")?);
        let workflow = text(selection, "workflow_ref")?;
        let record = state.configuration(&text(selection, "selection_ref")?)?;
        let mut selected = work_selection_state(state, &record.data, &scope)?;
        if let Some(plan) = record.data["plan"].as_object() {
            // Reference-only plans resolve their immutable sources from the catalog.
            if let Some(definitions) = plan.get("definitions") {
                let definitions: BTreeMap<Id, ConfigurationRecord> =
                    serde_json::from_value(definitions.clone())
                        .map_err(|e| err("storage", e.to_string()))?;
                for source in definitions.into_values() {
                    if selected.configuration(&source.id).is_err() {
                        selected.governance.push(source);
                    }
                }
            }
            if plan.get("document_override") == Some(&Value::Bool(true)) {
                let source = selected
                    .governance
                    .iter_mut()
                    .find(|r| r.id == workflow)
                    .ok_or_else(|| err("storage", "冻结计划缺少入口 Workflow"))?;
                source.data = plan["document"].clone();
                source.content_hash = content_digest(&source.refs, &source.data);
            }
        }
        let entry = resolve_standard_sources(&selected, &[workflow], &scope)?;
        let snapshot = match selection["standard_ref"].as_str() {
            Some(id) => standard_snapshot(state, id, &scope)?,
            None => entry.clone(),
        };
        Ok((snapshot, entry))
    };
    let (a, entry_a) = resolve(before, &left)?;
    let (b, entry_b) = resolve(after, &right)?;
    let entry_diff = diff_standard_snapshots(&entry_a, &entry_b);
    Ok(
        json!({"before":left,"after":right,"diff":diff_standard_snapshots(&a,&b),"entry_diff":entry_diff,"same_entry":left["workflow_ref"]==right["workflow_ref"]}),
    )
}

pub fn work_standard_choices(state: &ProjectState) -> Vec<Value> {
    state.projects.iter().map(|p|(p.id.as_str(),p.title.as_str()))
        .filter_map(|(owner,title)|{
            let record=selected_work_record(state,owner)?;
            let work=work_reference(state,owner).ok()?;
            let scope=work.scope(state).ok()?;
            Some(json!({"id":owner,"title":title,"work":work,"project_id":scope.project_id(),"standard_ref":record.data["standard_ref"],"workflow_ref":record.data["workflow_ref"]}))
        }).collect()
}
