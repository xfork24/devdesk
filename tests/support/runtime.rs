//! Test-only native port doubles. They never run Git, Docker, a model or a network request.
#![allow(dead_code)]
use devdesk_core::id;
// Support files stay standalone: every includer may pull this in again as its
// own root fixture, so the same file legitimately loads once per module.
#[path = "defaults.rs"]
#[allow(clippy::duplicate_mod)]
mod defaults;
pub use defaults::{DEFAULT_PERMISSION_SANDBOX, fixture_test_configuration};
#[path = "retired_configuration.rs"]
#[allow(clippy::duplicate_mod)]
pub mod retired_configuration;
use defaults::*;
use devdesk_core::{Command, Engine, ports};
use devdesk_domain::*;
use serde_json::json;
use std::sync::Arc;

pub struct IdleHarness;
impl ports::Harness for IdleHarness {
    fn identity(&self) -> String {
        "fixture:native-idle-harness:v1".into()
    }
    fn open_session(&self, r: &ports::SessionStart) -> Result<ports::SessionReceipt> {
        Ok(ports::SessionReceipt {
            external_session: format!("fixture-native-{}", r.session.id),
            container_id: "fixture-container".into(),
            image_digest: r.execution.image_digest.clone(),
            operation_id: r.execution.operation_id.clone(),
        })
    }
    fn dispatch_turn(&self, _: &ports::TurnDispatch) -> Result<()> {
        Ok(())
    }
    fn poll_session(&self, _: &Session) -> Result<Vec<ports::ConversationObservation>> {
        Ok(vec![])
    }
}
#[allow(unexpected_cfgs)]
pub fn adapters() -> ports::ExecutionAdapters {
    #[cfg(any(feature = "builtin-engineering", feature = "test-fixtures"))]
    devdesk_engineering::register();
    ports::ExecutionAdapters::new(Arc::new(IdleHarness))
}
/// Apply the compiler's effective scope, as production Session assembly does.
pub fn set_permissions(binding: &mut RuntimeBinding, permissions: ExecutionPermissions) {
    binding.work_type = permissions.scope.work_type;
    binding.writable_paths = permissions.scope.writable_paths.clone();
    binding.read_only_paths = permissions.scope.read_only_paths.clone();
    binding.tool_policy = if binding.writable_paths.is_empty() {
        ToolPolicy::ReadOnly
    } else if binding.writable_paths == ["."] {
        ToolPolicy::WorkspaceWrite
    } else {
        ToolPolicy::ScopedWrite
    };
    binding.permissions = Some(permissions);
}
/// Explicit queued conversation facts for scheduler/quota tests, without the Host credential preflight.
pub fn queue_conversation(e: &Engine, project: &str) -> (Id, Id) {
    queue_conversation_with(e, project, |_, _| Ok(()))
}
pub fn queue_conversation_with(
    e: &Engine,
    project: &str,
    configure: impl Fn(&ProjectState, &mut RuntimeBinding) -> Result<()>,
) -> (Id, Id) {
    queue_conversation_for_agent(
        e,
        project,
        shipped("software-development.agent-gpt-6-2-sol-analyst"),
        configure,
    )
}
pub fn queue_conversation_for_agent(
    e: &Engine,
    project: &str,
    agent: &str,
    configure: impl Fn(&ProjectState, &mut RuntimeBinding) -> Result<()>,
) -> (Id, Id) {
    if agent.starts_with("software-development.")
        && e.store.snapshot().unwrap().configuration(agent).is_err()
    {
        install_software_domain(e);
    }
    let sid = id();
    let tid = id();
    e.store
        .seed_fixture_state(None, &mut |s| {
            let mut session = Session {
                id: sid.clone(),
                owner_id: if project == GLOBAL_DISCUSSION_NAMESPACE {
                    "global".into()
                } else {
                    project.into()
                },
                agent: agent.into(),
                harness: "fixture-runtime".into(),
                sandbox: "fixture-docker".into(),
                snapshot_id: None,
                instance: None,
                origin: Origin::External,
                project_id: Some(project.into()),
                scope: Some(if project == GLOBAL_DISCUSSION_NAMESPACE {
                    SessionScope::Global
                } else {
                    SessionScope::Project
                }),
                lifecycle: Some(SessionLifecycle::Prepared),
                runtime_binding: Some(RuntimeBinding {
                    model_connection: None,
                    model_profile_digest: None,
                    agent_configuration: None,
                    model_parameters: Default::default(),
                    permissions: None,
                    installation: RuntimeInstallation {
                        recipe_digest: Some("a".repeat(64)),
                        id: "fixture-runtime".into(),
                        key: RuntimeKey {
                            provider: HarnessProvider::Codex,
                            version: "fixture".into(),
                            os: "linux".into(),
                            arch: "aarch64".into(),
                        },
                        artifact: RuntimeArtifact::DockerImage {
                            image_id: format!("sha256:{}", "a".repeat(64)),
                        },
                        source: "explicit native port fixture".into(),
                        license: "test".into(),
                    },
                    adapter_version: "fixture/v1".into(),
                    model: "fixture-model".into(),
                    tool_policy: ToolPolicy::ReadOnly,
                    writable_paths: vec![],
                    read_only_paths: vec![],
                    work_type: WorkType::Discussion,
                    configuration_digest: "a".repeat(64),
                    credential_ref: None,
                }),
                external_session: None,
                predecessor: None,
                revision: 1,
            };
            configure(s, session.runtime_binding.as_mut().unwrap())?;
            s.sessions.push(session);
            s.turns.push(ConversationTurn {
                id: tid.clone(),
                project_id: project.into(),
                session_id: sid.clone(),
                client_message_id: id(),
                input: "Native scheduler fixture".into(),
                input_digest: "b".repeat(64),
                input_snapshot: None,
                code_view: None,
                source_revision: None,
                status: TurnStatus::Queued,
                external_message: None,
                external_turn: None,
                consumed: false,
                cancel_requested: false,
                started: None,
                finished: None,

                revision: 1,
            });
            Ok(json!(null))
        })
        .unwrap();
    (sid, tid)
}

