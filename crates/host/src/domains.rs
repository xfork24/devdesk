//! Client-neutral domain directory, commands, and update notifications.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::{DomainPackages, MAX_ARCHIVE, is_digest};
use devdesk_core::{
    Command, InvocationContext, ResourceCommitStore, concurrency::*, ports::DomainReader,
};

pub(super) struct ProjectReader {
    pub packages: Arc<DomainPackages>,
    /// The store of the project this reader serves, for the kernel input `domain.entities`.
    pub store: Arc<dyn devdesk_core::ProjectStore>,
}

impl DomainReader for ProjectReader {
    fn read(&self, project: &str, handler: &str, input: Value) -> devdesk_domain::Result<Value> {
        self.packages
            .read_for_project(project, handler, input, &self.store)
    }

    fn has_hook(&self, project: &str, group: &str, hook: &str) -> devdesk_domain::Result<bool> {
        self.packages.has_hook(project, group, hook)
    }

    fn extension_enabled(&self, project: &str, group: &str) -> devdesk_domain::Result<bool> {
        self.packages.extension_enabled(project, group)
    }

    fn hook(
        &self,
        project: &str,
        group: &str,
        hook: &str,
        input: Value,
    ) -> devdesk_domain::Result<Option<Value>> {
        self.packages.hook(project, group, hook, input, &self.store)
    }

    fn resource(
        &self,
        project: &str,
        group: &str,
        collection: &str,
        key: &str,
    ) -> devdesk_domain::Result<Option<(String, String)>> {
        self.packages.resource(project, group, collection, key)
    }

    fn entity_type(
        &self,
        project: &str,
        type_ref: &str,
    ) -> devdesk_domain::Result<Option<devdesk_core::ports::DomainEntityTypeSpec>> {
        self.packages.entity_type(project, type_ref)
    }
}

/// Gives a project sources the kernel provides for the extension groups its bound package
/// requires. The package only says which groups it uses; the kernel embeds the definitions.
pub(super) fn adopt_extension_tools(
    packages: &DomainPackages,
    engine: &devdesk_core::Engine,
) -> devdesk_domain::Result<()> {
    let Some(project) = engine.store.project_id() else {
        return Ok(());
    };
    let sources = packages.extension_sources_for_project(&project)?;
    if sources.is_empty() {
        Ok(())
    } else {
        engine.adopt_domain_sources(&sources)
    }
}

pub(super) fn method(name: &str) -> bool {
    name.starts_with("domain.")
        || name.starts_with("query.domain.")
        || name.starts_with("extension.external.")
        || devdesk_core::extension_owns_rpc(name)
}

fn command_identity(params: &Value) -> devdesk_domain::Result<&str> {
    params["command_id"]
        .as_str()
        .map(str::trim)
        .filter(|command| !command.is_empty() && command.len() <= 256)
        .ok_or_else(|| err("invalid_params", "需要有效的命令身份"))
}

fn project_directory_change(
    workspace: &Workspace,
    command_id: String,
    fingerprint: String,
    project: &str,
    removed: bool,
    result: Value,
) -> devdesk_domain::Result<Value> {
    let key = devdesk_adapters::GlobalStore::project_removal_key(project);
    let current = workspace
        .global
        .read_resources(std::slice::from_ref(&key))?
        .remove(0);
    workspace
        .global
        .commit_changes(&PreparedChangeSet {
            command_id,
            fingerprint,
            read_set: ReadSet::new(vec![ResourceVersion {
                resource: key.clone(),
                revision: current.revision,
            }])?,
            changes: vec![ResourceChange {
                resource: key,
                value: json!(removed),
            }],
            result,
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
        })
        .map(|receipt| receipt.result)
}

fn start_configured_domain_work(
    workspace: &Workspace,
    packages: &DomainPackages,
    (domain_id, epoch): (Option<&str>, u64),
    (project, entity, revision): (&str, &str, u64),
    command: &str,
    expected_configuration: Option<&str>,
    inputs: Value,
) -> devdesk_domain::Result<Value> {
    let digest = packages.with_project(project, epoch, |digest| Ok(digest.to_owned()))?;
    let engine = workspace.project_engine(Some(project))?;
    let identity = devdesk_domain::configuration_hash(&(&digest, command));
    let command_id = format!("domain-configured-start:{identity}");
    let fingerprint = devdesk_domain::configuration_hash(&(
        "domain-configured-start/v1",
        project,
        entity,
        revision,
        expected_configuration,
        &inputs,
    ));
    let result = |record: &Value| json!({"project_id":project,"execution_id":record["id"],"owner_id":entity});
    if let Some(receipt) = engine.store.replay_commit(&command_id, &fingerprint)? {
        return Ok(result(
            &engine.store.restore_runtime_record(&receipt.result)?,
        ));
    }
    let selection = engine.query(
        "query.work_configuration",
        &json!({"owner_id":entity,"view":"start"}),
        1,
    )?;
    let configuration = &selection["configuration"];
    let id = configuration["id"].as_str().ok_or_else(|| {
        err(
            "work_configuration_required",
            "当前工作没有执行配置。请在项目或此工作的「采用的规范」中选择 Standard 后启动。",
        )
    })?;
    if expected_configuration.is_some_and(|expected| expected != id) {
        return Err(err(
            "revision_conflict",
            "启动配置已变化，请重新读取执行规范",
        ));
    }
    let reference = configuration["data"]["workflow_ref"]
        .as_str()
        .ok_or_else(|| {
            err(
                "work_configuration_required",
                "当前执行配置没有声明入口 Workflow",
            )
        })?;
    let mode = configuration["data"]["orchestration"]["mode"]
        .as_str()
        .filter(|mode| matches!(*mode, "manual" | "rust" | "agent"))
        .ok_or_else(|| {
            err(
                "work_configuration_required",
                "当前执行配置没有有效的调度模式",
            )
        })?;
    let entity_record = engine.read_domain_entity(entity)?;
    let kind = entity_record["type_ref"]
        .as_str()
        .ok_or_else(|| err("storage", "对象缺少类型"))?;
    let package_reference = configuration["data"]["base_workflow_ref"]
        .as_str()
        .unwrap_or(reference);
    packages
        .with_workflow(
            domain_id,
            epoch,
            (package_reference, mode, Some(project)),
            |package| {
                let binding = package.entity_bindings.get(kind).ok_or_else(|| {
                    err(
                        "work_configuration_required",
                        "当前配置的 Workflow 未获此工作类型授权",
                    )
                })?;
                engine.adopt_domain_sources(package.sources)?;
                let started = engine.start_domain_workflow_with_fingerprint(
                    &Command {
                        command_id,
                        target: Some(entity.into()),
                        expected_revision: Some(revision),
                        payload: json!({"workflow_ref":reference,"orchestration":{"mode":mode},
                "work_configuration_ref":id,"inputs":inputs}),
                    },
                    binding,
                    &fingerprint,
                )?;
                Ok(result(&started))
            },
        )
        .map_err(|mut error| {
            if error.code == "workflow_revision_unavailable" {
                error.message = format!("{}。启动配置为 {id}。", error.message);
                error.with_context(
                    "configured_domain_start",
                    json!({"project_id":project,"entity_id":entity,"configuration_ref":id,
                    "configuration_type":configuration["type"],
                    "standard_ref":configuration["data"]["standard_ref"],"workflow_ref":reference}),
                )
            } else {
                error
            }
        })
}

