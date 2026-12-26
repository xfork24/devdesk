use super::*;

#[derive(Clone, Copy)]
pub(crate) enum RequestOrigin<'a> {
    #[cfg(test)]
    Fixture,
    Operator(&'a crate::sessions::Principal),
    DomainFrame(&'a str),
    Client,
}

impl RequestOrigin<'_> {
    pub(crate) fn context(self, project: Option<Id>) -> Result<InvocationContext> {
        match self {
            #[cfg(test)]
            Self::Fixture => Ok(InvocationContext::operator(
                project,
                "fixture".into(),
                "test",
            )),
            Self::Operator(principal) => match &principal.grant {
                Some(grant) => {
                    if project.as_ref() != Some(&grant.project_id) {
                        return Err(err("invalid_scope", "项目授权与目标不一致"));
                    }
                    InvocationContext::project_member(
                        principal.subject.clone(),
                        grant.clone(),
                        principal.membership.clone(),
                    )
                }
                None => Ok(InvocationContext::operator(
                    project,
                    principal.subject.clone(),
                    principal.source,
                )),
            }
            .map(|context| {
                context
                    .with_reviewers(principal.reviewers.clone())
                    .with_channel(principal.channel.clone())
            }),
            Self::DomainFrame(domain) => {
                Ok(InvocationContext::domain_frame(project, domain.to_owned()))
            }
            Self::Client => Err(err("permission_denied", "此会话仅支持读取")),
        }
    }
}