/// Tests explicitly opt into reference configuration; product creation never calls this helper.
pub fn configure_project(e: &Engine, project: &str) {
    let defaults = match e.configuration_defaults(Some(project)) {
        Ok(defaults) if defaults["workflow_ref"].is_string() => defaults,
        _ => {
            install_software_domain(e);
            e.configuration_defaults(Some(project)).unwrap()
        }
    };
    let s = e.store.snapshot().unwrap();
    e.execute("project.configuration.update",Command{command_id:id(),target:Some(project.into()),expected_revision:Some(s.projects.iter().find(|p|p.id==project).unwrap().revision),payload:json!({"orchestration":{"mode":"manual"},"workflow_ref":defaults["workflow_ref"],"role_agent_bindings":defaults["role_agent_bindings"],"harness_permission_ref":defaults["harness_permission_ref"],"sandbox_permission_ref":defaults["sandbox_permission_ref"],"test_configuration":fixture_test_configuration()})}).unwrap();
}

static SOFTWARE_PACKAGE: std::sync::OnceLock<(Vec<ConfigurationRecord>, serde_json::Value)> =
    std::sync::OnceLock::new();

#[allow(unexpected_cfgs)]
pub fn software_package_sources() -> &'static (Vec<ConfigurationRecord>, serde_json::Value) {
    SOFTWARE_PACKAGE.get_or_init(|| {
        #[cfg(any(feature = "builtin-engineering", feature = "test-fixtures"))]
        devdesk_engineering::register();
        devdesk_adapters::domain_packages::package_catalog_sources(include_bytes!(
            "../fixtures/domain-packages/software-development-current.zip"
        ))
        .unwrap()
    })
}

/// Select the Agent actually bound by the frozen ZIP, even if the checkout
/// or the latest Agent in the ZIP has a newer revision.
pub fn packaged_agent_id(role: &str) -> String {
    let (_, defaults) = software_package_sources();
    defaults["role_agent_bindings"][default_role_id(role)]
        .as_str()
        .unwrap_or_else(|| panic!("the package has no default Agent for {role}"))
        .to_owned()
}

/// `identity:revision` of the newest revision the packaged catalog holds of `identity`.
/// Tests name what they use this way, so a revision bump needs no edit in them.
pub fn shipped(identity: &str) -> &'static str {
    let (sources, _) = software_package_sources();
    sources
        .iter()
        .filter(|source| source.definition_id == identity)
        .max_by_key(|source| source.version)
        .map(|source| source.id.as_str())
        .unwrap_or_else(|| panic!("the package ships no {identity}"))
}