pub(super) fn dispatch(app: &App, name: &str, params: Value) -> devdesk_domain::Result<Value> {
    let workspace = app.workspace()?;
    if name != "domain.project.remove"
        && let Some(project) = params["project_id"].as_str()
    {
        workspace.require_listed_project(project)?;
    }
    let run = |method: &str, payload: Value| {
        workspace
            .dispatch_with_receipt(method, payload, None)
            .map(|reply| reply.value)
    };
    if devdesk_core::extension_owns_rpc(name) {
        let project = params
            .get("project_id")
            .filter(|project| !project.is_null())
            .map(|project| {
                project
                    .as_str()
                    .ok_or_else(|| err("invalid_params", "扩展项目标识无效"))
            })
            .transpose()?;
        let epoch = params
            .get("domain_epoch")
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| err("invalid_params", "扩展领域代次无效"))
            })
            .transpose()?;
        let engine = if let Some(project) = project {
            workspace.require_listed_project(project)?;
            workspace.project_engine(Some(project))?
        } else {
            workspace.configuration.clone()
        };
        return workspace.with_public_project(project, epoch, |_| {
            engine
                .dispatch_extension_rpc_with_host_root(
                    std::path::Path::new(&workspace.global.root()),
                    name,
                    params.clone(),
                )?
                .ok_or_else(|| err("extension_unavailable", "外部扩展 RPC 已卸载"))
        });
    }
    let packages = workspace.domain_packages()?;
    let text = |key: &str| {
        params[key]
            .as_str()
            .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))
    };
    let epoch = || {
        params["epoch"]
            .as_u64()
            .ok_or_else(|| err("invalid_params", "缺少活动领域代次"))
    };
    let digest = || {
        text("digest").and_then(|id| {
            if is_digest(id) {
                Ok(id)
            } else {
                Err(err("invalid_params", "领域包摘要无效"))
            }
        })
    };
    let entity = || {
        let id = text("entity_id")?;
        if uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id) {
            Ok(id)
        } else {
            Err(err("invalid_params", "领域对象 ID 需要规范 UUID"))
        }
    };
    let domain_id = params["domain_id"].as_str();
    match name {
        "query.domain.active" => Ok(packages.status_for(domain_id)),
        "query.domain.sandbox" => domain_sandbox::issue(app, packages, &params),
        "domain.sandbox.release" => domain_sandbox::release(app, text("bridge_token")?),
        "query.domain.installed" => packages.installed(),
        "query.domain.storage" => packages.storage(domain_id, epoch()?),
        "domain.storage.configure" => {
            let expected = params["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少领域数据目录版本"))?;
            let path = match params.get("data_root") {
                Some(Value::Null) => None,
                Some(Value::String(path)) if !path.trim().is_empty() => {
                    Some(std::path::Path::new(path))
                }
                _ => return Err(err("invalid_params", "需要领域数据目录或 null")),
            };
            let epoch = epoch()?;
            let (_, projects) =
                packages.configure_storage(&workspace.global, domain_id, epoch, expected, path)?;
            workspace.reopen_available_domain_projects(projects)?;
            workspace.discover_domain_projects(domain_id, epoch)?;
            app.domain_epoch.send_modify(|_| {});
            packages.storage(domain_id, epoch)
        }
        "domain.review" => {
            let archive = text("archive")?;
            if archive.len() > MAX_ARCHIVE.div_ceil(3) * 4 {
                return Err(err("invalid_params", "领域 ZIP 超出大小限制"));
            }
            let bytes = STANDARD
                .decode(archive)
                .map_err(|_| err("invalid_params", "领域 ZIP 编码无效"))?;
            packages.review(&bytes)
        }
        "domain.trust.add" => {
            let result = packages.add_trusted_key(
                text("key_id")?,
                text("publisher")?,
                text("public_key")?,
            )?;
            app.domain_epoch.send_modify(|_| {});
            Ok(result)
        }
        "domain.trust.list" => packages.list_trusted_keys(),
        "domain.trust.remove" => {
            let result = packages.remove_trusted_key(text("key_id")?)?;
            app.domain_epoch.send_modify(|_| {});
            Ok(result)
        }
        "extension.external.review" => {
            let dir = std::path::Path::new(text("dir")?);
            let trusted = packages.trusted_keys()?;
            devdesk_adapters::external_extensions::review_external_extension(dir, &trusted)
        }
        "extension.external.register" | "extension.external.upgrade" => {
            let dir = std::path::Path::new(text("dir")?);
            let approved = text("approved_review_digest")?;
            let require_trusted = params["require_trusted_signature"]
                .as_bool()
                .unwrap_or(true);
            packages.enable_external_extension(
                dir,
                approved,
                require_trusted,
                name == "extension.external.upgrade",
            )
        }
        "extension.external.unregister" => packages.disable_external_extension(text("id")?),
        "extension.external.list" => packages.external_extensions(),
        "domain.install" => {
            let archive = text("archive")?;
            if archive.len() > MAX_ARCHIVE.div_ceil(3) * 4 {
                return Err(err("invalid_params", "领域 ZIP 超出大小限制"));
            }
            let bytes = STANDARD
                .decode(archive)
                .map_err(|_| err("invalid_params", "领域 ZIP 编码无效"))?;
            let approved_review_digest = params["approved_review_digest"].as_str();
            let require_trusted = params["require_trusted_signature"]
                .as_bool()
                .unwrap_or_else(|| {
                    std::env::var("DEVDESK_REQUIRE_SIGNED_DOMAINS")
                        .ok()
                        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"))
                });
            packages.install_with_options(&bytes, approved_review_digest, require_trusted)
        }
        "domain.activate" | "domain.deactivate" | "domain.uninstall" => {
            let uninstall = name == "domain.uninstall";
            let force = match params.get("force") {
                None => false,
                Some(Value::Bool(force)) => *force,
                _ => return Err(err("invalid_params", "force 必须是布尔值")),
            };
            let quiescent = |projects: Vec<String>| {
                if force {
                    return Ok(());
                }
                for project in projects {
                    let blocked = if uninstall {
                        workspace.domain_project_has_running_workflow(&project)?
                    } else {
                        workspace.domain_project_package_change_blocked(&project)?
                    };
                    if blocked {
                        let title = workspace
                            .global
                            .project(&project)?
                            .map_or_else(|| "未命名项目".into(), |project| project.title);
                        let message = if uninstall {
                            format!("项目「{title}」中仍有工作流正在执行")
                        } else {
                            format!("请先结束项目「{title}」的在途领域工作流或核对仓库操作")
                        };
                        return Err(err("domain_busy", message));
                    }
                }
                Ok(())
            };
            let epoch = if name == "domain.activate" {
                let prepare = |projects| workspace.reopen_available_domain_projects(projects);
                packages.activate(digest()?, epoch()?, prepare, quiescent)?
            } else {
                packages.deactivate(digest()?, epoch()?, uninstall, quiescent)?
            };
            let discovered = if name == "domain.activate" {
                workspace.discover_domain_projects(None, epoch)
            } else {
                Ok(())
            };
            publish(app, epoch);
            discovered?;
            Ok(packages.status_for(domain_id))
        }
        "domain.project.create" => {
            let title = text("title")?;
            let command = command_identity(&params)?;
            let expected_epoch = epoch()?;
            packages.with_sources(
                domain_id,
                expected_epoch,
                params.get("connection"),
                |resolved_domain, digest, sources, required_extensions, plan| {
                    let mut payload = json!({"title":title});
                    let mut existing_project = None;
                    let reuse = plan.is_some() && params["reuse_connection"] == true;
                    let _open = reuse
                        .then(|| {
                            workspace
                                .domain_project_open
                                .lock()
                                .map_err(|e| err("storage", e.to_string()))
                        })
                        .transpose()?;
                    let open_id = format!(
                        "domain-project-open:{}",
                        devdesk_domain::configuration_hash(&(digest, command))
                    );
                    let fingerprint = devdesk_domain::configuration_hash(&(
                        digest,
                        title,
                        params.get("connection"),
                    ));
                    if reuse
                        && let Some(previous) =
                            workspace.global.replay_commit(&open_id, &fingerprint)?
                    {
                        return Ok(previous.result);
                    }
                    let normalized_connection = match &plan {
                        Some(plan) => {
                            devdesk_core::normalize_extension_connection(required_extensions, plan)?
                        }
                        None => None,
                    };
                    if let Some(plan) = &plan {
                        payload["connection"] = plan.clone();
                    }
                    if let Some((repository, mainline)) = &normalized_connection {
                        if reuse {
                            let visibility = packages
                                .project_visibility(Some(resolved_domain), Some(expected_epoch))?;
                            existing_project = workspace
                                .global
                                .domain_connected_project(repository, mainline, &visibility)?
                                .map(|project| json!(project));
                            if existing_project.is_none() {
                                let root = packages.project_import_root(digest)?;
                                if let Some(project) = workspace
                                    .global
                                    .copied_connected_project(&root, repository, mainline)?
                                {
                                    packages.bind_copied_project(&project.id, digest, &root)?;
                                    existing_project =
                                        Some(workspace.load_copied_project(&project)?);
                                }
                            }
                        }
                        payload["repository"] = json!(repository);
                        payload["mainline"] = json!(mainline);
                    }
                    let created = if let Some(existing) = existing_project {
                        existing
                    } else {
                        packages.project_import_root(digest)?;
                        workspace.create_project(
                            Command {
                                command_id: format!(
                                    "domain-project:{}",
                                    devdesk_domain::configuration_hash(&(digest, command))
                                ),
                                target: None,
                                expected_revision: None,
                                payload,
                            },
                            |project| packages.bind_project(project, digest),
                        )?
                    };
                    let project = created["id"]
                        .as_str()
                        .ok_or_else(|| err("storage", "项目回执缺少 ID"))?;
                    let (engine, reopened) = match workspace.project_engine(Some(project)) {
                        Err(error) if reuse && error.code == "not_found" => {
                            packages.recover_project_from_storage(digest)?;
                            (workspace.open_registered_domain_project(project)?, true)
                        }
                        result => (result?, false),
                    };
                    engine.adopt_domain_sources(sources)?;
                    if let Some(plan) = plan
                        && normalized_connection.is_some()
                    {
                        devdesk_core::on_extension_project_connected(&engine, project, &plan)?;
                    }
                    if reuse {
                        let was_removed = workspace.global.project_removed(project)?;
                        let current = json!(engine.store.project_metadata()?);
                        let result = project_directory_change(
                            &workspace,
                            open_id,
                            fingerprint,
                            project,
                            false,
                            current,
                        )?;
                        if was_removed || reopened {
                            app.domain_epoch.send_modify(|_| {});
                        }
                        Ok(result)
                    } else {
                        Ok(created)
                    }
                },
            )
        }
        "domain.project.remove" => {
            let project = text("project_id")?;
            let command = command_identity(&params)?;
            packages.with_project(project, epoch()?, |digest| {
                let _open = workspace
                    .domain_project_open
                    .lock()
                    .map_err(|e| err("storage", e.to_string()))?;
                let metadata = workspace
                    .global
                    .project(project)?
                    .ok_or_else(|| err("not_found", "项目不存在"))?;
                // Any project of the domain can be removed once nothing is running in it.
                if workspace.domain_project_removal_blocked(project)? {
                    return Err(err(
                        "domain_busy",
                        format!(
                            "请先结束项目「{}」的在途领域工作流或核对仓库操作",
                            metadata.title
                        ),
                    ));
                }
                let id = format!(
                    "domain-project-remove:{}",
                    devdesk_domain::configuration_hash(&(digest, command))
                );
                let fingerprint = devdesk_domain::configuration_hash(&(digest, project));
                if let Some(previous) = workspace.global.replay_commit(&id, &fingerprint)? {
                    return Ok(previous.result);
                }
                let result = project_directory_change(
                    &workspace,
                    id,
                    fingerprint,
                    project,
                    true,
                    json!({"id":project,"removed":true}),
                )?;
                app.domain_epoch.send_modify(|_| {});
                Ok(result)
            })
        }
        "domain.workflow.start" => {
            let configuration = params
                .get("work_configuration_ref")
                .map(|_| text("work_configuration_ref"))
                .transpose()?;
            let command = command_identity(&params)?;
            let mode = if params.get("mode").is_some() {
                text("mode")?
            } else {
                "rust"
            };
            if !matches!(mode, "manual" | "rust" | "agent") {
                return Err(err(
                    "invalid_params",
                    "领域工作流需要 manual、rust 或 agent 模式",
                ));
            }
            let inputs = params.get("inputs").cloned().unwrap_or(json!({}));
            if !inputs.is_object() {
                return Err(err("invalid_params", "工作流输入必须是 JSON 对象"));
            }
            let owner = if params.get("entity_id").is_some() || params.get("project_id").is_some() {
                let revision = params["expected_revision"]
                    .as_u64()
                    .ok_or_else(|| err("invalid_params", "缺少工作归属原修订"))?;
                Some((text("project_id")?, entity()?, revision))
            } else {
                None
            };
            if params.get("workflow_ref").is_none() {
                let owner = owner
                    .ok_or_else(|| err("invalid_params", "需要项目和工作对象来解析启动配置"))?;
                if params.get("mode").is_some() {
                    return Err(err("invalid_params", "调度模式由当前执行配置决定"));
                }
                return start_configured_domain_work(
                    &workspace,
                    packages,
                    (domain_id, epoch()?),
                    owner,
                    command,
                    configuration,
                    inputs,
                );
            }
            let reference = text("workflow_ref")?;
            if configuration.is_some() && owner.is_none() {
                return Err(err("invalid_params", "执行配置需要所属项目和工作对象"));
            }
            packages.with_workflow(domain_id, epoch()?, (reference, mode, owner.map(|owner| owner.0)), |package| {
                let identity = devdesk_domain::configuration_hash(&(package.digest, command));
                let mut payload = json!({"workflow_ref":reference,"orchestration":{"mode":mode},
                    "role_agent_bindings":package.role_agent_bindings,"inputs":inputs});
                if let Some(configuration) = configuration {
                    payload["work_configuration_ref"] = json!(configuration);
                }
                if let Some((project, entity, revision)) = owner {
                    let engine = workspace.project_engine(Some(project))?;
                    let entity_record = engine.read_domain_entity(entity)?;
                    let kind = entity_record["type_ref"].as_str().ok_or_else(|| err("storage", "对象缺少类型"))?;
                    let binding = package.entity_bindings.get(kind)
                        .ok_or_else(|| err("blocked", "此领域对象类型未声明该工作流"))?;
                    // A package can be upgraded while this project stays open. Its
                    // active sources must be adopted before compiling the new run.
                    engine.adopt_domain_sources(package.sources)?;
                    let result = engine.start_domain_workflow(&Command {
                        command_id: format!("domain-entity-start:{identity}"),
                        target: Some(entity.into()), expected_revision: Some(revision), payload,
                    }, binding)?;
                    return Ok(json!({"project_id":project,"execution_id":result["id"],"owner_id":entity}));
                }
                if !package.entity_bindings.is_empty() {
                    return Err(err("invalid_params", "此工作流需要包声明的领域对象作为归属"));
                }
                let created = workspace.create_project(
                    Command {
                        command_id: format!("domain-project:{identity}"), target: None,
                        expected_revision: None, payload: json!({"title":format!("Domain workflow {reference}")}),
                    },
                    |project| packages.bind_project(project, package.digest),
                )?;
                let project = created["id"].as_str().ok_or_else(|| err("storage", "项目回执缺少 ID"))?;
                workspace.project_engine(Some(project))?.adopt_domain_sources(package.sources)?;
                let result = run("workflow.start", json!({
                    "project_id":project,"command_id":format!("domain-start:{identity}"), "target":project,
                    "expected_revision":devdesk_core::project_creation::INITIAL_PROJECT_REVISION,
                    "payload":payload,
                }))?;
                Ok(json!({"project_id":project,"execution_id":result["id"]}))
            })
        }
        "query.domain.workflow" => {
            let project = text("project_id")?;
            let id = text("execution_id")?;
            packages.with_project(project, epoch()?, |_| {
                let mut result = run(
                    "query.workflow_instance",
                    json!({"project_id":project,"id":id}),
                )?;
                if result["record"]["data"]["status"] == "completed"
                    && let Some(submission) = workspace
                        .project_engine(Some(project))?
                        .read_domain_submission(id)?
                {
                    result["domain_submission"] = submission;
                }
                Ok(result)
            })
        }
        "domain.entity.put" => {
            let project = text("project_id")?;
            let id = entity()?;
            let reference = text("type_ref")?;
            let command_id = text("command_id")?.trim();
            if command_id.is_empty() || command_id.len() > 256 {
                return Err(err("invalid_params", "需要有效的领域对象命令身份"));
            }
            let expected = params["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少领域对象原修订"))?;
            let data = &params["data"];
            packages.validate_entity(
                project,
                epoch()?,
                (reference, data),
                |digest, relations, index, artifact_fields| {
                    let mut payload = json!({
                        "type_ref":reference, "data":data,
                        "relations":params.get("relations").cloned().unwrap_or_else(|| json!({})),
                        "index": index,
                        "artifact_fields": artifact_fields,
                    });
                    for field in ["require_unstarted", "workflow_inputs"] {
                        if let Some(value) = params.get(field) {
                            payload[field] = value.clone();
                        }
                    }
                    workspace
                        .project_engine(Some(project))?
                        .write_domain_entity(
                            digest,
                            relations,
                            &Command {
                                command_id: command_id.into(),
                                target: Some(id.into()),
                                expected_revision: Some(expected),
                                payload,
                            },
                            &InvocationContext::human(Some(project.into())),
                        )
                },
            )
        }
        "domain.entity.delete" | "domain.entity.purge" => {
            let project = text("project_id")?;
            let id = entity()?;
            let expected = params["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少领域对象原修订"))?;
            if name == "domain.entity.purge" {
                command_identity(&params)?;
                let parent = text("type_ref")?;
                let child = text("child_type_ref")?;
                let relation = text("child_relation")?;
                return packages.with_work_purge(project, epoch()?, (parent, child, relation), |optional_relations| {
                    workspace.project_engine(Some(project))?.store.purge_domain_work(
                        &json!({"id":id,"revision":expected,"type_ref":parent,"child_type_ref":child,"child_relation":relation,"optional_relations":optional_relations}),
                        &|plan| workspace.purge_local_work(project, plan),
                    )
                });
            }
            let command = Command {
                command_id: command_identity(&params)?.into(),
                target: Some(id.into()),
                expected_revision: Some(expected),
                payload: Value::Null,
            };
            packages.with_project(project, epoch()?, |digest| {
                workspace
                    .project_engine(Some(project))?
                    .delete_domain_entity(
                        digest,
                        &command,
                        &InvocationContext::human(Some(project.into())),
                    )
            })
        }
        "query.domain.entity" => {
            let project = text("project_id")?;
            let id = entity()?;
            packages.with_project(project, epoch()?, |_| {
                workspace
                    .project_engine(Some(project))?
                    .read_domain_entity(id)
            })
        }
        "query.domain.contribution" => {
            let epoch = epoch()?;
            let method =
                packages.contribution_projection(domain_id, epoch, text("contribution")?)?;
            let mut input = params["input"]
                .as_object()
                .filter(|fields| fields.get("project_id").and_then(Value::as_str).is_some())
                .cloned()
                .ok_or_else(|| err("invalid_params", "领域贡献需要项目作用域"))?;
            if let Some(domain_id) = domain_id {
                input.insert("domain_id".into(), json!(domain_id));
            }
            match method.as_str() {
                "query.domain.entities" | "query.domain.entity" | "query.domain.workflow" => {
                    input.insert("epoch".into(), json!(epoch));
                    dispatch(app, &method, Value::Object(input))
                }
                _ => {
                    input.insert("domain_epoch".into(), json!(epoch));
                    workspace
                        .dispatch_public_rpc(&method, Value::Object(input))
                        .map(|reply| reply.value)
                }
            }
        }
        "query.domain.entities" => {
            let project = text("project_id")?;
            let types = params["types"]
                .as_array()
                .ok_or_else(|| err("invalid_params", "types 需要是对象类型的数组"))?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| err("invalid_params", "对象类型需要是字符串"))
                })
                .collect::<devdesk_domain::Result<Vec<_>>>()?;
            let after = match params.get("after") {
                None | Some(Value::Null) => None,
                Some(Value::String(after)) => Some(after.as_str()),
                _ => return Err(err("invalid_params", "after 需要是上一页最后的对象 ID")),
            };
            let limit = params["limit"].as_u64().unwrap_or(50);
            let filter: Option<devdesk_core::EntityFilter> =
                serde_json::from_value(params["filter"].clone())
                    .map_err(|error| err("invalid_params", error.to_string()))?;
            packages.entities(
                project,
                epoch()?,
                &types,
                after,
                usize::try_from(limit).unwrap_or(usize::MAX),
                |types, after, limit| {
                    let engine = workspace.project_engine(Some(project))?;
                    let query = devdesk_core::EntityQuery {
                        types: types.to_vec(),
                        after: after.map(str::to_owned),
                        limit,
                    };
                    if let Some(filter) = filter {
                        let mut result = engine.domain_entities_filtered(query, filter)?;
                        result["filter_applied"] = json!(true);
                        Ok(result)
                    } else {
                        engine.domain_entities(query)
                    }
                },
            )
        }
        "domain.integration.instantiate" => {
            let expected_epoch = epoch()?;
            let template_id = text("template_id")?;
            let command = command_identity(&params)?;
            let template = packages.integration_template(domain_id, expected_epoch, template_id)?;
            let name = params["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&template.name);
            let source = match template.kind.as_str() {
                "http_api" | "openapi" => {
                    let base_url = params["base_url"]
                        .as_str()
                        .or(template.default_base_url.as_deref())
                        .ok_or_else(|| err("invalid_params", "需要 base_url"))?;
                    json!({ "kind": "http_api", "base_url": base_url })
                }
                "mcp" => {
                    let transport = params["transport"]
                        .as_str()
                        .or(template.mcp_transport.as_deref())
                        .unwrap_or("streamable_http");
                    let mut mcp = json!({ "kind": "mcp", "transport": transport });
                    if let Some(url) = params["url"]
                        .as_str()
                        .or(template.default_base_url.as_deref())
                    {
                        mcp["url"] = json!(url);
                    }
                    if let Some(cmd) = params.get("command").and_then(Value::as_array) {
                        mcp["command"] = json!(cmd);
                    }
                    mcp
                }
                _ => return Err(err("invalid_params", "不支持的集成模板协议类型")),
            };
            let scope_project = params["project_id"].as_str();
            let mut create_params = json!({
                "command_id": format!("domain-integration:{command}:source"),
                "payload": {
                    "name": name,
                    "source": source,
                    "description": template.description,
                }
            });
            if let Some(pid) = scope_project {
                create_params["project_id"] = json!(pid);
            }
            let integration = run("integration.create", create_params)?;
            let integration_ref = integration["id"]
                .as_str()
                .ok_or_else(|| err("storage", "集成创建回执缺少 ID"))?
                .to_owned();
            let tools = template.build_external_tools(&integration_ref)?;
            let mut publish_params = json!({
                "command_id": format!("domain-integration:{command}:tools"),
                "payload": { "tools": tools }
            });
            if let Some(pid) = scope_project {
                publish_params["project_id"] = json!(pid);
            }
            let published = run("integration.tools.publish", publish_params)?;
            Ok(json!({
                "template_id": template_id,
                "integration": integration,
                "tools": published,
            }))
        }
        "query.domain.invoke" => {
            // A handler reading the entities of a project needs the project's store.
            let store = match params.get("project_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(project)) => {
                    Some(workspace.project_engine(Some(project))?.store.clone())
                }
                _ => return Err(err("invalid_params", "project_id 需要是项目 ID")),
            };
            packages.invoke(
                domain_id,
                epoch()?,
                text("handler")?,
                params["input"].clone(),
                store.as_ref(),
            )
        }
        _ => Err(err("method_not_found", "领域 RPC 未注册")),
    }
}

