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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn reopening_refreshes_active_permission_bindings_and_keeps_pinned_history() {
        let dir = tempfile::tempdir().unwrap();
        let open =
            || Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let harness_ref = "builtin-harness-codex-managed:2";
        let sandbox_ref = "builtin-sandbox-docker:4";
        let previous_digest = "3feccb12fca08ceb44e6bf5c812b534559f3eb17b7bc72a1b32dff462e77d3ac";
        let harness_profile = "builtin-permission-harness-read-only:2";
        let sandbox_profile = "builtin-permission-sandbox-full-access:2";
        let mut selection = json!({
            "sandbox_ref":sandbox_ref,
            "harness":{"mode":"follow_target"},
            "sandbox":{"mode":"follow_target"},
        });
        let w = open();
        w.install_software_domain();
        let mut previous_binding = Value::Null;
        w.configuration.initialize_permission_bindings(|s| {
            let harness = permission_target(s, PermissionTargetKind::Harness, harness_ref)?;
            let sandbox = permission_target(s, PermissionTargetKind::Sandbox, sandbox_ref)?;
            let result = apply_permission_bindings(s, &[
                json!({"target":harness,"permission_revision_id":harness_profile,
                    "expected_revision":1,"enforcement_contract":format!("codex-native-v2:{previous_digest}")}),
                json!({"target":sandbox,"permission_revision_id":sandbox_profile,
                    "expected_revision":1,"enforcement_contract":format!("docker-worker/v2:{previous_digest}")}),
            ])?;
            previous_binding = result["bindings"][0]["binding_revision_id"].clone();
            Ok(())
        }).unwrap();
        let preview = |w: &Workspace, selection: &Value| {
            w.dispatch(
                "permission.binding.preflight",
                json!({
                    "harness_ref":harness_ref,"selection":selection
                }),
            )
        };
        assert_eq!(
            preview(&w, &selection).unwrap_err().code,
            "permission_asset_mismatch"
        );
        drop(w);

        let w = open();
        let result = preview(&w, &selection).unwrap();
        assert_eq!(
            result["resolved"]["harness"]["reference"]["revision_id"],
            harness_profile
        );
        assert_eq!(
            result["resolved"]["sandbox"]["reference"]["revision_id"],
            sandbox_profile
        );
        let discussion = w.initialize_global_discussion().unwrap();
        let (catalog, _, _) = w
            .configuration_bundle(w.domain_packages().unwrap().active_epoch().unwrap())
            .unwrap();
        let agent = crate::test_runtime::shipped("software-development.agent-gpt-6-2-sol-analyst");
        discussion
            .import_discussion_agent_revision(&catalog, agent)
            .unwrap();
        let open_discussion = || {
            discussion
                .open_prepared_session(
                    &crate::test_runtime::ResourceFixture {
                        store: discussion.store.as_ref(),
                    },
                    Command {
                        command_id: id(),
                        target: Some("global".into()),
                        expected_revision: Some(0),
                        payload: json!({"agent":agent}),
                    },
                )
                .unwrap()
        };
        let session = open_discussion();
        assert_eq!(open_discussion()["id"], session["id"]);
        let details = discussion
            .query("query.session", &json!({"id":session["id"]}), 1)
            .unwrap();
        let permissions = &details["session"]["runtime_binding"]["permissions"];
        assert_eq!(
            permissions["harness"]["reference"]["revision_id"],
            harness_profile
        );
        assert_eq!(
            permissions["sandbox"]["reference"]["revision_id"],
            sandbox_profile
        );
        drop(discussion);
        selection["harness"] = json!({"mode":"pinned","binding_revision_id":previous_binding});
        assert_eq!(
            preview(&w, &selection).unwrap_err().code,
            "permission_asset_mismatch"
        );
        drop(w);

        let w = open();
        let catalog = w
            .dispatch(
                "query.permission_resources",
                json!({"target_ref":harness_ref}),
            )
            .unwrap();
        let target = catalog["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["target"]["revision_id"] == harness_ref)
            .unwrap();
        assert_eq!(target["active"]["revision"], 3);
        assert!(
            catalog["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == previous_binding)
        );
    }

    #[test]
    fn exact_permission_readers_keep_archived_targets_profiles_and_binding_history() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let sandbox = w.dispatch("sandbox.create", json!({"command_id":id(),"payload":{"name":"Historical sandbox","scope":"global","data":{"provider":"docker","runtime_version":"1","enforcement":"docker-worker/v1","platforms":["linux/aarch64"]}}})).unwrap();
        let profile = w.dispatch("permission.profile.create", json!({"command_id":id(),"payload":{"identity":"historical-sandbox-policy","name":"Historical policy","target_kind":"sandbox","policy":{"filesystem":{"mode":"read_only"},"network":{"mode":"enabled"}}}})).unwrap();
        let profile_ref = format!(
            "{}:{}",
            profile["identity"].as_str().unwrap(),
            profile["revision"].as_u64().unwrap()
        );
        let target = permission_target(
            &w.global.snapshot().unwrap(),
            PermissionTargetKind::Sandbox,
            sandbox["id"].as_str().unwrap(),
        )
        .unwrap();
        w.dispatch("permission.bindings.apply", json!({"command_id":id(),"payload":{"bindings":[{"target":target,"permission_revision_id":profile_ref,"expected_revision":0}]}})).unwrap();
        // Exercise historical readers against an archived catalog. The explicit
        // factory-reset command now deletes these definitions instead.
        w.global
            .seed_fixture_state(None, &mut |state| {
                restore_template_catalog(state, "permission-history-fixture")
            })
            .unwrap();
        let current = w.dispatch("query.permission_resources", json!({})).unwrap();
        assert!(
            !current["targets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["target"]["revision_id"] == sandbox["id"])
        );
        assert!(
            !current["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["identity"] == profile["identity"])
        );
        let historical = w
            .dispatch(
                "query.permission_resources",
                json!({"target_ref":sandbox["id"]}),
            )
            .unwrap();
        let selected = historical["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["target"]["revision_id"] == sandbox["id"])
            .unwrap();
        assert_eq!(selected["active"]["revision"], 1);
        assert!(
            historical["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["data"]["target"]["revision_id"] == sandbox["id"]
                    && b["data"]["permission_revision_id"] == profile_ref)
        );
        assert!(
            historical["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["identity"] == profile["identity"])
        );
        let linked = w
            .dispatch(
                "query.permission_resources",
                json!({"profile_ref":profile_ref}),
            )
            .unwrap();
        assert!(
            linked["profiles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["identity"] == profile["identity"])
        );
        assert!(
            linked["origins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["definition_id"] == profile_ref)
        );
        assert!(
            w.dispatch(
                "query.permission_resources",
                json!({"target_ref":profile_ref})
            )
            .is_err()
        );
        assert!(
            w.dispatch("query.permission_resources", json!({"profile_ref":false}))
                .is_err()
        );
    }

    #[test]
    fn preset_folder_browsing_selection_and_builtin_recovery_survive_restart() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let custom = root.join("团队 预设");
        std::fs::create_dir(&custom).unwrap();
        std::fs::write(root.join("not-a-folder.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&custom, root.join("linked-folder")).unwrap();
        let listing = w.dispatch("permission.source.browse", json!({})).unwrap();
        assert_eq!(listing["path"], json!(root));
        assert!(
            listing["directories"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["name"] == "团队 预设")
        );
        assert!(
            listing["directories"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["name"] != "not-a-folder.json" && d["name"] != "linked-folder")
        );
        assert!(
            w.dispatch("permission.source.browse", json!({"path":"relative"}))
                .is_err()
        );
        assert!(
            w.dispatch("permission.source.browse", json!({"path":false}))
                .is_err()
        );
        let catalog = w.dispatch("query.permission_resources", json!({})).unwrap();
        let bindings = catalog["bindings"].clone();
        assert_eq!(catalog["source"]["is_builtin"], true);
        assert_eq!(
            w.dispatch(
                "permission.source.browse",
                json!({"path":catalog["source"]["builtin_path"]})
            )
            .unwrap()["path"],
            json!(root)
        );
        assert!(!root.join("packaged-permission-presets").exists());
        let c = json!({"command_id":id(),"expected_revision":catalog["source"]["revision"],"payload":{"path":custom}});
        let selected = w.dispatch("permission.source.select", c.clone()).unwrap();
        assert_eq!(selected["path"], json!(custom));
        assert_eq!(selected["is_builtin"], false);
        assert_eq!(w.dispatch("permission.source.select", c).unwrap(), selected);
        drop(w);

        // A moved custom folder must not prevent opening settings to recover it.
        std::fs::remove_dir(&custom).unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        assert_eq!(
            w.dispatch("query.permission_resources", json!({})).unwrap()["source"]["path"],
            json!(custom)
        );
        assert!(
            w.dispatch(
                "permission.profile.reload",
                json!({"command_id":id(),"payload":{}})
            )
            .is_err()
        );
        w.dispatch(
            "permission.profile.reload",
            json!({"command_id":id(),"expected_revision":selected["revision"],"payload":{"builtin":true}}),
        )
        .unwrap();
        let restored = w.dispatch("query.permission_resources", json!({})).unwrap();
        assert_eq!(restored["source"]["path"], catalog["source"]["path"]);
        assert_eq!(restored["source"]["is_builtin"], true);
        assert!(
            restored["source"]["revision"].as_u64().unwrap()
                > selected["revision"].as_u64().unwrap()
        );
        assert_eq!(restored["bindings"], bindings);
    }

    #[test]
    fn analyst_send_retains_the_read_only_lock_under_writable_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":"Rule scope"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let e = w.project_engine(Some(&project)).unwrap();
        w.sync_configuration(&e).unwrap();
        crate::test_runtime::retired_configuration::legacy_analysis(&e);
        let opened = e
            .open_prepared_session(
                &crate::test_runtime::ResourceFixture {
                    store: e.store.as_ref(),
                },
                Command {
                    command_id: id(),
                    target: Some(project.clone()),
                    expected_revision: Some(e.store.snapshot().unwrap().projects[0].revision),
                    payload: json!({"agent":"builtin-devdesk-agent-domain-analyst:1"}),
                },
            )
            .unwrap();
        let sid = opened["id"].as_str().unwrap();
        let status = w.permission_session_status(&e, sid).unwrap();
        let sent=w.dispatch("conversation.send",json!({"project_id":project,"command_id":id(),"target":sid,"expected_revision":1,"payload":{"input":"Discuss a draft","client_message_id":id()}})).unwrap();
        assert_eq!(sent["effective_session_id"].as_str().unwrap_or(sid), sid);
        assert_eq!(status["status"], "adopted");
        let detail = w
            .dispatch("query.session", json!({"project_id":project,"id":sid}))
            .unwrap();
        let binding = &detail["session"]["runtime_binding"];
        assert_eq!(binding["tool_policy"], "read_only");
        assert_eq!(binding["agent_configuration"]["tool_revisions"], json!([]));
        assert_eq!(binding["writable_paths"], json!([]));
    }

    #[cfg(feature = "builtin-engineering")]
    #[test]
    fn send_adopts_the_new_target_binding_in_a_successor_without_mutating_history() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        w.install_software_domain();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":"Binding adoption"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let data = json!(
            w.global
                .snapshot()
                .unwrap()
                .configuration(&default_configured_agent_id("analyst"))
                .unwrap()
                .refs
        );
        // This fixture authors an explicit binding without an integration lock.
        // Keep its capability native-only; platform input readers are frozen by
        // actual Workflow sessions and belong to their separate integration tests.
        let sources = w.global.snapshot().unwrap();
        let capability_source = sources
            .configuration(data["capability_ref"].as_str().unwrap())
            .unwrap()
            .clone();
        let harness = capability_source.refs["harness_ref"].as_str().unwrap();
        let target = permission_target(&sources, PermissionTargetKind::Harness, harness).unwrap();
        let apply = |profile: &str| {
            let current = w.global.snapshot().unwrap();
            let revision = active_permission_binding(&current, &target)
                .unwrap()
                .version;
            w.dispatch(
                "permission.bindings.apply",
                json!({"command_id":id(),"payload":{"bindings":[{"target":target,
                    "permission_revision_id":profile,"expected_revision":revision}]}}),
            )
            .unwrap()
        };
        apply("builtin-permission-harness-full-access:2");
        let mut payload = json!({"command_id":id(),"payload":{"name":"Native permission fixture","scope":"global","data":capability_source.data}});
        for (key, value) in &capability_source.refs {
            payload["payload"][key] = value.clone();
        }
        let capability = w.dispatch("capability.create", payload).unwrap();
        let agent=w.dispatch("agent.create",json!({"command_id":id(),"payload":{"name":"Followed runtime analyst","role_ref":data["role_ref"],"capability_ref":capability["id"],"data":{}}})).unwrap()["id"].as_str().unwrap().to_owned();
        let e = w.project_engine(Some(&project)).unwrap();
        w.sync_configuration(&e).unwrap();
        let state = e.store.snapshot().unwrap();
        let original = e
            .open_prepared_session(
                &crate::test_runtime::ResourceFixture {
                    store: e.store.as_ref(),
                },
                Command {
                    command_id: id(),
                    target: Some(project.clone()),
                    expected_revision: Some(state.projects[0].revision),
                    payload: json!({"agent":agent}),
                },
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let binding = e
            .store
            .snapshot()
            .unwrap()
            .sessions
            .iter()
            .find(|s| s.id == original)
            .unwrap()
            .runtime_binding
            .clone()
            .unwrap();
        apply("builtin-permission-harness-read-only:2");
        let params = json!({"project_id":project,"command_id":id(),"target":original,"expected_revision":1,"payload":{"input":"Use the new permissions","client_message_id":"one-message"}});
        let sent = w.dispatch("conversation.send", params.clone()).unwrap();
        let successor = sent["effective_session_id"]
            .as_str()
            .expect("permission change must create a successor");
        assert_ne!(successor, original);
        assert_eq!(
            w.dispatch("conversation.send", params.clone()).unwrap(),
            sent
        );
        let mut duplicate = params.clone();
        duplicate["command_id"] = json!(id());
        let replay = w.dispatch("conversation.send", duplicate.clone()).unwrap();
        assert_eq!(replay["id"], sent["id"]);
        assert_eq!(replay["effective_session_id"], sent["effective_session_id"]);
        assert_eq!(w.dispatch("conversation.send", duplicate).unwrap(), replay);
        let snapshot = e.store.snapshot().unwrap();
        assert_eq!(snapshot.turns.len(), 1);
        assert_eq!(
            snapshot
                .sessions
                .iter()
                .find(|s| s.id == original)
                .unwrap()
                .runtime_binding
                .as_ref(),
            Some(&binding)
        );
        let next = snapshot
            .sessions
            .iter()
            .find(|s| s.id == successor)
            .unwrap();
        let b = next.runtime_binding.as_ref().unwrap();
        let same = json!({"project_id":project,"command_id":id(),"target":next.id,"expected_revision":next.revision,"payload":params["payload"]});
        let replay = w.dispatch("conversation.send", same.clone()).unwrap();
        assert_eq!(w.dispatch("conversation.send", same).unwrap(), replay);
        assert_eq!(
            b.permissions.as_ref().unwrap().harness.policy.filesystem,
            FilesystemPermission::ReadOnly
        );
        assert_eq!(
            b.configuration_digest,
            Workspace::permission_runtime_digest(
                snapshot.definitions.iter().find(|d| d.id == agent).unwrap(),
                b
            )
            .unwrap()
        );
        let view = w
            .dispatch("query.session", json!({"project_id":project,"id":next.id}))
            .unwrap();
        assert_eq!(view["permission_status"]["status"], "adopted");
    }
    #[test]
    fn project_target_bindings_remain_in_their_own_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":"Local permission targets"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let data = w
            .global
            .snapshot()
            .unwrap()
            .configuration(DEFAULT_HARNESS_ID)
            .unwrap()
            .data
            .clone();
        let h=w.dispatch("harness.create",json!({"project_id":project,"command_id":id(),"payload":{"name":"Project Codex","scope":format!("project:{project}"),"model_providers":["builtin-model-provider-openai:1"],"data":data}})).unwrap();
        assert!(
            w.dispatch("query.permission_resources", json!({"target_ref":h["id"]}))
                .is_err()
        );
        let catalog = w
            .dispatch("query.permission_resources", json!({"project_id":project}))
            .unwrap();
        let target = catalog["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["target"]["revision_id"] == h["id"])
            .unwrap()["target"]
            .clone();
        let params = json!({"project_id":project,"command_id":id(),"payload":{"bindings":[{"target":target,"permission_revision_id":"builtin-permission-harness-read-only:2","expected_revision":0}]}});
        let saved = w
            .dispatch("permission.bindings.apply", params.clone())
            .unwrap();
        assert_eq!(
            w.dispatch("permission.bindings.apply", params).unwrap(),
            saved
        );
        assert!(
            !w.dispatch("query.permission_resources", json!({})).unwrap()["targets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["target"] == target)
        );
        assert_eq!(
            w.dispatch("query.permission_resources", json!({"project_id":project}))
                .unwrap()["targets"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["target"] == target)
                .unwrap()["active"]["revision"],
            1
        );
    }
    #[test]
    fn profile_binding_api_replays_the_original_request_and_rejects_unsupported_rules() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let catalog = w.dispatch("query.permission_resources", json!({})).unwrap();
        let target = catalog["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["provider"] == "codex" && r["supported"] == true)
            .unwrap()["target"]
            .clone();
        let preflight = w
            .dispatch(
                "permission.binding.preflight",
                json!({"target":target,"permission_revision_id":"builtin-permission-harness-read-only:2"}),
            )
            .unwrap();
        assert_eq!(preflight["scope_checked"], true);
        let request = json!({"command_id":id(),"payload":{"bindings":[{"target":target,"permission_revision_id":"builtin-permission-harness-read-only:2","expected_revision":1}]}});
        let first = w
            .dispatch("permission.bindings.apply", request.clone())
            .unwrap();
        assert_eq!(
            w.dispatch("permission.bindings.apply", request).unwrap(),
            first
        );
        assert_eq!(w.dispatch("permission.profile.create",json!({"command_id":id(),"payload":{
            "identity":"must-not-be-created","name":"Invalid envelope","target_kind":"harness",
            "policy":catalog["profiles"][0]["data"]["policy"],"unknown":true
        }})).unwrap_err().code,"invalid_params");
        let invalid=w.dispatch("permission.profile.create",json!({"command_id":id(),"payload":{"identity":"unsupported-test","name":"Unsupported","target_kind":"harness","policy":{"filesystem":{"mode":"read_only"},"network":{"mode":"enabled"},"tools":{"mode":"restricted","allow":["bash"],"deny":[]},"approval":"never"}}})).unwrap();
        assert_eq!(
            w.dispatch(
                "permission.binding.preflight",
                json!({"target":target,"permission_revision_id":format!("{}:{}",invalid["identity"].as_str().unwrap(),invalid["revision"].as_u64().unwrap())})
            )
            .unwrap_err()
            .code,
            "permission_unsupported"
        );
        let restored = w.dispatch("query.permission_resources", json!({})).unwrap();
        assert_eq!(
            restored["targets"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["target"] == target)
                .unwrap()["active"]["revision"],
            2
        );
    }
}
