//! Client-neutral domain directory, commands, and update notifications.
use super::*;
pub(crate) mod delegation;
mod handoff;
pub(crate) use handoff::acceptance::normalize as schema_shape;
pub(crate) mod l1;
pub(crate) mod preflight;
mod protocol;
pub(crate) mod release;
pub(crate) use release::extension::with_signed_cases;
mod trial_toolchain;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_adapters::domain_packages::{DelegationProvider, DomainPackages, is_digest};
use devdesk_core::{
    Command, InvocationContext, ResourceCommitStore, concurrency::*, ports::DomainReader,
};

pub(super) struct ProjectReader {
    pub workspace: std::sync::Weak<Workspace>,
    pub packages: Arc<DomainPackages>,
    /// The store of the project this reader serves, for the kernel input `domain.entities`.
    pub store: Arc<dyn devdesk_core::ProjectStore>,
}

/// The image of exactly this Harness in exactly this sandbox. A project may select a sandbox of its
/// own, and the image of the default one cannot stand in for it.
fn prepared_for(
    installations: Vec<devdesk_domain::RuntimeInstallation>,
    provider: devdesk_domain::HarnessProvider,
    recipe: &str,
) -> devdesk_domain::Result<devdesk_domain::RuntimeInstallation> {
    installations
        .into_iter()
        .find(|i| {
            i.key.provider == provider
                && i.key.os == "linux"
                && devdesk_adapters::permissions::installation_recipe(i) == recipe
        })
        .ok_or_else(|| {
            err(
                "runtime_image_unavailable",
                "请先准备项目所选运行环境的镜像",
            )
        })
}