fn publish(app: &App, epoch: u64) {
    app.domain_epoch.send_if_modified(|seen| {
        if epoch <= *seen {
            return false;
        }
        *seen = epoch;
        true
    });
}

pub(super) fn until_epoch_changes(
    app: &App,
    pinned: Option<u64>,
) -> impl Future<Output = ()> + use<> {
    let mut updates = app.domain_epoch.subscribe();
    if let Some(epoch) = pinned {
        publish(app, epoch);
    }
    async move {
        let Some(epoch) = pinned else {
            return std::future::pending().await;
        };
        let _ = updates.wait_for(|seen| *seen != epoch).await;
    }
}

pub(super) async fn events(State(app): State<Arc<App>>) -> Response {
    let load = app.clone();
    let current = tokio::task::spawn_blocking(move || {
        load.workspace()
            .and_then(|workspace| Ok(workspace.domain_packages()?.epoch()))
    })
    .await;
    if let Ok(Ok(epoch)) = current {
        publish(&app, epoch);
    }
    let rx = app.domain_epoch.subscribe();
    let updates = stream::unfold((app, rx, true), |(app, mut rx, first)| async move {
        if !first {
            tokio::select! {
                result = rx.changed() => { result.ok()?; }
                _ = app.shutdown.notified() => {}
            }
        }
        if app.stopping.load(Ordering::Relaxed) {
            return None;
        }
        let epoch = *rx.borrow_and_update();
        let snapshot_app = app.clone();
        let payload = tokio::task::spawn_blocking(move || {
            snapshot_app
                .workspace()
                .and_then(|workspace| Ok(workspace.domain_packages()?.events_snapshot()))
                .unwrap_or_else(|_| json!({"epoch": epoch, "domains": []}))
        })
        .await
        .unwrap_or_else(|_| json!({"epoch": epoch, "domains": []}));
        let event = Event::default()
            .event("domain")
            .id(epoch.to_string())
            .data(payload.to_string());
        Some((Ok::<_, std::convert::Infallible>(event), (app, rx, false)))
    });
    Sse::new(updates)
        .keep_alive(KeepAlive::default())
        .into_response()
}