/// The same for what the kernel itself ships.
#[allow(dead_code)]
pub fn kernel_shipped(identity: &str) -> String {
    let kernel: serde_json::Value =
        serde_json::from_str(include_str!("../../kernel/core/manifest.json")).unwrap();
    kernel["types"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|files| files.as_array().unwrap())
        .filter_map(|file| {
            let (_, name) = file.as_str()?.rsplit_once('/')?;
            let revision = name.strip_prefix(identity)?.strip_prefix("-v")?;
            revision.strip_suffix(".json")?.parse::<u64>().ok()
        })
        .max()
        .map(|revision| format!("{identity}:{revision}"))
        .unwrap_or_else(|| panic!("the kernel ships no {identity}"))
}

/// Adopt the packaged software-development catalog and its defaults into a direct Engine test.
pub fn install_software_domain(e: &Engine) {
    let (sources, defaults) = software_package_sources();
    e.store
        .seed_fixture_state(None, &mut |s| {
            let mut changed = false;
            for source in sources {
                if s.configuration(&source.id).is_err() {
                    s.governance.push(source.clone());
                    changed = true;
                }
            }
            if changed {
                let generation = s
                    .governance
                    .iter()
                    .find(|r| r.r#type == "template_catalog_state")
                    .and_then(|r| r.data["generation"].as_u64())
                    .unwrap_or(1);
                devdesk_core::register_template_members(s, generation);
            }
            if let Some(state) = s
                .governance
                .iter_mut()
                .find(|r| r.r#type == "template_catalog_state")
                && let Some(entries) = defaults.as_object()
                && let Some(current) = state.data["defaults"].as_object_mut()
            {
                let mut updated = false;
                for (key, value) in entries {
                    if current.get(key) != Some(value) {
                        current.insert(key.clone(), value.clone());
                        updated = true;
                    }
                }
                if updated {
                    state.revision += 1;
                    state.content_hash = content_digest(&state.refs, &state.data);
                }
            }
            Ok(json!(null))
        })
        .unwrap();
}

/// Explicit fixture grants for current built-in targets, through the production v2 command.
pub fn bind_default_permissions(e: &Engine) {
    e.store.seed_fixture_state(None, &mut |s| {
        if s.configuration("fixture-spec:1").is_err() {
            let spec = (
                "spec",
                "fixture-spec",
                References::new(),
                json!({"schema_version":3,"body":"测试场景明确声明的输入、输出和断言；逐项核对类型、值和来源，不作为产品默认规范。","checks":[{"key":"fixture_content","name":"场景内容","instructions":"核对本测试明确声明的字段、预期和实际来源。"}]}),
            );
            let delivery = (
                "delivery_type",
                "fixture-delivery-object",
                References::from([("spec_refs".to_string(), json!(["fixture-spec:1"]))]),
                json!({"format":"json","content_schema":{"type":"object"}}),
            );
            for (kind, identity, refs, data) in [spec, delivery] {
                s.governance.push(SourceDefinition {r#type:kind.into(),identity:identity.into(),revision:1,name:identity.into(),scope:Scope::global(),refs,data}.into_record()?);
            }
        }
        Ok(json!(null))
    }).unwrap();
    let s = e.store.snapshot().unwrap();
    let mut bindings = Vec::new();
    for (kind, id, profile) in [
        (
            PermissionTargetKind::Harness,
            DEFAULT_HARNESS_ID,
            "builtin-permission-harness-full-access:2",
        ),
        (
            PermissionTargetKind::Harness,
            "builtin-harness-dsh-multi-provider:3",
            "builtin-permission-harness-full-access:2",
        ),
        (
            PermissionTargetKind::Harness,
            "builtin-harness-codex-managed:1",
            "builtin-permission-harness-full-access:2",
        ),
        (
            PermissionTargetKind::Sandbox,
            DEFAULT_PERMISSION_SANDBOX,
            "builtin-permission-sandbox-full-access:2",
        ),
    ] {
        if s.configuration(id).is_err() {
            continue;
        }
        let target = permission_target(&s, kind, id).unwrap();
        if active_permission_binding(&s, &target).is_none() {
            bindings.push(json!({"target":target,"permission_revision_id":profile,"expected_revision":0,"enforcement_contract":devdesk_adapters::permission_profiles::permission_contract(&s,&target).unwrap()}));
        }
    }
    if !bindings.is_empty() {
        e.execute(
            "permission.bindings.apply",
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"bindings":bindings}),
            },
        )
        .unwrap();
    }
    install_software_domain(e);
    e.ensure_default_permissions(&devdesk_adapters::permission_profiles::permission_contract)
        .unwrap();
}

/// Explicit session-resource port fixture. It never discovers Docker or credentials.
pub type ResourceFixture<'a> = ConfigurableResources<'a, true, true>;
pub struct ConfigurableResources<'a, const IMAGE: bool, const CREDENTIAL: bool> {
    pub store: &'a dyn ports::ProjectStore,
}
impl<const IMAGE: bool, const CREDENTIAL: bool> ports::SessionResources
    for ConfigurableResources<'_, IMAGE, CREDENTIAL>
{
    fn shared_store(&self) -> &dyn ports::ProjectStore {
        self.store
    }
    fn architecture(&self) -> String {
        "aarch64".into()
    }
    fn prepare_harness(
        &self,
        harness: &ConfigurationRecord,
        resource: &ConfigurationRecord,
    ) -> Result<RuntimeInstallation> {
        let r = devdesk_adapters::compose_execution_recipe(harness, resource)?;
        Ok(RuntimeInstallation {
            id: format!("fixture-{}", r.recipe_digest()),
            key: RuntimeKey {
                provider: r.provider,
                version: r.version.clone(),
                os: "linux".into(),
                arch: "aarch64".into(),
            },
            artifact: RuntimeArtifact::DockerImage {
                image_id: format!("sha256:{}", "a".repeat(64)),
            },
            source: "explicit resource port fixture".into(),
            license: "test".into(),
            recipe_digest: Some(r.recipe_digest()),
        })
    }
    fn compose_recipe(
        &self,
        harness: &ConfigurationRecord,
        resource: &ConfigurationRecord,
    ) -> Result<ExecutionRecipe> {
        devdesk_adapters::compose_execution_recipe(harness, resource)
    }
    fn installations(&self) -> Result<Vec<RuntimeInstallation>> {
        Ok(vec![])
    }
    fn ensure_runtime(
        &self,
        provider: HarnessProvider,
        id: Option<&str>,
    ) -> Result<RuntimeInstallation> {
        let catalog = self.store.configuration_snapshot()?;
        let row = catalog
            .state
            .governance
            .iter()
            .find(|r| {
                r.r#type == "harness_materialization"
                    && r.data["key"]["provider"] == serde_json::json!(provider)
                    && id.is_none_or(|id| r.data["installation_id"] == id)
            })
            .ok_or_else(|| err("fixture", "缺少原物化安装回执"))?;
        serde_json::from_value(json!({"id":row.data["installation_id"],"key":row.data["key"],"artifact":row.data["artifact"],"recipe_digest":row.data["recipe_digest"],"source":"explicit resource port fixture","license":"test"})).map_err(|e|err("fixture",e.to_string()))
    }
    fn runtime_verified(&self, _: &str) -> Result<bool> {
        Ok(IMAGE)
    }
    fn installation_recipe(&self, i: &RuntimeInstallation) -> String {
        i.recipe_digest.clone().unwrap_or_default()
    }
    fn validate_installation(&self, i: &RuntimeInstallation) -> Result<()> {
        devdesk_adapters::permissions::validate_runtime_version(i)
    }
    fn verify_permissions(
        &self,
        s: &ProjectState,
        l: &VersionedPermissionLock,
        i: &RuntimeInstallation,
    ) -> Result<()> {
        devdesk_adapters::permission_profiles::verify_permission_installation(s, l, i)
    }
    fn compile_permissions(
        &self,
        s: &ProjectState,
        l: &VersionedPermissionLock,
        scope: Option<ExecutionScope>,
    ) -> Result<ExecutionPermissions> {
        devdesk_adapters::permission_profiles::compile_permission_profiles(s, l, scope)
    }
    fn adapter_identity(&self, provider: HarnessProvider) -> String {
        devdesk_adapters::harness::managed_adapter_identity(provider)
    }
    fn credential_reference(
        &self,
        _: HarnessProvider,
        _: Option<&ModelConnection>,
        _: &ProjectState,
    ) -> Result<Option<String>> {
        if !CREDENTIAL {
            return Err(err(
                "credential_required",
                "missing isolated fixture credential",
            ));
        }
        Ok(None)
    }
    fn model_profile_digest(
        &self,
        provider: HarnessProvider,
        connection: &ModelConnection,
        model: &str,
        credential_ref: Option<&str>,
    ) -> Result<String> {
        devdesk_adapters::model_providers::bound_profile_digest(
            provider,
            connection,
            model,
            credential_ref,
        )
    }
    fn runtime_digest(&self, a: &Definition, b: &RuntimeBinding) -> Result<String> {
        devdesk_adapters::runtime_digest(a, b)
    }
}