impl DomainReader for ProjectReader {
    fn check_background_session(
        &self,
        state: &devdesk_domain::ProjectState,
        agent: &devdesk_domain::AgentComposition,
        lock: &devdesk_domain::VersionedPermissionLock,
    ) -> devdesk_domain::Result<()> {
        use devdesk_core::ports::SessionResources;
        use devdesk_domain::{HarnessDefinition, HarnessProvider, ModelDefinition};
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("runtime_unavailable", "项目已关闭"))?;
        let resources = workspace.session_resources();
        let h = state.configuration(&agent.harness_ref)?;
        let harness: HarnessDefinition = h.decode()?;
        let provider: HarnessProvider = serde_json::from_value(json!(harness.provider))
            .map_err(|_| err("configuration_required", "未知的执行环境"))?;
        let model: ModelDefinition = state.configuration(&agent.model_ref)?.decode()?;
        let connection = if provider.traits().host_model_route {
            state.resolve_model_connection(&model, h)?
        } else {
            None
        };
        resources.credential_reference(provider, connection.as_ref(), state)?;
        let sandbox = state.configuration(&lock.sandbox.binding.target.revision_id)?;
        let recipe = resources.compose_recipe(h, sandbox)?.recipe_digest();
        let installed = prepared_for(resources.installations()?, provider, &recipe)?;
        let installation = resources.ensure_runtime(provider, Some(&installed.id))?;
        resources.validate_installation(&installation)?;
        resources.verify_permissions(state, lock, &installation)
    }

    fn check_source_project(&self, project: &str, category: &str) -> devdesk_domain::Result<()> {
        self.workspace
            .upgrade()
            .ok_or_else(|| err("runtime_unavailable", "项目已关闭"))?
            .check_source_project(project, category)
    }

    fn check_delivery_candidate(
        &self,
        engine: &devdesk_core::Engine,
        owner: &str,
        revision: &str,
    ) -> devdesk_domain::Result<()> {
        self.delivery_checkpoint_report(engine, owner, revision)
            .map(|_| ())
    }

    fn delivery_checkpoint_report(
        &self,
        engine: &devdesk_core::Engine,
        owner: &str,
        revision: &str,
    ) -> devdesk_domain::Result<Option<Value>> {
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "交付上下文已关闭"))?;
        handoff::check_candidate(&workspace, engine, owner, revision)
    }

    fn workflow_completion_reads(
        &self,
        engine: &devdesk_core::Engine,
        root: &devdesk_core::extension_runtime::WorkflowHeaderFacts,
    ) -> devdesk_domain::Result<Vec<ResourceVersion>> {
        release::lifecycle::completion(engine, root)
    }

    fn step_context(
        &self,
        engine: &devdesk_core::Engine,
        root: &str,
    ) -> devdesk_domain::Result<Option<Value>> {
        handoff::reviews::step_context(engine, root)
    }

    fn step_facts(
        &self,
        engine: &devdesk_core::Engine,
        root: &devdesk_core::extension_runtime::WorkflowHeaderFacts,
        step: &devdesk_domain::StepDefinition,
    ) -> devdesk_domain::Result<Option<Value>> {
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        release::opinion::step_facts(&workspace, engine, root, step)
    }

    fn result_facts(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> devdesk_domain::Result<Option<Value>> {
        release::lifecycle::result_facts(engine, resources)
    }

    fn input_facts(
        &self,
        _engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> devdesk_domain::Result<Option<Value>> {
        Ok(release::lifecycle::input_facts(resources))
    }

    fn step_verdict(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> devdesk_domain::Result<Option<Value>> {
        release::handover::verdict(engine, resources)
    }

    fn workflow_service_status(
        &self,
        engine: &devdesk_core::Engine,
        root: &devdesk_core::extension_runtime::WorkflowHeaderFacts,
    ) -> devdesk_domain::Result<Option<Value>> {
        release::controller_status(engine, root)
    }

    fn workflow_service_update(
        &self,
        engine: &devdesk_core::Engine,
        root: &str,
        observed: &Value,
    ) -> devdesk_domain::Result<Option<ResourceVersion>> {
        release::controller_update(engine, root, observed)
    }

    fn workflow_service_catalog(
        &self,
        root: &devdesk_core::extension_runtime::WorkflowHeaderFacts,
        request: &Value,
    ) -> devdesk_domain::Result<Value> {
        let w = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        crate::services::controller::catalog(&w, root, request)
    }

    fn confirmation_reads(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
        payload: &Value,
    ) -> devdesk_domain::Result<Vec<ResourceVersion>> {
        if resources.instance.plan.document.steps.iter().any(|s| {
            s.key == resources.execution.step
                && s.tags.iter().any(|t| t == "delivery:verified-inputs")
        }) {
            let workspace = self
                .workspace
                .upgrade()
                .ok_or_else(|| err("storage", "交付上下文已关闭"))?;
            handoff::plan::preconfirm(&workspace, engine, resources)?;
        }
        if !resources.instance.plan.document.steps.iter().any(|s| {
            s.key == resources.execution.step
                && s.tags.iter().any(|t| t.starts_with("required-decision:"))
        }) {
            return Ok(Vec::new());
        }
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "发布上下文已关闭"))?;
        release::preconfirm(&workspace, engine, resources, payload)
    }

    fn acceptance_opinion(
        &self,
        engine: &devdesk_core::Engine,
        instance: &str,
        execution: &str,
        fresh: bool,
    ) -> devdesk_domain::Result<Option<Value>> {
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        if fresh {
            release::opinion::current(&workspace, engine, instance, execution)
        } else {
            release::opinion::repeated(&workspace, engine, instance, execution)
        }
    }

    fn service_caller(
        &self,
        _engine: &devdesk_core::Engine,
        root: &devdesk_core::extension_runtime::WorkflowHeaderFacts,
    ) -> devdesk_domain::Result<Option<devdesk_domain::GrantOrigin>> {
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        crate::services::approval::caller(&workspace, &root.instance.owner_id)
    }

    fn allows_silent_approval(&self) -> bool {
        crate::services::approval::rehearsal()
    }

    fn approval_grant_origin(
        &self,
        _engine: &devdesk_core::Engine,
        origin: &devdesk_domain::GrantOrigin,
    ) -> devdesk_domain::Result<Option<devdesk_domain::ApprovalGrant>> {
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        workspace.require_listed_project(&origin.project_id)?;
        workspace
            .project_engine(Some(&origin.project_id))?
            .effective_approval_grant(&origin.root_instance_id)
    }

    fn blocked_decision_producer(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        let workspace = self.workspace.upgrade()?;
        release::failed_trial_producer(&workspace, engine, resources)
    }

    fn confirmation_block_reason(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        let workspace = self.workspace.upgrade()?;
        release::confirmation_block_reason(&workspace, engine, resources)
    }

    fn rework_block_reason(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> devdesk_domain::Result<Option<String>> {
        release::rework_block_reason(engine, resources)
    }

    fn step_external_block_reason(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        let workspace = self.workspace.upgrade()?;
        release::step_external_block_reason(&workspace, engine, resources)
    }

    fn step_external_block_details(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> Option<Value> {
        let workspace = self.workspace.upgrade()?;
        release::step_external_block_details(&workspace, engine, resources)
    }

    fn prepare_delivery_lint(
        &self,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
        delivery_ref: &str,
        value: &Value,
    ) -> devdesk_domain::Result<(Option<Value>, Vec<String>)> {
        release::lifecycle::prepare_delivery_lint(resources, delivery_ref, value)
    }

    fn validate_delivery_port(
        &self,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
        port: &str,
        value: &Value,
    ) -> devdesk_domain::Result<()> {
        release::lifecycle::validate_delivery_port(resources, port, value)?;
        if port != "result" || !release::handover::answering(resources) {
            return Ok(());
        }
        let workspace = self
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))?;
        let engine = workspace.project_engine(Some(&resources.instance.project_id))?;
        release::handover::check_report(&engine, resources, value)
    }

    fn lint_delivery(
        &self,
        engine: &devdesk_core::Engine,
        resources: &devdesk_core::extension_runtime::WorkflowResources,
        delivery_ref: &str,
        value: &Value,
    ) -> devdesk_domain::Result<Vec<String>> {
        release::lifecycle::lint_delivery(engine, resources, delivery_ref, value)
    }

    fn project_service_receipt_key(
        &self,
        request: &devdesk_core::PlatformToolRequest,
    ) -> Option<ResourceKey> {
        release::build_receipt_key(request)
    }

    fn project_service_refused(
        &self,
        engine: &devdesk_core::Engine,
        request: &devdesk_core::PlatformToolRequest,
        error: &devdesk_domain::Error,
    ) -> devdesk_domain::Result<bool> {
        match request.definition.handler_id() {
            "material.process" => crate::material_processor::left_nothing(engine, request),
            // Both read the arguments, then write their ticket in one commit.
            "workflow.delegation.offer" | "workflow.delegation.withdraw" => {
                Ok(error.code == "invalid_params")
            }
            _ => Ok(false),
        }
    }

    fn local_computation_fingerprint(
        &self,
        request: &devdesk_core::PlatformToolRequest,
    ) -> Option<String> {
        crate::material_processor::recovery_fingerprint(request)
    }

    fn project_service(
        &self,
        engine: &devdesk_core::Engine,
        request: &devdesk_core::PlatformToolRequest,
    ) -> devdesk_domain::Result<Value> {
        let handler = request.definition.handler_id();
        let run = PROJECT_SERVICES
            .iter()
            .find(|(id, _)| *id == handler)
            .map(|(_, run)| *run)
            .ok_or_else(|| err("unsupported", "项目服务未注册"))?;
        run(self, engine, request)
    }
    fn read(&self, project: &str, handler: &str, input: Value) -> devdesk_domain::Result<Value> {
        self.packages
            .read_for_project(project, handler, input, &self.store)
    }

    fn has_hook(&self, project: &str, group: &str, hook: &str) -> devdesk_domain::Result<bool> {
        self.packages.has_hook(project, group, hook)
    }

    fn project_package_revision(
        &self,
        project: &str,
    ) -> devdesk_domain::Result<Option<(String, u64)>> {
        self.packages.project_package_revision(project)
    }
    fn extension_enabled(&self, project: &str, group: &str) -> devdesk_domain::Result<bool> {
        self.packages.extension_enabled(project, group)
    }

    fn project_default(&self, project: &str, key: &str) -> devdesk_domain::Result<Option<Value>> {
        self.packages.project_default(project, key)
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

    fn workflow_binding(
        &self,
        project: &str,
        type_ref: &str,
        workflow_ref: &str,
    ) -> devdesk_domain::Result<Option<devdesk_core::DomainWorkflowBinding>> {
        self.packages
            .workflow_binding(project, type_ref, workflow_ref)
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

/// Makes the sandboxes among those sources selectable: without permissions nothing runs in them.
pub(super) fn permit_extension_sandboxes(
    engine: &devdesk_core::Engine,
) -> devdesk_domain::Result<()> {
    engine.initialize_permission_bindings(|state| {
        devdesk_core::extension_sandbox_permissions(
            state,
            &devdesk_adapters::permission_profiles::permission_contract,
        )
    })
}

pub(super) fn method(name: &str) -> bool {
    name.starts_with("domain.")
        || name.starts_with("workflow.delegation.")
        || name == "query.workflow_release"
        || name == "workflow.release.feedback"
        || name == "workflow.release.holdout"
        || name == "workflow.release.reconcile"
        || name == "workflow.release.withdraw"
        || name == "query.workflow_delegation"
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

fn configured_start_key(
    digest: &str,
    command: &str,
    (project, entity, revision): (&str, &str, u64),
    (expected_configuration, mode_override): (Option<&str>, Option<&str>),
    (inputs, rule_handoff): (&Value, Option<&Value>),
) -> (String, String) {
    let identity = devdesk_domain::configuration_hash(&(digest, command));
    let fingerprint = devdesk_domain::configuration_hash(&(
        "domain-configured-start/v1",
        project,
        entity,
        revision,
        expected_configuration,
        inputs,
        rule_handoff,
    ));
    let fingerprint = match mode_override {
        Some(mode) => devdesk_domain::configuration_hash(&(fingerprint, mode)),
        None => fingerprint,
    };
    (format!("domain-configured-start:{identity}"), fingerprint)
}

fn start_configured_domain_work(
    workspace: &Workspace,
    packages: &DomainPackages,
    (domain_id, epoch): (Option<&str>, u64),
    (project, entity, revision): (&str, &str, u64),
    (command, context): (&str, InvocationContext),
    (expected_configuration, mode_override): (Option<&str>, Option<&str>),
    (inputs, rule_handoff): (Value, Option<&Value>),
) -> devdesk_domain::Result<Value> {
    let digest = packages.with_project(project, epoch, |digest| Ok(digest.to_owned()))?;
    let engine = workspace.project_engine(Some(project))?;
    let (command_id, fingerprint) = configured_start_key(
        &digest,
        command,
        (project, entity, revision),
        (expected_configuration, mode_override),
        (&inputs, rule_handoff),
    );
    let result = |record: &Value| json!({"project_id":project,"execution_id":record["id"],"owner_id":entity});
    if let Some(receipt) = engine.store.replay_commit(&command_id, &fingerprint)? {
        return Ok(result(
            &engine.store.restore_runtime_record(&receipt.result)?,
        ));
    }
    engine.ensure_project_configuration()?;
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
    let mode = mode_override
        .or_else(|| configuration["data"]["orchestration"]["mode"].as_str())
        .filter(|mode| matches!(*mode, "manual" | "rust" | "agent-workflow" | "agent-auto"))
        .ok_or_else(|| {
            err(
                "work_configuration_required",
                "当前执行配置没有有效的调度模式",
            )
        })?;
    let fallback_workflow =
        if configuration["data"]["workflow_ref"].is_null() && mode == "agent-auto" {
            packages
                .defaults_at(domain_id, epoch)?
                .and_then(|d| d["workflow_ref"].as_str().map(str::to_owned))
        } else {
            None
        };
    let reference = configuration["data"]["workflow_ref"]
        .as_str()
        .or(fallback_workflow.as_deref())
        .ok_or_else(|| {
            err(
                "work_configuration_required",
                "当前执行配置没有声明入口 Workflow",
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
            (package_reference, Some(mode), Some(project)),
            |package| {
                let binding = package.entity_bindings.get(kind).ok_or_else(|| {
                    err(
                        "work_configuration_required",
                        "当前配置的 Workflow 未获此工作类型授权",
                    )
                })?;
                engine.adopt_domain_sources(package.sources)?;
                let mut payload = json!({"workflow_ref":reference,"orchestration":{"mode":mode},
                    "work_configuration_ref":id,"inputs":inputs});
                if let Some(link) = rule_handoff {
                    payload["rule_handoff"] = link.clone();
                }
                let started = engine.start_domain_workflow_in_context(
                    &Command {
                        command_id,
                        target: Some(entity.into()),
                        expected_revision: Some(revision),
                        payload,
                    },
                    binding,
                    Some(&fingerprint),
                    &context,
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

pub(super) fn dispatch(
    app: &App,
    name: &str,
    params: Value,
    origin: workspace::RequestOrigin<'_>,
) -> devdesk_domain::Result<Value> {
    dispatch_inner(app, name, params, origin, None)
}

fn dispatch_inner(
    app: &App,
    name: &str,
    params: Value,
    origin: workspace::RequestOrigin<'_>,
    release: Option<&str>,
) -> devdesk_domain::Result<Value> {
    let workspace = app.workspace()?;
    if name != "domain.project.remove"
        && let Some(project) = params["project_id"].as_str()
    {
        workspace.require_listed_project(project)?;
    }
    if name == "query.workflow_release" {
        return release::query(&workspace, &params);
    }
    if name == "workflow.release.feedback" {
        return release::feedback::submit(app, &workspace, &params, origin);
    }
    if name == "workflow.release.holdout" {
        let project = params["project_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "留验需要明确接入项目"))?;
        let epoch = params["domain_epoch"].as_u64();
        return workspace.with_public_project(Some(project), epoch, |_| {
            workspace
                .domain_packages()?
                .require_project_admission(project, false)?;
            release::holdout::submit(&workspace, &params, origin)
        });
    }
    if name == "workflow.release.withdraw" {
        let project = params["project_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "撤回签署需要明确项目"))?;
        let root = params["root"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "撤回需要指定原执行"))?;
        let _guard = release::decisions::guard(root)?;
        return workspace.with_public_project(
            Some(project),
            params["domain_epoch"].as_u64(),
            |_| {
                workspace
                    .domain_packages()?
                    .require_project_admission(project, false)?;
                release::decisions::withdraw(&workspace, &params, origin)
            },
        );
    }
    if name == "workflow.release.reconcile" {
        return release::reconcile(&workspace, &params, origin);
    }
    if name.starts_with("workflow.delegation.") || name == "query.workflow_delegation" {
        return delegation::dispatch(&workspace, name, &params, origin);
    }
    let run = |method: &str, payload: Value| {
        workspace
            .dispatch_rpc_with_receipt(method, payload, None, origin)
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
        "query.domain.active" => {
            let bodies = match params.get("source_bodies") {
                None => true,
                Some(Value::Bool(value)) => *value,
                _ => return Err(err("invalid_params", "source_bodies 必须为布尔值")),
            };
            packages.directory(domain_id, bodies)
        }
        "query.domain.l1_catalog" => {
            let include_runtime = match params.get("include_runtime") {
                None => true,
                Some(Value::Bool(value)) => *value,
                _ => return Err(err("invalid_params", "include_runtime 必须为布尔值")),
            };
            Ok(l1::catalog(include_runtime))
        }
        "query.domain.sandbox" => domain_sandbox::issue(app, packages, &params),
        "domain.sandbox.release" => domain_sandbox::release(app, text("bridge_token")?),
        "query.domain.extension_targets" => {
            packages.check_epoch_for(domain_id, epoch()?)?;
            packages.extension_targets(
                domain_id.unwrap_or_default(),
                params["target_digest"].as_str(),
            )
        }
        "query.domain.installed" => packages.installed(),
        preflight::RPC => preflight::dispatch(&workspace, packages, &params, epoch()?),
        "query.domain.preflight" => {
            let project = text("project_id")?;
            packages.with_project(project, epoch()?, |_| {
                let engine = workspace.project_engine(Some(project))?;
                preflight::stored(&engine, text("entity_id")?)
            })
        }
        "query.domain.services" => services_overview(&workspace, packages),
        "query.domain.service_stats" => service_stats(&workspace, packages, &params),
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
                let target_digest = digest()?;
                if uninstall
                    && !force
                    && let Some(request_id) =
                        crate::services::digest_in_use(&workspace, target_digest)?
                {
                    return Err(err(
                        "domain_busy",
                        format!(
                            "仍有在途领域服务请求（{request_id}）依赖此版本领域包，请先完成或取消该请求后再卸载"
                        ),
                    ));
                }
                packages.deactivate(target_digest, epoch()?, uninstall, quiescent)?
            };
            let discovered = if name == "domain.activate" {
                workspace.discover_domain_projects(None, epoch)
            } else {
                Ok(())
            };
            publish(app, epoch);
            discovered?;
            if name == "domain.activate" {
                crate::services::carry_over(&workspace)?;
            }
            packages.status_for(domain_id)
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
                    packages.require_admission(resolved_domain, None, release)?;
                    let mut payload = json!({"title":title});
                    if let Some(input) = params.get("rsi") {
                        let prefs: devdesk_domain::RsiPreferences =
                            serde_json::from_value(input.clone())
                                .map_err(|e| err("invalid_params", e.to_string()))?;
                        payload["rsi"] = json!(prefs);
                    }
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
                    let fingerprint = if let Some(prefs) = payload.get("rsi") {
                        devdesk_domain::configuration_hash(&(fingerprint, prefs))
                    } else {
                        fingerprint
                    };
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
                            origin,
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
                packages.require_project_admission(project, false)?;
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
            let mode = params.get("mode").map(|_| text("mode")).transpose()?;
            if mode.is_some_and(|mode| {
                !matches!(mode, "manual" | "rust" | "agent-workflow" | "agent-auto")
            }) {
                return Err(err(
                    "invalid_params",
                    "领域工作流需要 manual、rust、agent-workflow 或 agent-auto 模式",
                ));
            }
            let inputs = params.get("inputs").cloned().unwrap_or(json!({}));
            if !inputs.is_object() {
                return Err(err("invalid_params", "工作流输入必须是 JSON 对象"));
            }
            if params.get("project_id").is_some()
                && params.get("entity_id").is_none()
                && params.get("workflow_ref").is_none()
            {
                let project = text("project_id")?;
                let goal = text("user_request")?.trim();
                if goal.is_empty()
                    || mode.is_some_and(|m| m != "agent-auto")
                    || configuration.is_some()
                    || inputs != json!({})
                    || params.get("standard_ref").is_some()
                {
                    return Err(err(
                        "invalid_params",
                        "目标入口只接受项目目标，沿用已保存的配置",
                    ));
                }
                let revision = params["expected_revision"]
                    .as_u64()
                    .ok_or_else(|| err("invalid_params", "缺少项目原修订"))?;
                return packages.with_goal(project,domain_id,epoch()?, |digest,sources,defaults|{
                    workspace.project_engine(Some(project))?.adopt_domain_sources(sources)?;
                    let identity=devdesk_domain::configuration_hash(&(digest,project,command));
                    let mut payload=json!({"user_request":goal, "orchestration":{"mode":"agent-auto"},
                        "orchestrator_role_ref":defaults["orchestrator_role_ref"],
                        "role_agent_bindings":defaults["role_agent_bindings"]});
                    if let Some(rules)=params.get("rule_handoff"){payload["rule_handoff"]=rules.clone();}
                    let result=run("workflow.start", json!({"project_id":project,"target":project,
                        "command_id":format!("domain-goal:{identity}"),"expected_revision":revision,"payload":payload}))?;
                    Ok(json!({"project_id":project,"execution_id":result["id"],"planning":result["data"]["status"]=="planning","digest":digest}))
                });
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
                return start_configured_domain_work(
                    &workspace,
                    packages,
                    (domain_id, epoch()?),
                    owner,
                    (command, origin.context(Some(owner.0.into()))?),
                    (configuration, mode),
                    (inputs, params.get("rule_handoff")),
                );
            }
            if params.get("rule_handoff").is_some() {
                return Err(err("invalid_params", "交接规则请使用项目已保存的执行规范"));
            }
            let reference = text("workflow_ref")?;
            if configuration.is_some() && owner.is_none() {
                return Err(err("invalid_params", "执行配置需要所属项目和工作对象"));
            }
            // Owned work resolves its saved selection inside the same catalog read as launch.
            // For standalone workflows validate the release choice before creating a project.
            let release;
            let mode = if mode.is_none() && owner.is_none() {
                let defaults = packages.defaults_at(domain_id, epoch()?)?;
                release =
                    match defaults.as_ref().and_then(|v| v.get("orchestration")) {
                        Some(value) => serde_json::from_value::<
                            devdesk_domain::OrchestrationSelection,
                        >(value.clone())
                        .map_err(|_| err("invalid_configuration", "领域包默认调度模式无效"))?,
                        None => devdesk_domain::OrchestrationSelection::default(),
                    };
                release.validate()?;
                Some(release.mode.as_str())
            } else {
                mode
            };
            packages.with_workflow(domain_id, epoch()?, (reference, mode, owner.map(|owner| owner.0)), |package| {
                let identity = devdesk_domain::configuration_hash(&(package.digest, command));
                let mut payload = json!({"workflow_ref":reference,
                    "role_agent_bindings":package.role_agent_bindings,"inputs":inputs});
                if let Some(mode) = mode {
                    payload["orchestration"] = json!({"mode":mode});
                }
                if mode==Some("agent-auto") && owner.is_none(){
                    payload["user_request"]=json!(text("user_request")?);
                }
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
                    let result = engine.start_domain_workflow_in_context(&Command {
                        command_id: format!("domain-entity-start:{identity}"),
                        target: Some(entity.into()), expected_revision: Some(revision), payload,
                    }, binding,None,&origin.context(Some(project.into()))?)?;
                    return Ok(json!({"project_id":project,"execution_id":result["id"],"owner_id":entity,"planning":result["data"]["status"]=="planning"}));
                }
                if !package.entity_bindings.is_empty() {
                    return Err(err("invalid_params", "此工作流需要包声明的领域对象作为归属"));
                }
                let created = workspace.create_project(origin,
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
                |digest, relations, index, artifact_fields, schema| {
                    packages.require_project_admission(project, true)?;
                    let mut payload = json!({
                        "type_ref":reference, "data":data,
                        "relations":params.get("relations").cloned().unwrap_or_else(|| json!({})),
                        "index": index,
                        "artifact_fields": artifact_fields,
                    });
                    if let Some(lifecycle) = schema.get("x-devdesk-lifecycle") {
                        payload["lifecycle"] = lifecycle.clone();
                    }
                    if let Some(field) = schema.get("x-devdesk-material-list") {
                        payload["material_list"] = field.clone();
                    }
                    if schema["x-devdesk-delegated-origin"] == true {
                        // Only the receiver's trusted hand-off path may supply this origin.
                        payload["public_origin"] = Value::Bool(true);
                    }
                    for field in [
                        "require_unstarted",
                        "workflow_inputs",
                        "expected_event_cursor",
                    ] {
                        if let Some(value) = params.get(field) {
                            payload[field] = value.clone();
                        }
                    }
                    let engine = workspace.project_engine(Some(project))?;
                    let written = engine.write_domain_entity(
                        digest,
                        relations,
                        &Command {
                            command_id: command_id.into(),
                            target: Some(id.into()),
                            expected_revision: Some(expected),
                            payload,
                        },
                        &origin.context(Some(project.into()))?,
                    )?;
                    if data["kind"] == "workflow.delegation.authorization"
                        && let Some(root) = data["root"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        delegation::emit_delegation_wakeup_event(
                            &engine,
                            root,
                            &format!("authorized:{id}"),
                            json!({
                                "kind": "delegation.authorized",
                                "confirmation": id,
                                "destination": data["destination"],
                                "environment": data["environment"],
                                "scope": data["scope"],
                            }),
                        );
                    }
                    Ok(written)
                },
            )
        }
        "domain.entity.purge" if params.get("request_id").is_some() => {
            command_identity(&params)?;
            let context = origin.context(Some(text("project_id")?.into()))?;
            let identity = context
                .operator_identity()
                .filter(|id| id.grant.is_none())
                .ok_or_else(|| err("permission_denied", "只有工作台操作员可以删除接入请求"))?;
            services::purge(&workspace, &params, &identity.subject_id)
        }
        "domain.entity.purge" if params.get("root_instance_id").is_some() => {
            let project = text("project_id")?;
            let root = text("root_instance_id")?;
            let revision = params["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少执行记录修订"))?;
            command_identity(&params)?;
            let context = origin.context(Some(project.to_owned()))?;
            if !context
                .operator_identity()
                .is_some_and(|identity| identity.grant.is_none())
            {
                return Err(err("permission_denied", "只有工作台操作员可以永久删除工作"));
            }
            if params.get("entity_id").is_some() || params.get("child_relation").is_some() {
                return Err(err("invalid_params", "不能同时指定执行记录和领域对象"));
            }
            let (domain, current) = packages
                .project_binding(project)?
                .ok_or_else(|| err("domain_inactive", "项目所属领域不可用"))?;
            let epoch = params
                .get("domain_epoch")
                .or_else(|| params.get("epoch"))
                .and_then(Value::as_u64)
                .ok_or_else(|| err("invalid_params", "缺少活动领域代次"))?;
            if domain_id != Some(domain.as_str()) || current != epoch {
                return Err(err(
                    "revision_conflict",
                    "项目所属领域已变化，请刷新工作列表",
                ));
            }
            packages.with_work_purge(project, epoch, None, |optional_relations| {
                workspace
                    .project_engine(Some(project))?
                    .store
                    .purge_domain_work(
                        &json!({"id":root,"revision":revision,"by_root":true,"optional_relations":optional_relations}),
                        &|plan| workspace.purge_local_work(project, plan),
                    )
            })
        }
        "domain.entity.delete" | "domain.entity.purge" => {
            let project = text("project_id")?;
            let id = entity()?;
            let expected = params["expected_revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少领域对象原修订"))?;
            if name == "domain.entity.purge" {
                if params.get("expected_event_cursor").is_some() {
                    return Err(err("invalid_params", "工作清理不支持对象列表快照"));
                }
                command_identity(&params)?;
                let parent = text("type_ref")?;
                let child = text("child_type_ref")?;
                let relation = text("child_relation")?;
                return packages.with_work_purge(project, epoch()?, Some((parent, child, relation)), |optional_relations| {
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
                payload: params
                    .get("expected_event_cursor")
                    .map(|cursor| json!({"expected_event_cursor":cursor}))
                    .unwrap_or(Value::Null),
            };
            packages.with_project(project, epoch()?, |digest| {
                packages.require_project_admission(project, false)?;
                workspace
                    .project_engine(Some(project))?
                    .delete_domain_entity(digest, &command, &origin.context(Some(project.into()))?)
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
                    dispatch(app, &method, Value::Object(input), origin)
                }
                _ => {
                    input.insert("domain_epoch".into(), json!(epoch));
                    workspace
                        .dispatch_contribution_read(&method, Value::Object(input))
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
                _ => return Err(err("invalid_params", "after 需要是上一页返回的 next_after")),
            };
            let limit = params["limit"].as_u64().unwrap_or(50);
            let filter: Option<devdesk_core::EntityFilter> =
                serde_json::from_value(params["filter"].clone())
                    .map_err(|error| err("invalid_params", error.to_string()))?;
            packages.entities(
                project,
                epoch()?,
                &types,
                filter,
                |digest, active_epoch, filter| {
                    let engine = workspace.project_engine(Some(project))?;
                    let query = devdesk_core::EntityQuery {
                        types: types.clone(),
                        after: after.map(str::to_owned),
                        limit: usize::try_from(limit).unwrap_or(usize::MAX),
                    };
                    let filtered = filter.is_some();
                    let mut result = engine.domain_entities_at(
                        query,
                        filter.unwrap_or_default(),
                        digest,
                        active_epoch,
                    )?;
                    if filtered {
                        result["filter_applied"] = json!(true);
                    }
                    Ok(result)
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
    workspace: Arc<Workspace>,
    pinned: Option<u64>,
) -> impl Future<Output = ()> + use<> {
    let mut updates = app.domain_epoch.subscribe();
    async move {
        let Some(epoch) = pinned else {
            return std::future::pending().await;
        };
        loop {
            updates.borrow_and_update();
            // The watch value belongs to the whole directory. A project is
            // pinned to its own domain, which can survive another activation.
            let active = workspace
                .domain_packages()
                .and_then(|packages| {
                    let enabled = packages.enabled_domain_epochs()?;
                    if enabled.is_empty() {
                        return Ok(packages.epoch()? == epoch);
                    }
                    Ok(enabled.iter().any(|(_, generation)| *generation == epoch))
                })
                .unwrap_or(false);
            if !active || updates.changed().await.is_err() {
                return;
            }
        }
    }
}

pub(super) async fn events(
    State(app): State<Arc<App>>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let load = app.clone();
    let current = tokio::task::spawn_blocking(move || {
        load.workspace()
            .and_then(|workspace| workspace.domain_packages()?.epoch())
    })
    .await;
    match current {
        Ok(Ok(epoch)) => publish(&app, epoch),
        Ok(Err(error)) if error.code == "setup_required" => {}
        Ok(Err(error)) => {
            return (StatusCode::SERVICE_UNAVAILABLE, Json(failure(error))).into_response();
        }
        Err(error) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(failure(err("internal", error.to_string()))),
            )
                .into_response();
        }
    }
    if query.get("tail").is_some_and(|value| value == "true")
        && let Ok(workspace) = app.workspace()
    {
        let result = (|| {
            let (scope, engine) = workspace.event_engine(None)?;
            let hub = workspace.event_hub(&scope, engine)?;
            let clock = workspace.event_configuration_clock(None)?;
            Ok((scope, hub, clock))
        })();
        return match result {
            Ok((scope, hub, clock)) => {
                let cursor = event_hub::resume_cursor(&headers, &query, &scope);
                event_hub::events(app, hub, cursor, Some(clock), std::future::pending(), true)
            }
            Err(error) => (StatusCode::CONFLICT, Json(failure(error))).into_response(),
        };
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
        let payload = tokio::task::spawn_blocking(move || match snapshot_app.workspace() {
            Ok(workspace) => workspace.domain_packages()?.events_snapshot(),
            Err(error) if error.code == "setup_required" => {
                Ok(json!({"epoch": epoch, "domains": []}))
            }
            Err(error) => Err(error),
        })
        .await
        .ok()?
        .ok()?;
        // A failed registry read closes the stream. The next subscription must
        // recover from the authoritative registry before announcing any domains.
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

/// Runs one kernel handler the core routes to the Host's project service.
type ProjectService = fn(
    &ProjectReader,
    &devdesk_core::Engine,
    &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value>;

/// The kernel handlers the Host serves as project services, by handler id. Their contracts are
/// registered with the core's platform planning, which routes exactly these here.
const PROJECT_SERVICES: &[(&str, ProjectService)] = &[
    ("package.prepare", service_package),
    ("package.release", service_package),
    ("material.process", service_material_process),
    ("workflow.delegation.offer", service_delegation_offer),
    ("query.workflow_delegation", service_delegation_inspect),
    ("workflow.delegation.withdraw", service_delegation_withdraw),
];

fn service_package(
    reader: &ProjectReader,
    engine: &devdesk_core::Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value> {
    let workspace = reader
        .workspace
        .upgrade()
        .ok_or_else(|| err("storage", "发布上下文已关闭"))?;
    release::service(&workspace, engine, request)
}

fn service_material_process(
    _: &ProjectReader,
    engine: &devdesk_core::Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value> {
    crate::material_processor::workflow_process(engine, request)
}

fn service_delegation_withdraw(
    _: &ProjectReader,
    engine: &devdesk_core::Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value> {
    delegation::withdraw(engine, request)
}

fn service_delegation_inspect(
    _: &ProjectReader,
    engine: &devdesk_core::Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value> {
    delegation::inspect(engine, request)
}

fn service_delegation_offer(
    reader: &ProjectReader,
    engine: &devdesk_core::Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> devdesk_domain::Result<Value> {
    let workspace = || {
        reader
            .workspace
            .upgrade()
            .ok_or_else(|| err("storage", "项目已关闭"))
    };
    let mut resolved = request.clone();
    for p in protocol::registered() {
        if let Some(answer) = p.answer_offer(&workspace, engine, request) {
            return answer;
        }
        // Resolving only reads. A refusal here must not leave a call whose effect
        // is unknown: the step could then never end.
        resolved = p
            .resolve_offer(engine, &resolved)
            .map_err(devdesk_domain::Error::technical_not_applied)?;
    }
    let request = &resolved;
    devdesk_core::workflow_delegation::offer(engine, request, |ticket| {
        let Some(p) = protocol::of_ticket(ticket) else {
            for p in protocol::registered() {
                p.guard_plain_offer(engine, request)?;
            }
            return Ok(None);
        };
        let workspace = workspace()?;
        let approval = p.offer_basis(&workspace, engine, request, ticket)?;
        let mut signed = ticket.clone();
        if let Some(proof) = approval.as_ref() {
            signed["source_basis"] = proof.value.clone();
        }
        delegation::validate_offer(&workspace, engine, &signed)?;
        Ok(approval)
    })
}

#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "engineering_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod multi_domain_tests;

#[cfg(test)]
mod prepared_image_tests;

#[cfg(test)]
mod report_dispatch_tests;

#[cfg(test)]
mod receipt_flow_tests;

#[cfg(all(test, feature = "builtin-engineering"))]
mod package_modes_tests;

/// Every enabled domain's services with their bound projects, named by the
/// project's title where the Host still lists it. Operator-only (frames are
/// refused in the sandbox); `scripts/domain/list-services.py` prints it.
pub(crate) fn services_overview(
    workspace: &Workspace,
    packages: &DomainPackages,
) -> devdesk_domain::Result<Value> {
    let mut overview = packages.services_overview()?;
    for domain in overview["domains"].as_array_mut().into_iter().flatten() {
        for project in domain["projects"].as_array_mut().into_iter().flatten() {
            let id = project["project_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let title = workspace
                .global
                .project(&id)
                .ok()
                .flatten()
                .map(|p| p.title);
            project["title"] = json!(title);
        }
    }
    describe_services(workspace, &mut overview)?;
    Ok(overview)
}

/// Every service as `service.describe` shows it, whether it checks a request before
/// it is accepted, and the projects where outside callers may use it.
fn describe_services(workspace: &Workspace, overview: &mut Value) -> devdesk_domain::Result<()> {
    let published = crate::services::published(workspace)?;
    for domain in overview["domains"].as_array_mut().into_iter().flatten() {
        let digest = domain["package"]["digest"].clone();
        let projects: Vec<String> = domain["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["project_id"].as_str().map(str::to_owned))
            .collect();
        for service in domain["services"].as_array_mut().into_iter().flatten() {
            let contract = service["contract"].take();
            service["preflight"] = json!(preflight::declared(&contract).is_some());
            let mut open = Vec::new();
            for project in &projects {
                if crate::services::is_published(&published, project, service, &digest)? {
                    open.push(project);
                }
            }
            service["published"] = json!(open);
            service["contract"] = crate::services::public_contract(contract);
        }
    }
    Ok(())
}

/// The measured history of one service over the projects of its domain.
fn service_stats(
    workspace: &Workspace,
    packages: &DomainPackages,
    params: &Value,
) -> devdesk_domain::Result<Value> {
    const DEFAULT_WINDOW_DAYS: u64 = 30;
    let window = match params.get("window_days") {
        None => DEFAULT_WINDOW_DAYS,
        Some(days) => days
            .as_u64()
            .filter(|days| (1..=3650).contains(days))
            .ok_or_else(|| err("invalid_params", "window_days 必须是 1 到 3650 的整数"))?,
    };
    let overview = packages.services_overview()?;
    let domain = overview["domains"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["domain"] == params["domain"])
        .ok_or_else(|| err("not_found", "没有启用这个领域"))?;
    let service = domain["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["id"] == params["service"] && s["version"] == params["version"])
        .ok_or_else(|| err("not_found", "当前领域包没有声明此服务"))?;
    let projects: Vec<String> = domain["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["project_id"].as_str().map(str::to_owned))
        .collect();
    crate::services::stats(
        workspace,
        &projects,
        service["id"].as_str().unwrap_or_default(),
        service["version"].as_u64().unwrap_or_default(),
        window,
    )
}
