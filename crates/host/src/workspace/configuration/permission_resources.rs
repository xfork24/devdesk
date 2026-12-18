use super::*;
use devdesk_adapters::permission_profiles::{
    BUILTIN_PRESET_SOURCE, compile_permission_profiles, permission_contract, preflight_profile,
};

impl Workspace {
    pub(super) fn permission_runtime_digest(
        agent: &Definition,
        b: &RuntimeBinding,
    ) -> Result<String> {
        devdesk_adapters::runtime_digest(agent, b)
    }
    pub(super) fn send_permission_conversation(
        &self,
        e: &Engine,
        c: Command,
        origin: RequestOrigin<'_>,
    ) -> Result<Option<Value>> {
        let context = origin.context(e.store.project_id())?;
        let fp = command_fingerprint("conversation.send", &c);
        if let Some(previous) = e.store.replay(&c.command_id, &fp)? {
            return Ok(Some(previous));
        }
        let sid = c
            .target
            .as_deref()
            .ok_or_else(|| err("invalid_params", "需要 Session target"))?;
        let keys = [
            concurrency::ResourceKey::new("session", sid),
            concurrency::ResourceKey::new("governance", permission_switch_id(&c.command_id)),
            concurrency::ResourceKey::new(
                "permission_transition",
                json!([sid, c.payload["client_message_id"]]).to_string(),
            ),
            concurrency::ResourceKey::new("session_input_state", sid),
        ];
        let rows = e.store.read_resources(&keys)?;
        if let Some(transition) = &rows[2].value {
            let next = transition["data"]["effective_session_id"]
                .as_str()
                .ok_or_else(|| err("invalid_configuration", "后继会话缺失"))?;
            return e.replay_successor_input(&c, next, &context).map(Some);
        }
        let catalog = e.store.configuration_snapshot()?;
        let s = catalog.state.as_ref();
        let session: Session = serde_json::from_value(
            e.store.restore_runtime_value(
                rows[0]
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "Session 不存在"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let binding = session
            .runtime_binding
            .as_ref()
            .ok_or_else(|| err("invalid_configuration", "缺少执行绑定"))?;
        if binding
            .permissions
            .as_ref()
            .and_then(|p| p.binding_lock.as_ref())
            .is_none()
        {
            return Err(err("permission_unconfigured", "会话必须使用版本化权限绑定"));
        }
        harness::validate_managed_adapter(binding)?;
        if let Some(value) = &rows[1].value {
            let intent = ConfigurationRecord::from_storage(e.store.restore_runtime_record(value)?)?;
            let next: RuntimeBinding = serde_json::from_value(intent.data["binding"].clone())
                .map_err(|e| err("invalid_configuration", e.to_string()))?;
            return e
                .send_with_permission_binding_at(c, next, catalog.revision, &context)
                .map(Some);
        }
        let a = s.resolve_agent(&session.agent)?;
        let frozen = rows[3]
            .value
            .as_ref()
            .is_some_and(|v| v["configured"] == true);
        let lock = if frozen {
            binding
                .permissions
                .as_ref()
                .and_then(|p| p.binding_lock.clone())
                .ok_or_else(|| err("permission_unconfigured", "步骤会话缺少冻结 Profile"))?
        } else {
            devdesk_core::discussion_permission_lock(s, &a)?
        };
        devdesk_adapters::permission_profiles::verify_permission_installation(
            s,
            &lock,
            &binding.installation,
        )?;
        let integrations = if frozen {
            binding
                .agent_configuration
                .as_ref()
                .and_then(|c| c.integration_lock.clone())
                .ok_or_else(|| err("configuration_required", "步骤会话接入锁缺失"))?
        } else {
            devdesk_core::freeze_discussion_integrations(s, &a, session.project_id.as_deref())?
        };
        let integrations_unchanged = binding
            .agent_configuration
            .as_ref()
            .and_then(|c| c.integration_lock.as_ref())
            .is_some_and(|frozen| frozen == &integrations)
            || (integrations == IntegrationLock::default()
                && binding
                    .agent_configuration
                    .as_ref()
                    .and_then(|c| c.integration_lock.as_ref())
                    .is_none());
        let context_unchanged = binding
            .agent_configuration
            .as_ref()
            .is_none_or(|a| a.context_protocol.as_deref() == Some(AGENT_CONTEXT_PROTOCOL));
        if integrations_unchanged
            && context_unchanged
            && Some(&lock)
                == binding
                    .permissions
                    .as_ref()
                    .and_then(|p| p.binding_lock.as_ref())
        {
            return e
                .execute_in_context("conversation.send", c, &context)
                .map(Some);
        }
        let permissions = compile_permission_profiles(
            s,
            &lock,
            Some(ExecutionScope {
                work_type: binding.work_type,
                writable_paths: binding.writable_paths.clone(),
                read_only_paths: binding.read_only_paths.clone(),
            }),
        )?;
        let mut next = binding.clone();
        next.writable_paths = permissions.scope.writable_paths.clone();
        next.read_only_paths = permissions.scope.read_only_paths.clone();
        next.tool_policy = if next.writable_paths.is_empty() {
            ToolPolicy::ReadOnly
        } else if next.writable_paths == ["."] {
            ToolPolicy::WorkspaceWrite
        } else {
            ToolPolicy::ScopedWrite
        };
        next.permissions = Some(permissions);
        if let Some(config) = &mut next.agent_configuration {
            config.integration_lock = Some(integrations);
            config.context_protocol = Some(AGENT_CONTEXT_PROTOCOL.into());
        }
        next.configuration_digest = Self::permission_runtime_digest(
            s.definitions
                .iter()
                .find(|d| d.id == session.agent)
                .ok_or_else(|| err("not_found", "冻结 Agent 定义不存在"))?,
            &next,
        )?;
        e.send_with_permission_binding_at(c, next, catalog.revision, &context)
            .map(Some)
    }

    pub(super) fn permission_session_status(&self, e: &Engine, sid: &str) -> Result<Value> {
        let keys = [
            concurrency::ResourceKey::new("session", sid),
            concurrency::ResourceKey::new("permission_transition", json!([sid, null]).to_string()),
            concurrency::ResourceKey::new("session_input_state", sid),
        ];
        let rows = e.store.read_resources(&keys)?;
        let catalog = e.store.configuration_snapshot()?;
        let s = catalog.state.as_ref();
        let session: Session = serde_json::from_value(
            e.store.restore_runtime_value(
                rows[0]
                    .value
                    .as_ref()
                    .ok_or_else(|| err("not_found", "Session 不存在"))?,
            )?,
        )
        .map_err(|e| err("storage", e.to_string()))?;
        let pending = rows[1]
            .value
            .as_ref()
            .map(|v| {
                e.store
                    .restore_runtime_record(v)
                    .and_then(ConfigurationRecord::from_storage)
            })
            .transpose()?;
        let pending = pending.as_ref();
        let frozen = session
            .runtime_binding
            .as_ref()
            .and_then(|b| b.permissions.as_ref())
            .and_then(|p| p.binding_lock.as_ref());
        let requires_successor = session.runtime_binding.as_ref().is_some_and(|binding| {
            frozen.is_none() || harness::validate_managed_adapter(binding).is_err()
        });
        let desired = s
            .configuration(&session.agent)
            .ok()
            .and_then(|r| s.resolve_agent(&r.id).ok())
            .map(|a| devdesk_core::discussion_permission_lock(s, &a));
        let active = rows[2].value.as_ref().is_some_and(|v| v["active"] == true);
        let status = if pending.is_some_and(|r| r.data["status"] == "needs_reconciliation") {
            "needs_reconciliation"
        } else {
            match &desired {
                None => "unconfigured",
                Some(Err(_)) => "unconfigured",
                Some(Ok(v)) if frozen == Some(v) => "adopted",
                Some(Ok(_)) if active => "pending",
                _ => "ready_to_switch",
            }
        };
        Ok(
            json!({"status":status,"requires_successor":requires_successor,"frozen":frozen,"desired":desired.as_ref().and_then(|r|r.as_ref().ok()),"reason":pending.and_then(|r|r.data["reason"].as_str()).or_else(||desired.as_ref().and_then(|r|r.as_ref().err()).map(|e|e.message.as_str())),"pending_command":pending.map(|r|&r.data["command"])}),
        )
    }

    pub(super) fn permission_resource_api_at(
        &self,
        method: &str,
        params: &Value,
        catalog: Option<Arc<ConfigurationCatalogSnapshot>>,
        shared: Option<&ProjectState>,
        origin: RequestOrigin<'_>,
    ) -> Option<Result<Value>> {
        if ![
            "query.permission_resources",
            "permission.profile.create",
            "permission.profile.revise",
            "permission.profile.import",
            "permission.profile.export",
            "permission.profile.reload",
            "permission.source.select",
            "permission.source.browse",
            "permission.bindings.apply",
            "permission.binding.preflight",
        ]
        .contains(&method)
        {
            return None;
        }
        Some((|| {
            let local = if catalog.is_some() {
                None
            } else if let Some(pid) = params["project_id"].as_str() {
                let e = self.project_engine(Some(pid))?;
                if !method.starts_with("query.")
                    && !matches!(
                        method,
                        "permission.profile.export" | "permission.binding.preflight"
                    )
                {
                    self.sync_configuration(&e)?;
                }
                Some(e)
            } else {
                None
            };
            let s = if let Some(catalog) = &catalog {
                catalog.state.as_ref().clone()
            } else if let Some(e) = &local {
                e.store.configuration_snapshot()?.state.as_ref().clone()
            } else {
                self.global.configuration_snapshot()?.state.as_ref().clone()
            };
            match method {
                "query.permission_resources" => {
                    let scope = params["project_id"]
                        .as_str()
                        .map_or_else(Scope::global, Scope::project);
                    let exact = |key: &str, kinds: &[&str]| -> Result<Option<Id>> {
                        let Some(value) = params.get(key).filter(|v| !v.is_null()) else {
                            return Ok(None);
                        };
                        let reference = value
                            .as_str()
                            .ok_or_else(|| err("invalid_params", "权限资源引用必须是字符串"))?;
                        let record = s.configuration(reference)?;
                        require(
                            record.immutable && kinds.contains(&record.r#type.as_str()),
                            "权限资源引用类型无效",
                        )?;
                        require(
                            record.scope.visible_from(&scope),
                            "权限资源修订不属于当前作用域",
                        )?;
                        Ok(Some(record.id.clone()))
                    };
                    let target_ref = exact("target_ref", &["harness", "sandbox"])?;
                    let profile_ref = exact("profile_ref", &["permission_profile"])?;
                    // Exact target readers retain the profiles needed to explain old bindings.
                    let mut historical_profiles: Vec<Id> = s
                        .governance
                        .iter()
                        .filter(|r| {
                            r.r#type == "permission_binding"
                                && Some(r.data["target"]["revision_id"].as_str().unwrap_or(""))
                                    == target_ref.as_deref()
                        })
                        .filter_map(|r| r.data["permission_revision_id"].as_str())
                        .filter_map(|id| s.configuration(id).ok().map(|p| p.definition_id.clone()))
                        .collect();
                    if let Some(profile_ref) = &profile_ref {
                        historical_profiles
                            .push(s.configuration(profile_ref)?.definition_id.clone());
                    }
                    let current = |r: &ConfigurationRecord| {
                        template_record_current(&s, r)
                            && catalog
                                .as_ref()
                                .is_none_or(|view| !view.is_historical_domain_source(r))
                    };
                    let profile_visible = |r: &ConfigurationRecord| {
                        r.scope.visible_from(&scope)
                            && (current(r) || historical_profiles.contains(&r.definition_id))
                    };
                    let installations = self.global.runtime_installations()?;
                    let targets:Vec<_>=s.governance.iter().filter(|r|["harness","sandbox"].contains(&r.r#type.as_str()) && r.immutable && r.scope.visible_from(&scope) && (current(r) || target_ref.as_deref() == Some(r.id.as_str())))
                        .filter_map(|r| {
                            let kind=if r.r#type=="harness" {PermissionTargetKind::Harness}else{PermissionTargetKind::Sandbox};
                            let resolved=permission_target(&s,kind,&r.id);
                            let target=match &resolved {
                                Ok(target)=>target.clone(),
                                Err(_) if target_ref.as_deref()==Some(r.id.as_str())=>PermissionTargetRef {kind,revision_id:r.id.clone(),content_hash:r.content_hash.clone()},
                                Err(_)=>return None,
                            };
                            let contract=resolved.and_then(|target| permission_contract(&s,&target));
                            let active=active_permission_binding(&s,&target);
                            let recipe_digest = if r.r#type == "harness" { devdesk_adapters::harness_execution_recipe(&s,r).ok().map(|recipe|recipe.recipe_digest()) } else { None };
                            let registered: Vec<_> = installations.iter().filter(|installation| {
                                r.r#type == "harness"
                                    && json!(installation.key.provider) == r.data["provider"]
                                    && recipe_digest.as_deref().is_some_and(|digest| {
                                        devdesk_adapters::permissions::installation_recipe(installation) == digest
                                    })
                            }).collect();
                            let materializations:Vec<_>=s.governance.iter().filter(|m|m.r#type=="harness_materialization" && m.definition_id==r.id).map(|m|&m.data).collect();
                            let allowed_permission_ids: Vec<_> = s.governance.iter().filter(|p|p.r#type=="permission_profile" && profile_visible(p))
                                .filter_map(|p|p.permission_profile().ok().filter(|profile|preflight_profile(&s,&target,profile).is_ok()).map(|profile|profile.id)).collect();
                            Some(json!({"target":target,"name":r.name,"version":r.version,"provider":r.data["provider"],"runtime_version":r.data["runtime_version"],
                                "platforms":if r.r#type=="sandbox" {r.data["platforms"].clone()}else{json!(["linux/aarch64","linux/x86_64"])},"recipe_digest":recipe_digest,"registered_installations":registered,"materializations":materializations,
                                "supported":contract.is_ok(),"enforcement_contract":contract.as_ref().ok(),"unsupported_reason":contract.as_ref().err().map(|e|&e.message),
                                "allowed_permission_ids":allowed_permission_ids,"active":active.map(|a|json!({"revision":a.version,"binding_revision_id":a.data["binding_revision_id"]}))}))
                        }).collect();
                    let records = |kind: &str| {
                        s.governance
                            .iter()
                            .filter(|r| {
                                r.r#type == kind
                                    && r.scope.visible_from(&scope)
                                    && (kind != "permission_profile" || profile_visible(r))
                            })
                            .collect::<Vec<_>>()
                    };
                    Ok(
                        json!({"profiles":records("permission_profile").iter().map(|r|r.permission_profile()).collect::<Result<Vec<_>>>()?,
                        "bindings":records("permission_binding"),"origins":records("permission_origin").into_iter().chain(records("permission_file_origin")).collect::<Vec<_>>(),"targets":targets,
                        "source":shared.map_or_else(||self.global.permission_preset_source(),|shared|self.global.permission_preset_source_at(shared))?,"default_sandbox_ref":current_template_defaults(&s).map(|d| d["sandbox_ref"].clone())}),
                    )
                }
                "permission.profile.export" => permission_profile_export(
                    &s,
                    params["id"]
                        .as_str()
                        .ok_or_else(|| err("invalid_params", "需要 profile id"))?,
                ),
                "permission.profile.reload" => {
                    let c: Command = serde_json::from_value(params.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                    self.global.reload_permission_presets(&c)
                }
                "permission.source.select" => {
                    let c: Command = serde_json::from_value(params.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                    self.global.select_permission_preset_source(&c)
                }
                "permission.source.browse" => {
                    let path = match params.get("path") {
                        None => PathBuf::from(self.global.root()),
                        Some(Value::String(path)) if path == BUILTIN_PRESET_SOURCE => {
                            PathBuf::from(self.global.root())
                        }
                        Some(Value::String(path)) => PathBuf::from(path),
                        _ => return Err(err("invalid_params", "目录路径必须是字符串")),
                    };
                    if !path.is_absolute() {
                        return Err(err("invalid_params", "需要绝对目录"));
                    }
                    let path = std::fs::canonicalize(path)
                        .map_err(|e| err("invalid_params", format!("无法打开文件夹：{e}")))?;
                    let mut directories = Vec::new();
                    for entry in std::fs::read_dir(&path)
                        .map_err(|e| err("invalid_params", format!("无法读取文件夹：{e}")))?
                    {
                        let entry = entry.map_err(|e| err("invalid_params", e.to_string()))?;
                        if entry.file_type().is_ok_and(|kind| kind.is_dir())
                            && let Some(name) = entry.file_name().to_str()
                        {
                            directories.push(json!({"name":name,"path":entry.path()}));
                        }
                    }
                    directories.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                    let mut locations = vec![
                        json!({"name":"数据目录","path":self.global.root()}),
                        json!({"name":"根目录","path":Path::new(&path).ancestors().last()}),
                    ];
                    if let Some(home) = std::env::var_os("HOME") {
                        locations.insert(0, json!({"name":"主目录","path":PathBuf::from(home)}));
                    }
                    Ok(
                        json!({"path":path,"parent":path.parent(),"directories":directories,"locations":locations}),
                    )
                }
                "permission.binding.preflight" => {
                    if params.get("selection").is_some() {
                        let selection: ExecutionPermissionSelection =
                            serde_json::from_value(params["selection"].clone())
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                        let lock = resolve_permission_lock(
                            &s,
                            params["harness_ref"]
                                .as_str()
                                .ok_or_else(|| err("invalid_params", "需要 Harness 修订"))?,
                            &selection,
                        )?;
                        let scope: Option<ExecutionScope> = params
                            .get("scope")
                            .map(|v| {
                                serde_json::from_value(v.clone())
                                    .map_err(|e| err("invalid_params", e.to_string()))
                            })
                            .transpose()?;
                        let resolved = compile_permission_profiles(&s, &lock, scope)?;
                        Ok(
                            json!({"resolved":resolved,"configuration_digest":configuration_digest(&json!(resolved))?,"scope_checked":true,"execution_scope_required":false,"side_effects":false}),
                        )
                    } else {
                        let target: PermissionTargetRef =
                            serde_json::from_value(params["target"].clone())
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                        let p = s.configuration(
                            params["permission_revision_id"]
                                .as_str()
                                .ok_or_else(|| err("invalid_params", "需要权限修订"))?,
                        )?;
                        preflight_profile(&s, &target, &p.permission_profile()?)
                    }
                }
                "permission.bindings.apply" => {
                    let mut c: Command = serde_json::from_value(params.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                    let fp = command_fingerprint(method, &c);
                    let first_target = c.payload["bindings"]
                        .as_array()
                        .and_then(|v| v.first())
                        .and_then(|v| v["target"]["revision_id"].as_str())
                        .ok_or_else(|| err("invalid_params", "需要非空 bindings"))?;
                    let original_scope = &s.configuration(first_target)?.scope;
                    let replay_store: &dyn ProjectStore = if original_scope.is_global() {
                        self.global.as_ref()
                    } else {
                        local
                            .as_ref()
                            .filter(|e| {
                                e.store.project_id().as_deref() == original_scope.project_id()
                            })
                            .ok_or_else(|| err("invalid_scope", "需要所属项目"))?
                            .store
                            .as_ref()
                    };
                    if let Some(previous) = replay_store.replay(&c.command_id, &fp)? {
                        return Ok(previous);
                    }
                    let bindings = c.payload["bindings"]
                        .as_array_mut()
                        .ok_or_else(|| err("invalid_params", "需要 bindings"))?;
                    let mut binding_scope = None;
                    for b in bindings {
                        let target: PermissionTargetRef =
                            serde_json::from_value(b["target"].clone())
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                        let profile: PermissionProfile = s
                            .configuration(
                                b["permission_revision_id"]
                                    .as_str()
                                    .ok_or_else(|| err("invalid_params", "需要权限修订"))?,
                            )?
                            .permission_profile()?;
                        preflight_profile(&s, &target, &profile)?;
                        let scope = s.configuration(&target.revision_id)?.scope.clone();
                        if binding_scope
                            .as_ref()
                            .is_some_and(|previous| previous != &scope)
                        {
                            return Err(err(
                                "invalid_scope",
                                "同一原子批次必须属于同一配置库作用域",
                            ));
                        }
                        binding_scope = Some(scope);
                        b["enforcement_contract"] = json!(permission_contract(&s, &target)?);
                    }
                    match binding_scope {
                        Some(scope) if !scope.is_global() => local
                            .as_ref()
                            .filter(|e| e.store.project_id().as_deref() == scope.project_id())
                            .ok_or_else(|| err("invalid_scope", "绑定需要明确所属项目"))?
                            .execute_resolved_in_context(
                                method,
                                c,
                                &fp,
                                &origin.context(scope.project_id().map(str::to_owned))?,
                            ),
                        _ => self.configuration.execute_resolved_in_context(
                            method,
                            c,
                            &fp,
                            &origin.context(None)?,
                        ),
                    }
                }
                _ => self.configuration.execute_in_context(
                    method,
                    serde_json::from_value(params.clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?,
                    &origin.context(None)?,
                ),
            }
        })())
    }
}