impl Workspace {
    pub(crate) fn dispatch_http_rpc(
        &self,
        method: &str,
        mut params: Value,
        origin: RequestOrigin<'_>,
    ) -> Result<RpcOutcome> {
        let domain_id = params
            .as_object_mut()
            .and_then(|fields| fields.remove("domain_id"))
            .map(|raw| {
                raw.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| err("invalid_params", "领域标识无效"))
            })
            .transpose()?;
        let epoch = params
            .as_object_mut()
            .and_then(|fields| fields.remove("domain_epoch"))
            .map(|raw| {
                raw.as_u64()
                    .ok_or_else(|| err("invalid_params", "领域代次无效"))
            })
            .transpose()?;
        let project = params["project_id"]
            .as_str()
            .or_else(|| params["payload"]["project_id"].as_str())
            .map(str::to_owned);
        let projection = (method == "query.project_workflow_summary"
            && params["view"] == "operations")
            .then(|| origin.context(project.clone()))
            .transpose()?;
        let defaults = if method == "query.configuration_defaults"
            && let Some(epoch) = epoch
        {
            self.domain_packages()?
                .defaults_at(domain_id.as_deref(), epoch)?
        } else {
            None
        };
        let mut reply = if let (None, Some(epoch)) = (project.as_deref(), epoch) {
            let packages = self.domain_packages()?;
            let pinned = packages.pin_domain_epoch(domain_id.as_deref(), epoch)?;
            let ephemeral = packages.domain_sources_at(domain_id.as_deref(), pinned)?;
            let reply = devdesk_core::with_ephemeral_domain_sources(ephemeral, || {
                self.dispatch_display_rpc(method, params, Some(pinned), origin)
            })?;
            packages.check_epoch_for(domain_id.as_deref(), pinned)?;
            reply
        } else {
            self.with_public_project(project.as_deref(), epoch, |epoch| {
                use devdesk_core::rpc_contracts::{Access, contract};
                let managed = matches!(origin, RequestOrigin::Operator(user) if user.source == "approved_release");
                if let Some(id) = project.as_deref()
                    && epoch.is_some()
                    && !managed
                    && contract(method).is_some_and(|entry| {
                        matches!(entry.access, Access::Mutation | Access::PlatformMutation)
                    })
                {
                    // A trial may submit and collect its orders, but cannot revise
                    // the configuration that was reviewed for this launch.
                    let pilot = method.starts_with("material.") || method == "workflow.start";
                    self.domain_packages()?.require_project_admission(id, pilot)?;
                }
                self.dispatch_display_rpc(method, params, epoch, origin)
            })?
        };
        if let Some(defaults) = defaults.as_ref().and_then(Value::as_object)
            && let Some(selection) = reply.value.as_object_mut()
        {
            selection.extend(defaults.clone());
            let catalog = match project.as_deref() {
                Some(project) => self
                    .project_engine(Some(project))?
                    .store
                    .configuration_snapshot()?,
                None => self.global.configuration_snapshot()?,
            };
            let mut state = catalog.state.as_ref().clone();
            if let Some(epoch) = epoch {
                let sources = self
                    .domain_packages()?
                    .domain_sources_at(domain_id.as_deref(), epoch)?;
                // Overlay package sources on this owned read snapshot only.
                // The project/global stores remain unchanged.
                let known: std::collections::HashSet<_> = state
                    .governance
                    .iter()
                    .map(|record| record.id.clone())
                    .collect();
                state.governance.extend(
                    sources
                        .into_iter()
                        .filter(|source| !known.contains(&source.id)),
                );
            }
            reply.value = devdesk_core::resolve_configuration_defaults(
                &state,
                &reply.value,
                project.as_deref(),
            );
        }
        if let Some(context) = projection {
            reply.value = context.project_operations(reply.value)?;
        }
        Ok(reply)
    }
    #[cfg(test)]
    pub(crate) fn dispatch_public_rpc(&self, method: &str, params: Value) -> Result<RpcOutcome> {
        self.dispatch_http_rpc(method, params, RequestOrigin::Fixture)
    }
    pub(crate) fn dispatch_contribution_read(
        &self,
        method: &str,
        params: Value,
    ) -> Result<RpcOutcome> {
        self.dispatch_http_rpc(method, params, RequestOrigin::Client)
    }
    #[cfg(test)]
    pub fn dispatch(&self, method: &str, params: Value) -> Result<Value> {
        #[cfg(test)]
        let epoch = self
            .domains
            .get()
            .and_then(|packages| packages.as_ref().ok())
            .and_then(|packages| packages.active_epoch().ok().flatten());
        #[cfg(not(test))]
        let epoch = None;
        #[cfg(test)]
        let ephemeral = epoch
            .and_then(|ep| {
                self.domains
                    .get()
                    .and_then(|packages| packages.as_ref().ok())
                    .and_then(|packages| packages.domain_sources_at(None, ep).ok())
            })
            .unwrap_or_default();
        #[cfg(not(test))]
        let ephemeral = Vec::new();
        let mut value = devdesk_core::with_ephemeral_domain_sources(ephemeral, || {
            self.dispatch_with_receipt(method, params, epoch)
        })?
        .value;
        #[cfg(test)]
        if let Some(epoch) = epoch
            && let Some(Ok(packages)) = self.domains.get()
            && method == "query.configuration_defaults"
            && let Some(defaults) = packages
                .defaults_at(None, epoch)?
                .as_ref()
                .and_then(Value::as_object)
            && let Some(selection) = value.as_object_mut()
        {
            selection.extend(defaults.clone());
        }
        Ok(value)
    }
    #[cfg(test)]
    pub fn dispatch_display_read(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<RpcOutcome> {
        self.dispatch_display_rpc(method, params, domain_epoch, RequestOrigin::Fixture)
    }
    /// HTTP display snapshots may lag by at most this short cache interval.
    /// Native tools, exact bodies, editor baselines and action qualification
    /// continue to read their original authoritative paths.
    fn dispatch_display_rpc(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<RpcOutcome> {
        let eligible = runtime_reads::eligible(method, &params);
        if !eligible {
            let project = params["project_id"].as_str().map(str::to_owned);
            let outcome = self.dispatch_rpc_with_receipt(method, params, domain_epoch, origin);
            if outcome.is_ok()
                && devdesk_core::rpc_contracts::contract(method).is_some_and(|c| {
                    matches!(
                        c.access,
                        devdesk_core::rpc_contracts::Access::Mutation
                            | devdesk_core::rpc_contracts::Access::PlatformMutation
                    )
                })
            {
                let _ = self.runtime_reads.invalidate(project.as_deref());
            }
            return outcome;
        }
        let key = configuration_hash(&(
            "http-display/v1",
            self.global.root(),
            method,
            &params,
            domain_epoch,
        ));
        let key = self
            .runtime_reads
            .scoped_key(params["project_id"].as_str().unwrap(), &key)?;
        let value =
            self.runtime_reads
                .read_for(&key, std::time::Duration::from_millis(100), || {
                    let outcome =
                        self.dispatch_rpc_with_receipt(method, params, domain_epoch, origin)?;
                    require(outcome.commit.is_none(), "显示缓存不能保存修改回执")?;
                    Ok(outcome.value)
                })?;
        Ok(RpcOutcome {
            value,
            commit: None,
        })
    }
    #[cfg(test)]
    pub fn dispatch_with_receipt(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<RpcOutcome> {
        self.dispatch_rpc_with_receipt(method, params, domain_epoch, RequestOrigin::Fixture)
    }
    pub(crate) fn dispatch_rpc_with_receipt(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<RpcOutcome> {
        let dispatch = || self.dispatch_scoped_rpc(method, params, domain_epoch, origin);
        if matches!(
            method,
            "query.workspace" | "query.execution_workspace" | "query.project_directory"
        ) {
            devdesk_adapters::with_workspace_read_budget(dispatch)
        } else {
            dispatch()
        }
    }
    fn dispatch_scoped_rpc(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
        origin: RequestOrigin<'_>,
    ) -> Result<RpcOutcome> {
        if let Some(value) = self.configuration.dispatch_extension_rpc_with_host_root(
            Path::new(&self.global.root()),
            method,
            params.clone(),
        )? {
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "credentials.configure" {
            let command = devdesk_core::credential_updates::parse(&params)?;
            let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
            let receipt = devdesk_core::credential_updates::configure(
                self.global.as_ref(),
                &vault,
                &command,
                &origin.context(None)?,
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.role_experience" {
            let project = self.role_experience_project(&params, &params, domain_epoch)?;
            let visibility = self.project_visibility(domain_epoch)?;
            let value = experience::query_role(
                Path::new(&self.global.root()),
                project,
                visibility.as_ref(),
                &params,
            )?;
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "query.agent_experience" {
            let pid = self.experience_scope(&params, &params, domain_epoch)?;
            let mut scoped = params.clone();
            if scoped["scope"] != "global" {
                scoped["source_project_id"] = json!(pid);
            }
            return experience::query(Path::new(&self.global.root()), &pid, &scoped).map(|value| {
                RpcOutcome {
                    value,
                    commit: None,
                }
            });
        }
        if method == "experience.delete" {
            let command: Command = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            let root = PathBuf::from(self.global.root());
            let by_role = command.payload["role_id"].is_string();
            let pid = if by_role {
                self.role_experience_project(&params, &command.payload, domain_epoch)?
                    .unwrap_or(GLOBAL_DISCUSSION_NAMESPACE)
                    .to_owned()
            } else {
                self.experience_scope(&params, &command.payload, domain_epoch)?
            };
            let receipt = devdesk_core::experience_directory::delete(
                self.global.as_ref(),
                if params["scope"] == "global" {
                    GLOBAL_DISCUSSION_NAMESPACE
                } else {
                    &pid
                },
                &command,
                || {
                    if by_role {
                        experience::visible_role_entry(
                            &root,
                            (pid != GLOBAL_DISCUSSION_NAMESPACE).then_some(pid.as_str()),
                            self.project_visibility(domain_epoch)?.as_ref(),
                            &command.payload,
                        )
                    } else {
                        experience::visible_entry(&root, &pid, &command.payload)
                    }
                },
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.execution_workspace" {
            return self
                .execution_workspace(&params, domain_epoch)
                .map(|value| RpcOutcome {
                    value,
                    commit: None,
                });
        }
        if method == "query.archived_work_cache" {
            devdesk_core::read_models::fields(&params, &["project_id", "work_id", "prepare"])?;
            let project = devdesk_core::read_models::identifier(&params, "project_id")?;
            let work = devdesk_core::read_models::identifier(&params, "work_id")?;
            let prepare = match params.get("prepare") {
                Some(Value::Bool(prepare)) => *prepare,
                None => false,
                _ => return Err(err("invalid_params", "prepare 必须为布尔值")),
            };
            let engine = self.project_engine(Some(&project))?;
            let state = engine.store.archived_work_cache(&work, prepare)?;
            return Ok(RpcOutcome {
                value: json!({"state":state}),
                commit: None,
            });
        }
        if [
            "query.orchestration_summary",
            "query.workflow_driver_summary",
            "query.orchestration_decision",
            "query.workflow_management_summary",
            "query.workflow_progress",
        ]
        .contains(&method)
        {
            if method == "query.workflow_progress" {
                devdesk_core::read_models::fields(&params, &["project_id", "id", "stage_offset"])?;
            } else if method == "query.workflow_management_summary" {
                devdesk_core::read_models::fields(&params, &["project_id", "id", "child_offset"])?;
            } else if method != "query.orchestration_summary" {
                devdesk_core::read_models::fields(&params, &["project_id", "id"])?;
            }
            let project = devdesk_core::read_models::identifier(&params, "project_id")?;
            let engine = self.project_engine(Some(&project))?;
            let _cache = feature_read_scope(Path::new(&engine.store.root()), method, &params);
            let value = match method {
                "query.orchestration_summary" => json!(engine.store.orchestration_summary(
                    &devdesk_core::read_models::ControllerQuery::parse(&params)?
                )?),
                "query.workflow_driver_summary" => json!(engine.store.workflow_driver_summary(
                    &devdesk_core::read_models::identifier(&params, "id")?
                )?),
                "query.workflow_progress" => {
                    let offset = params
                        .get("stage_offset")
                        .map(|value| {
                            value
                                .as_u64()
                                .filter(|n| *n <= 1_000_000)
                                .ok_or_else(|| err("invalid_params", "阶段页偏移无效"))
                        })
                        .transpose()?
                        .unwrap_or(0);
                    json!(engine.store.workflow_progress(
                        &devdesk_core::read_models::identifier(&params, "id")?,
                        offset
                    )?)
                }
                "query.workflow_management_summary" => {
                    let offset = params
                        .get("child_offset")
                        .map(|value| {
                            value
                                .as_u64()
                                .filter(|offset| *offset <= 1_000_000)
                                .ok_or_else(|| err("invalid_params", "子流程页偏移无效"))
                        })
                        .transpose()?
                        .unwrap_or(0);
                    json!(engine.store.workflow_management_summary(
                        &devdesk_core::read_models::identifier(&params, "id")?,
                        offset
                    )?)
                }
                _ => {
                    json!(engine.store.workflow_decision(
                        &devdesk_core::read_models::identifier(&params, "id")?
                    )?)
                }
            };
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "runtime.register" {
            require(
                params.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        ["command_id", "target", "expected_revision", "payload"]
                            .contains(&key.as_str())
                    })
                }),
                "安装登记包含未知字段",
            )?;
            let command: Command = serde_json::from_value(params)
                .map_err(|error| err("invalid_params", error.to_string()))?;
            let receipt = self
                .global
                .register_runtime_command(&command, &origin.context(None)?)?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        if method == "query.settings" {
            let settings = devdesk_core::settings::read(self.global.as_ref())?;
            let mut value = json!(settings);
            value["host_tuning"] = devdesk_adapters::host_tuning::view(settings.host_tuning);
            return Ok(RpcOutcome {
                value,
                commit: None,
            });
        }
        if method == "settings.update" {
            require(
                params.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        [
                            "command_id",
                            "target",
                            "expected_revision",
                            "payload",
                            "preconditions",
                        ]
                        .contains(&key.as_str())
                    })
                }),
                "设置请求包含未知字段",
            )?;
            let preconditions = devdesk_core::settings::preconditions(&params)?;
            let command: Command =
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?;
            let receipt = devdesk_core::settings::save(
                self.global.as_ref(),
                &command,
                &preconditions,
                &origin.context(None)?,
            )?;
            return Ok(RpcOutcome {
                value: receipt.result,
                commit: Some(
                    json!({"namespace":self.global.namespace(),"versions":receipt.versions,"cursor":receipt.cursor}),
                ),
            });
        }
        self.dispatch_method(method, params, domain_epoch, origin)
            .map(|value| RpcOutcome {
                value,
                commit: None,
            })
    }
}