pub(super) async fn asset(
    State(app): State<Arc<App>>,
    Path((domain_id, epoch, digest, path)): Path<(String, u64, String, String)>,
) -> Response {
    let result = app.workspace().and_then(|workspace| {
        Ok(workspace
            .domain_packages()?
            .asset(&domain_id, epoch, &digest, &path))
    });
    match result {
        Ok(Some(bytes)) => (
            [(
                header::CONTENT_TYPE,
                mime_guess::from_path(&path)
                    .first_or_octet_stream()
                    .to_string(),
            )],
            bytes,
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(all(test, feature = "builtin-engineering"))]
mod tests {
    use super::*;
    use devdesk_core::{CatalogStore, id};
    use devdesk_domain::configuration_hash;
    use devdesk_engineering::{
        RepositoryAction, RepositoryOperation, RepositoryOperationStatus, WorkspaceSlotKind,
        push_extension_row, state_operations,
    };

    #[test]
    fn removed_project_only_ignores_parked_repository_connections() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let opened = workspace
            .create_project(
                Command {
                    command_id: id(),
                    target: None,
                    expected_revision: None,
                    payload: json!({"title":"fixture/failed-connect","repository":"fixture/failed-connect","mainline":"main"}),
                },
                |_| Ok(()),
            )
            .unwrap();
        let project = opened["id"].as_str().unwrap();
        let revision = workspace
            .project_engine(Some(project))
            .unwrap()
            .store
            .project_metadata()
            .unwrap()
            .revision;
        workspace
            .dispatch(
                "repository.connect",
                json!({"project_id":project,"command_id":id(),"target":project,"expected_revision":revision,"payload":{"repository":"fixture/failed-connect","mainline":"main"}}),
            )
            .unwrap();
        let set_removed = |removed| {
            project_directory_change(
                &workspace,
                id(),
                configuration_hash(&(project, removed)),
                project,
                removed,
                Value::Null,
            )
            .unwrap();
        };
        set_removed(true);
        assert!(
            workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "prepared connection"
        );
        assert!(
            !workspace
                .domain_project_has_running_workflow(project)
                .unwrap()
        );

        // The fixture Git adapter fails without external I/O.
        workspace.tick_fixture(|| false).unwrap();
        let engine = workspace.project_engine(Some(project)).unwrap();
        let operation = state_operations(&engine.store.snapshot().unwrap()).unwrap()[0].clone();
        assert_eq!(
            operation.status,
            RepositoryOperationStatus::NeedsReconciliation
        );
        assert!(!engine.store.has_pending_work().unwrap());
        assert!(
            !workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "removed project with an idle connection"
        );

        set_removed(false);
        assert!(
            workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "visible project awaiting review"
        );
        workspace
            .dispatch(
                "repository.reconcile",
                json!({"project_id":project,"command_id":id(),"target":operation.id,
                    "expected_revision":operation.revision,"payload":{}}),
            )
            .unwrap();
        set_removed(true);
        assert!(
            workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "requested reconciliation"
        );
        workspace.tick_fixture(|| false).unwrap();
        assert!(
            !workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "connection is idle again"
        );

        engine
            .store
            .seed_fixture_state(None, &mut |state| {
                push_extension_row(
                    state,
                    "operation",
                    &RepositoryOperation {
                        id: id(),
                        project_id: project.to_owned(),
                        action: RepositoryAction::CreateWorktree {
                            owner: id(),
                            worktree_kind: WorkspaceSlotKind::Primary,
                            base: "a".repeat(40),
                            branch: None,
                        },
                        status: RepositoryOperationStatus::NeedsReconciliation,
                        receipt: None,
                        reason: "原仓库操作结果未知".into(),
                        revision: 1,
                    },
                )?;
                Ok(Value::Null)
            })
            .unwrap();
        assert!(
            workspace
                .domain_project_package_change_blocked(project)
                .unwrap(),
            "unresolved worktree effect"
        );
    }

    fn catalog_only_archive(identity: &str, spec_key: &str) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;
        use std::io::Write;
        let spec_file = format!("{identity}.{spec_key}.json");
        let spec = json!({
            "type": "spec",
            "identity": format!("{identity}.{spec_key}"),
            "revision": 1,
            "scope": "global",
            "name": "Domain spec",
            "data": {
                "schema_version": 3,
                "body": "Check the domain output.",
                "checks": [{"key": "ok", "name": "OK", "instructions": "Verify."}]
            }
        });
        let kinds = [
            "role",
            "skill",
            "spec",
            "standard",
            "workflow",
            "delivery_type",
            "capability",
            "agent",
            "model",
            "model_provider",
            "model_catalog",
            "harness",
            "sandbox",
            "tool",
            "permission_profile",
        ];
        let mut types = serde_json::Map::new();
        for kind in kinds {
            types.insert(
                kind.into(),
                if kind == "spec" {
                    json!([spec_file])
                } else {
                    json!([])
                },
            );
        }
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            (
                format!("configurations/{spec_file}"),
                serde_json::to_vec(&spec).unwrap(),
            ),
            (
                "configurations/defaults.json".into(),
                serde_json::to_vec(&json!({})).unwrap(),
            ),
            (
                "configurations/usage.json".into(),
                serde_json::to_vec(&json!({
                    "schema_version": 1,
                    "references": { format!("{identity}.{spec_key}:1"): [] }
                }))
                .unwrap(),
            ),
            (
                "configurations/manifest.json".into(),
                serde_json::to_vec(&json!({
                    "schema_version": 1,
                    "bundle_version": "sample-1",
                    "types": types,
                    "defaults": "defaults.json",
                    "usage_index": "usage.json",
                }))
                .unwrap(),
            ),
        ]);
        let digests: BTreeMap<_, _> = files
            .iter()
            .map(|(path, body)| (path.clone(), format!("{:x}", Sha256::digest(body))))
            .collect();
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&json!({
                "format": 2,
                "id": identity,
                "version": "0.1.0",
                "domain_protocol": 3,
                "requires": { "handlers": [], "extensions": [] },
                "files": digests,
            }))
            .unwrap(),
        );
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn global_commands_adopt_active_domain_sources_and_deactivation_hides_them() {
        use std::collections::BTreeSet;
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let packages = workspace.domain_packages().unwrap();
        let spec_id = "sample-domain.spec-check:1";
        let archive = catalog_only_archive("sample-domain", "spec-check");
        let installed = packages.install(&archive).unwrap();
        let digest = installed["digest"].as_str().unwrap();
        let epoch = packages
            .activate(digest, 0, |_| Ok(()), |_| Ok(()))
            .unwrap();

        let generation = devdesk_domain::template_catalog_generation(
            &workspace.global.configuration_snapshot().unwrap().state,
        );
        let created = workspace
            .dispatch_public_rpc(
                "delivery_type.create",
                json!({
                    "domain_epoch": epoch,
                    "command_id": id(),
                    "expected_catalog_generation": generation,
                    "payload": {
                        "name": "Global domain delivery",
                        "spec_refs": [spec_id],
                        "data": {"format": "markdown", "body": "summary"}
                    }
                }),
            )
            .unwrap()
            .value;
        let delivery_id = created["id"].as_str().unwrap().to_owned();

        let listed = |epoch_param: Option<u64>| -> BTreeSet<String> {
            let mut params = json!({"limit": 1000});
            if let Some(value) = epoch_param {
                params["domain_epoch"] = json!(value);
            }
            workspace
                .dispatch_public_rpc("query.configuration_index", params)
                .unwrap()
                .value["records"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|row| row["id"].as_str().map(str::to_owned))
                .collect()
        };
        let active_ids = listed(Some(epoch));
        assert!(active_ids.contains(spec_id));
        assert!(active_ids.contains(&delivery_id));

        // Physical isolation check: `global.sqlite3` must NEVER store domain package sources!
        let global_db = rusqlite::Connection::open(
            std::path::Path::new(&workspace.global.root()).join("global.sqlite3"),
        )
        .unwrap();
        let leaked_sources: i64 = global_db
            .query_row(
                "SELECT COUNT(*) FROM source_definitions WHERE identity LIKE 'sample-domain.%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let leaked_governance: i64 = global_db
            .query_row(
                "SELECT COUNT(*) FROM governance_records WHERE definition_id LIKE 'sample-domain.%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            leaked_sources, 0,
            "domain package source leaked into global.sqlite3 source_definitions"
        );
        assert_eq!(
            leaked_governance, 0,
            "domain package record leaked into global.sqlite3 governance_records"
        );

        let inactive_epoch = packages
            .deactivate(digest, epoch, false, |_| Ok(()))
            .unwrap();
        let inactive_ids = listed(None);
        assert!(!inactive_ids.contains(spec_id));
        assert!(!inactive_ids.contains(&delivery_id));

        let next_epoch = packages
            .activate(digest, inactive_epoch, |_| Ok(()), |_| Ok(()))
            .unwrap();
        let restored_ids = listed(Some(next_epoch));
        assert!(restored_ids.contains(spec_id));
        assert!(restored_ids.contains(&delivery_id));
    }
}

#[cfg(test)]
mod multi_domain_tests {
    use super::*;
    use devdesk_core::{CatalogStore, id};

    fn multi_domain_archive(identity: &str, version: &str) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;
        use std::io::Write;
        let spec_file = format!("specs/{identity}.check-v1.json");
        let delivery_file = format!("deliveries/{identity}.output-v1.json");
        let workflow_file = format!("workflows/{identity}.flow-v1.json");
        let spec_ref = format!("{identity}.check:1");
        let delivery_ref = format!("{identity}.output:1");
        let workflow_ref = format!("{identity}.flow:1");
        let spec = json!({
            "type": "spec",
            "identity": format!("{identity}.check"),
            "revision": 1,
            "scope": "global",
            "name": format!("{identity} spec"),
            "data": {
                "schema_version": 3,
                "body": "Check output.",
                "checks": [{"key": "ok", "name": "OK", "instructions": "Verify."}]
            }
        });
        let delivery = json!({
            "type": "delivery_type",
            "identity": format!("{identity}.output"),
            "revision": 1,
            "scope": "global",
            "name": format!("{identity} output"),
            "spec_refs": [spec_ref],
            "data": {
                "format": "json",
                "producer": {
                    "kind": "platform",
                    "tools": ["materials.capture"]
                },
                "content_schema": { "type": "object" }
            }
        });
        let workflow = json!({
            "type": "workflow",
            "identity": format!("{identity}.flow"),
            "revision": 1,
            "scope": "global",
            "name": format!("{identity} flow"),
            "data": {
                "schema_version": 6,
                "inputs": {},
                "stages": [{ "key": "run", "name": "Run" }],
                "steps": [{
                    "key": "inspect",
                    "name": "Inspect",
                    "stage": "run",
                    "executor": {
                        "type": "tool",
                        "tool_ref": "builtin-tool-materials-capture:2",
                        "arguments": {
                            "inputs": { "type": "constant", "value": { "domain": identity } }
                        }
                    },
                    "outputs": {
                        "report": { "delivery_ref": delivery_ref }
                    }
                }],
                "outputs": {
                    "report": { "step": "inspect", "port": "report" }
                },
                "completion": { "op": "outcome", "step": "inspect", "outcome": "succeeded" }
            }
        });
        let kinds = [
            "role",
            "skill",
            "spec",
            "standard",
            "workflow",
            "delivery_type",
            "capability",
            "agent",
            "model",
            "model_provider",
            "model_catalog",
            "harness",
            "sandbox",
            "tool",
            "permission_profile",
        ];
        let mut types = serde_json::Map::new();
        for kind in kinds {
            types.insert(
                kind.into(),
                match kind {
                    "spec" => json!([spec_file]),
                    "delivery_type" => json!([delivery_file]),
                    "workflow" => json!([workflow_file]),
                    _ => json!([]),
                },
            );
        }
        let records: Vec<devdesk_domain::ConfigurationRecord> = [&spec, &delivery, &workflow]
            .into_iter()
            .map(|raw| {
                serde_json::from_value::<devdesk_domain::SourceDefinition>(raw.clone())
                    .unwrap()
                    .into_record()
                    .unwrap()
            })
            .collect();
        let usage = json!({
            "schema_version": 1,
            "references": devdesk_domain::configuration_usage_index(&records).unwrap()
        });
        let _ = (&spec_ref, &delivery_ref, &workflow_ref);
        let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            (
                format!("configurations/{spec_file}"),
                serde_json::to_vec(&spec).unwrap(),
            ),
            (
                format!("configurations/{delivery_file}"),
                serde_json::to_vec(&delivery).unwrap(),
            ),
            (
                format!("configurations/{workflow_file}"),
                serde_json::to_vec(&workflow).unwrap(),
            ),
            (
                "configurations/defaults.json".into(),
                serde_json::to_vec(&json!({})).unwrap(),
            ),
            (
                "configurations/usage.json".into(),
                serde_json::to_vec(&usage).unwrap(),
            ),
            (
                "configurations/manifest.json".into(),
                serde_json::to_vec(&json!({
                    "schema_version": 1,
                    "bundle_version": format!("{identity}-{version}"),
                    "types": types,
                    "defaults": "defaults.json",
                    "usage_index": "usage.json",
                }))
                .unwrap(),
            ),
            (
                "ui/web/workbench.mjs".into(),
                format!("export const domain = '{identity}@{version}';").into_bytes(),
            ),
        ]);
        let digests: BTreeMap<_, _> = files
            .iter()
            .map(|(path, body)| (path.clone(), format!("{:x}", Sha256::digest(body))))
            .collect();
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&json!({
                "format": 2,
                "id": identity,
                "version": version,
                "domain_protocol": 3,
                "requires": { "handlers": [], "extensions": [] },
                "files": digests,
            }))
            .unwrap(),
        );
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn four_domains_run_concurrently_with_hot_lifecycle_and_zero_global_pollution() {
        use std::collections::BTreeMap;
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open_with_adapters(
            root.path(),
            devdesk_adapters::noop_execution_adapters(root.path()).unwrap(),
        )
        .unwrap();
        let packages = workspace.domain_packages().unwrap();
        let domain_names = ["alpha", "beta", "gamma", "delta"];
        let mut digests = BTreeMap::new();
        let mut epochs = BTreeMap::new();
        let mut projects = BTreeMap::new();

        // 1. Install and concurrently enable all 4 domains.
        for name in domain_names {
            let archive = multi_domain_archive(name, "1.0.0");
            let installed = packages.install(&archive).unwrap();
            let digest = installed["digest"].as_str().unwrap().to_owned();
            let expected = packages.epoch();
            let epoch = packages
                .activate(&digest, expected, |_| Ok(()), |_| Ok(()))
                .unwrap();
            digests.insert(name, digest);
            epochs.insert(name, epoch);
        }
        let status = packages.status();
        assert_eq!(status["domains"].as_array().unwrap().len(), 4);
        assert_eq!(
            packages.events_snapshot()["domains"]
                .as_array()
                .unwrap()
                .len(),
            4
        );

        // 2. Create one project and start one workflow in each of the 4 domains concurrently.
        for name in domain_names {
            let epoch = epochs[name];
            let wf_ref = format!("{name}.flow:1");
            let project_id = packages
                .with_workflow(Some(name), epoch, (&wf_ref, "rust", None), |pkg| {
                    let created = workspace.create_project(
                        Command {
                            command_id: id(),
                            target: None,
                            expected_revision: None,
                            payload: json!({"title": format!("Project {name}")}),
                        },
                        |pid| packages.bind_project(pid, pkg.digest),
                    )?;
                    let pid = created["id"].as_str().unwrap().to_owned();
                    workspace
                        .project_engine(Some(&pid))?
                        .adopt_domain_sources(pkg.sources)?;
                    workspace.dispatch_with_receipt(
                        "workflow.start",
                        json!({
                            "project_id": &pid,
                            "command_id": id(),
                            "target": &pid,
                            "expected_revision": devdesk_core::project_creation::INITIAL_PROJECT_REVISION,
                            "payload": {
                                "workflow_ref": wf_ref,
                                "orchestration": { "mode": "rust" },
                                "inputs": {}
                            }
                        }),
                        Some(epoch),
                    )?;
                    Ok(pid)
                })
                .unwrap();
            projects.insert(name, project_id);
        }

        // All 4 domains' projects are permitted concurrently and isolated in project_directory.
        for name in domain_names {
            assert!(packages.permits_project(&projects[name]).unwrap());
            let dir = workspace
                .dispatch_public_rpc(
                    "query.project_directory",
                    json!({"domain_id": name, "domain_epoch": epochs[name]}),
                )
                .unwrap()
                .value;
            let ids: Vec<_> = dir["projects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, vec![projects[name].as_str()]);
            // Domain asset URL resolves independently for each domain.
            let asset = packages
                .asset(name, epochs[name], &digests[name], "ui/web/workbench.mjs")
                .unwrap();
            assert_eq!(
                String::from_utf8(asset).unwrap(),
                format!("export const domain = '{name}@1.0.0';")
            );
        }

        // 3. Execute global catalog mutations referencing each domain's ephemeral spec.
        let generation = devdesk_domain::template_catalog_generation(
            &workspace.global.configuration_snapshot().unwrap().state,
        );
        for name in domain_names {
            let created = workspace
                .dispatch_public_rpc(
                    "delivery_type.create",
                    json!({
                        "domain_id": name,
                        "domain_epoch": epochs[name],
                        "command_id": id(),
                        "expected_catalog_generation": generation,
                        "payload": {
                            "name": format!("Global {name} delivery"),
                            "spec_refs": [format!("{name}.check:1")],
                            "data": {"format": "markdown", "body": name}
                        }
                    }),
                )
                .unwrap()
                .value;
            assert!(created["id"].is_string());
        }

        // 4. Advance workflows across all 4 domains concurrently via scheduler tick.
        workspace.tick(|| false).unwrap();

        // 5. Hot-upgrade beta to 2.0.0 and deactivate+uninstall delta while alpha & gamma stay live!
        let beta_v2 = multi_domain_archive("beta", "2.0.0");
        let beta_v2_digest = packages.install(&beta_v2).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let beta_v2_epoch = packages
            .activate(&beta_v2_digest, epochs["beta"], |_| Ok(()), |_| Ok(()))
            .unwrap();
        let after_uninstall_epoch = packages
            .deactivate(&digests["delta"], epochs["delta"], true, |_| Ok(()))
            .unwrap();
        assert!(after_uninstall_epoch > beta_v2_epoch);

        // alpha, beta(v2), gamma remain active with valid epochs; delta is gone.
        assert_eq!(packages.status()["domains"].as_array().unwrap().len(), 3);
        assert!(packages.permits_project(&projects["alpha"]).unwrap());
        assert!(packages.permits_project(&projects["beta"]).unwrap());
        assert!(packages.permits_project(&projects["gamma"]).unwrap());
        assert!(!packages.permits_project(&projects["delta"]).unwrap());
        // alpha & gamma keep their original epochs completely valid!
        assert!(
            workspace
                .dispatch_public_rpc(
                    "query.project_directory",
                    json!({"domain_id": "alpha", "domain_epoch": epochs["alpha"]}),
                )
                .is_ok()
        );
        assert!(
            workspace
                .dispatch_public_rpc(
                    "query.project_directory",
                    json!({"domain_id": "gamma", "domain_epoch": epochs["gamma"]}),
                )
                .is_ok()
        );
        // Upgraded beta serves v2 asset under beta_v2_epoch; old beta epoch is rejected.
        let beta_asset = packages
            .asset(
                "beta",
                beta_v2_epoch,
                &beta_v2_digest,
                "ui/web/workbench.mjs",
            )
            .unwrap();
        assert_eq!(
            String::from_utf8(beta_asset).unwrap(),
            "export const domain = 'beta@2.0.0';"
        );
        assert!(
            packages
                .asset(
                    "beta",
                    epochs["beta"],
                    &digests["beta"],
                    "ui/web/workbench.mjs"
                )
                .is_none()
        );
        assert!(
            packages
                .asset(
                    "delta",
                    epochs["delta"],
                    &digests["delta"],
                    "ui/web/workbench.mjs"
                )
                .is_none()
        );

        // 6. Direct SQLite check on global.sqlite3: ZERO rows from ANY domain package!
        let global_db = rusqlite::Connection::open(
            std::path::Path::new(&workspace.global.root()).join("global.sqlite3"),
        )
        .unwrap();
        for name in domain_names {
            let pattern = format!("{name}.%");
            let source_count: i64 = global_db
                .query_row(
                    "SELECT COUNT(*) FROM source_definitions WHERE identity LIKE ?",
                    [&pattern],
                    |row| row.get(0),
                )
                .unwrap();
            let gov_count: i64 = global_db
                .query_row(
                    "SELECT COUNT(*) FROM governance_records WHERE definition_id LIKE ?",
                    [&pattern],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                source_count, 0,
                "domain {name} leaked source_definitions into global.sqlite3"
            );
            assert_eq!(
                gov_count, 0,
                "domain {name} leaked governance_records into global.sqlite3"
            );
        }
    }
}
