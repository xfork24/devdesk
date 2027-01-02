#[path = "../../../tests/support/permissions.rs"]
mod permission_fixture;
use devdesk_adapters::{FileArtifacts, SqliteStore};
use devdesk_core::{Command, Engine};
use devdesk_domain::*;
use devdesk_engineering::{ports::TestRequest, *};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::Arc;
#[path = "../../../tests/support/runtime.rs"]
mod runtime;
#[path = "../../../tests/support/schemas.rs"]
mod schemas;
use schemas::SCHEMAS;

fn definition(name: &str) -> String {
    format!("rpc.schema.json#/$defs/{name}")
}
fn round_trip<T: DeserializeOwned + Serialize>(name: &str, input: Value) -> Value {
    SCHEMAS.assert_valid(&definition(name), &input);
    let decoded: T = serde_json::from_value(input).unwrap();
    let output = serde_json::to_value(decoded).unwrap();
    SCHEMAS.assert_valid(&definition(name), &output);
    // Open serde objects may accept unknown fields. Still require the published schema to
    // describe every field that the actual serializer emits, so additions cannot go unnoticed.
    if let Some(properties) =
        SCHEMAS.documents["rpc.schema.json"]["$defs"][name]["properties"].as_object()
    {
        for field in output.as_object().unwrap().keys() {
            assert!(
                properties.contains_key(field),
                "{name}.{field} is undocumented"
            );
        }
    }
    output
}

#[test]
fn all_published_schemas_and_definitions_resolve_offline() {
    for (file, document) in &SCHEMAS.documents {
        jsonschema::meta::validate(document).unwrap_or_else(|error| panic!("{file}: {error}"));
        SCHEMAS.validator(file);
        if let Some(definitions) = document["$defs"].as_object() {
            for name in definitions.keys() {
                SCHEMAS.validator(&format!("{file}#/$defs/{name}"));
            }
        }
    }
}

#[test]
fn template_manifest_rejects_unrecognized_source_categories() {
    let mut manifest: Value =
        serde_json::from_str(include_str!("../../../kernel/core/manifest.json")).unwrap();
    SCHEMAS.assert_valid("template-manifest.schema.json", &manifest);
    manifest["types"]["workfow"] = json!([]);
    assert!(
        !SCHEMAS
            .validator("template-manifest.schema.json")
            .is_valid(&manifest)
    );
}

#[test]
fn time_limits_are_opt_in_and_legacy_budget_serialization_stays_exact() {
    let legacy = json!({"max_turns":8,"timeout_seconds":300,"retry_limit":3});
    assert_eq!(
        round_trip::<ExecutionBudget>("ExecutionBudget", legacy.clone()),
        legacy
    );
    let limits = json!({"version":1,"wall_seconds":3600,"human_wait_seconds":600});
    let mut timed = legacy.clone();
    timed["time_limits"] = limits.clone();
    assert_eq!(
        round_trip::<ExecutionBudget>("ExecutionBudget", timed.clone()),
        timed
    );
    round_trip::<ExecutionTimeLimits>("ExecutionTimeLimits", limits);
    assert_eq!(
        serde_json::to_value(ExecutionBudget::default()).unwrap(),
        json!({"max_turns":8,"timeout_seconds":300,"retry_limit":5})
    );
}

#[test]
fn published_configuration_wrappers_accept_current_builtin_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::open_fixture(dir.path()).unwrap());
    let engine = Engine::new(
        store,
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    engine.bootstrap().unwrap();
    runtime::install_software_domain(&engine);
    let state = engine.store.snapshot().unwrap();
    let mut covered = std::collections::BTreeSet::new();
    for record in &state.governance {
        round_trip::<ConfigurationRecord>("ConfigurationRecord", json!(record));
        let schema = match record.r#type.as_str() {
            "model" => "model.schema.json",
            "tool" => "tool.schema.json",
            "agent" => "agent-composition.schema.json",
            "role" => "role.schema.json",
            "workflow" => "workflow.schema.json",
            "harness" => {
                round_trip::<HarnessDefinition>("HarnessDefinition", record.data.clone());
                continue;
            }
            _ => continue,
        };
        let value = if record.r#type == "agent" {
            json!({"role_ref":reference_value(&record.refs,"role_ref"),"capability_ref":reference_value(&record.refs,"capability_ref")})
        } else {
            record.data.clone()
        };
        SCHEMAS.assert_valid(schema, &value);
        covered.insert(schema);
    }
    assert_eq!(covered.len(), 5);
    for definition in &state.definitions {
        if let Some(profile) = &definition.agent_profile {
            round_trip::<AgentProfile>("AgentProfile", json!(profile));
        }
    }
}

#[test]
fn execution_and_interaction_schemas_match_serde_defaults_and_nested_values() {
    let installation = json!({"id":"runtime-1","key":{"provider":"codex","version":"1.0","os":"linux","arch":"aarch64"},"artifact":{"kind":"docker_image","image_id":format!("sha256:{}","a".repeat(64))},"source":"fixture","license":"test"});
    round_trip::<RuntimeInstallation>("RuntimeInstallation", installation.clone());
    round_trip::<RuntimeRegistration>(
        "RuntimeRegistration",
        json!({"key":installation["key"],"artifact":installation["artifact"],"source":"fixture","license":"test"}),
    );
    round_trip::<RuntimeBinding>(
        "RuntimeBinding",
        json!({"installation":installation,"adapter_version":"fixture/v1","model":"fixture-model","tool_policy":"read_only","work_type":"discussion","configuration_digest":"a".repeat(64)}),
    );
    round_trip::<RuntimeBinding>(
        "RuntimeBinding",
        json!({"installation":installation,"adapter_version":"fixture/v1","model":"fixture-model","model_parameters":{"reasoning_effort":"ultra"},"tool_policy":"read_only","work_type":"discussion","configuration_digest":"a".repeat(64)}),
    );
    round_trip::<AgentProfile>(
        "AgentProfile",
        json!({"role":"analyst","skill_revisions":[]}),
    );
    round_trip::<RuntimeExecution>(
        "RuntimeExecution",
        json!({"id":"execution-1","session_id":"session-1","operation_id":"operation-1","image_digest":"fixture","status":"released","writer_revoked":true}),
    );
    round_trip::<InteractionAnswer>(
        "InteractionAnswer",
        json!({"kind":"user_questions","answers":[{"id":"question-1","selected":["yes"]}],"cancelled":false}),
    );
    let answer = InteractionAnswer::UserQuestions {
        answers: vec![QuestionAnswer {
            id: "question-1".into(),
            selected: vec![],
            custom: None,
        }],
        cancelled: true,
    };
    SCHEMAS.assert_valid(&definition("InteractionAnswer"), &json!(answer));
    for intent in [
        json!(null),
        json!("clarification"),
        json!(["opaque", 1]),
        json!({"provider":"value"}),
    ] {
        round_trip::<InteractionQuestion>(
            "InteractionQuestion",
            json!({"id":"question-1","question":"Continue?","options":[],"intent":intent}),
        );
    }
    round_trip::<AgentInstance>(
        "AgentInstance",
        json!({"agent_revision_id":"agent-1","scope":"global"}),
    );
}

#[test]
fn workflow_contract_matches_host_and_sdk_inputs() {
    let samples: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/configuration/workflow-contract.json"
    ))
    .unwrap();
    let workflow = samples["valid"].clone();
    let doc: WorkflowDefinition = serde_json::from_value(workflow.clone()).unwrap();
    doc.validate().unwrap();
    let saved = round_trip::<WorkflowDefinition>("WorkflowDefinition", workflow.clone());
    assert_eq!(saved["scheduling"]["max_concurrency"], 8);
    let schema = SCHEMAS.validator("workflow.schema.json");
    let apply = |patch: &Value| {
        let mut input = workflow.clone();
        input
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        input
    };
    for patch in samples["accepted"].as_array().unwrap() {
        let document = round_trip::<WorkflowDefinition>("WorkflowDefinition", apply(patch));
        serde_json::from_value::<WorkflowDefinition>(document)
            .unwrap()
            .validate()
            .unwrap();
    }
    let reject = |field: &str, input: Value| {
        assert!(!schema.is_valid(&input), "schema accepted {field}");
        if let Ok(document) = serde_json::from_value::<WorkflowDefinition>(input) {
            assert!(document.validate().is_err(), "Host accepted {field}");
        }
    };
    for (field, patch) in samples["invalid"].as_object().unwrap() {
        reject(field, apply(patch));
    }
    let mut missing = workflow;
    missing.as_object_mut().unwrap().remove("steps");
    reject("missing steps", missing);
}

#[test]
fn test_request_schema_covers_frozen_code_documents_and_execution_instances() {
    let context = RepositoryContext {
        project: "project-1".into(),
        workspace: Workspace {
            repository: "owner/repo".into(),
            path: "/workspace".into(),
            mainline: "main".into(),
        },
        source: CodeLocation {
            owner: "task-1".into(),
            branch: "task".into(),
            worktree: "/workspace/task".into(),
        },
        target: CodeLocation {
            owner: "project-1".into(),
            branch: "main".into(),
            worktree: "/workspace/main".into(),
        },
        origin: Origin::External,
    };
    round_trip::<RepositoryContext>("GitContext", json!(context));
    round_trip::<FrozenCode>(
        "FrozenCode",
        json!({"context":context,"revision":"a".repeat(40)}),
    );
    let recipe = VerificationRecipe {
        command: None,
        preparation: vec![],
        runner: TestRunner::NodeTest,
        files: vec!["tests/example.test.mjs".into()],
        image: format!("sha256:{}", "a".repeat(64)),
        timeout_seconds: 30,
    };
    let document = Document {
        id: "test-1".into(),
        project_id: Some("project-1".into()),
        kind: "test_plan".into(),
        title: "Tests".into(),
        body: "Run native tests".into(),
        version: 1,
        supersedes: None,
        input_refs: vec![],
        origin: Origin::Human,
        artifact_id: None,
    };
    round_trip::<Document>("Document", json!(document));
    let instance = ExecutionInstance {
        id: "instance-1".into(),
        operation_id: "operation-1".into(),
        harness: Harness {
            permission: None,
            id: "harness-1".into(),
            provider: "codex".into(),
            version: "1".into(),
            capabilities: vec![],
            origin: Origin::External,
        },
        sandbox: Sandbox {
            permission: None,
            id: "sandbox-1".into(),
            provider: "docker".into(),
            version: "1".into(),
            platform: "linux".into(),
            image: None,
            network: false,
            origin: Origin::External,
        },
        external_session: None,
        external_environment: None,
        status: Status::Running,
        started: Some(1),
        finished: None,
    };
    round_trip::<ExecutionInstance>("ExecutionInstance", json!(instance));
    let request = TestRequest {
        baseline: None,
        reporter: None,
        expect_assertion_failure: false,
        recipe: Some(recipe.clone()),
        operation_id: "operation-1".into(),
        session_id: Some("session-1".into()),

        candidate: "a".repeat(40),

        environment: "docker".into(),
        origin: Origin::External,

        code: Some(context),
        runtime: Some(instance),
    };
    let mut value = round_trip::<TestRequest>("TestRequest", json!(request));
    value.as_object_mut().unwrap().remove("operation_id");
    assert!(
        !SCHEMAS
            .validator(&definition("TestRequest"))
            .is_valid(&value)
    );
    value["operation_id"] = json!("operation-1");
    value["code"] = json!({});
    assert!(
        !SCHEMAS
            .validator(&definition("TestRequest"))
            .is_valid(&value)
    );
    round_trip::<TestRequest>(
        "TestRequest",
        json!({"operation_id":"operation-1","phase":"green","candidate":"revision","test_definitions":[],"environment":"docker","origin":"external"}),
    );
}

#[test]
fn standalone_permission_contract_matches_rpc_and_preserves_null_rejection() {
    let standalone = &SCHEMAS.documents["permission.schema.json"];
    let rpc = &SCHEMAS.documents["rpc.schema.json"]["$defs"];
    for (name, definition) in standalone["$defs"].as_object().unwrap() {
        assert_eq!(
            definition, &rpc[name],
            "duplicate Permission definition {name}"
        );
    }
    for file in std::fs::read_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../kernel/core/permissions/profiles"
    ))
    .unwrap()
    {
        let value: Value =
            serde_json::from_slice(&std::fs::read(file.unwrap().path()).unwrap()).unwrap();
        // Shipped profiles must declare a document shape this parser understands.
        // The set is a capability declaration, not a pinned version gate.
        assert!(
            value["data"]["schema_version"]
                .as_u64()
                .is_some_and(|v| (1..=2).contains(&v))
        );
        SCHEMAS.assert_valid("permission-profile.schema.json", &value);
        serde_json::from_value::<PermissionProfile>(value)
            .unwrap()
            .normalize()
            .unwrap();
    }
    round_trip::<SandboxIsolation>(
        "SandboxIsolation",
        json!({"read_only_root":true,"executable_tmp":true,"nested_sandbox":false,"backend":"docker","credential_boundary":"private"}),
    );
    let backend: Value =
        serde_json::from_str(include_str!("../../../permissions/backends/manifest.json")).unwrap();
    SCHEMAS.assert_valid("permission-backend.schema.json", &backend);
    let mut invalid = backend;
    invalid["backends"][1]
        .as_object_mut()
        .unwrap()
        .remove("apparmor_profile");
    assert!(
        !SCHEMAS
            .validator("permission-backend.schema.json")
            .is_valid(&invalid)
    );
}

#[test]
fn compiled_native_permissions_match_the_published_execution_contract() {
    let mut state = ProjectState::default();
    devdesk_adapters::seed_factory_configuration(&mut state);
    for provider in [HarnessProvider::Codex, HarnessProvider::Dsh] {
        {
            let permissions = permission_fixture::compile(
                provider,
                ExecutionScope {
                    work_type: WorkType::Discussion,
                    writable_paths: vec![],
                    read_only_paths: vec![],
                },
                PermissionPolicy::full_access(),
            )
            .unwrap();
            round_trip::<ExecutionPermissions>("ExecutionPermissions", json!(permissions));
            round_trip::<PermissionEnforcementPlan>(
                "PermissionEnforcementPlan",
                json!(permissions.enforcement),
            );
            if let Some(options) = permissions.enforcement.native_options {
                round_trip::<NativePermissionOptions>("NativePermissionOptions", json!(options));
            }
        }
    }
}

#[test]
fn host_lifecycle_requests_carry_instance_and_version_preconditions() {
    for (name, mut request) in [
        (
            "SetupRequest",
            json!({"command_id":"setup","instance_id":"instance","expected_revision":0,"path":"dataset"}),
        ),
        (
            "ShutdownRequest",
            json!({"command_id":"stop","instance_id":"instance","expected_revision":2}),
        ),
    ] {
        let validator = SCHEMAS.validator(&format!("host-lifecycle.schema.json#/$defs/{name}"));
        assert!(validator.is_valid(&request));
        request.as_object_mut().unwrap().remove("expected_revision");
        assert!(!validator.is_valid(&request));
        request["expected_revision"] = json!(2);
        request.as_object_mut().unwrap().remove("instance_id");
        assert!(!validator.is_valid(&request));
    }
}

#[test]
fn settings_request_requires_an_explicit_resource_version_envelope() {
    let validator = SCHEMAS.validator("rpc.schema.json#/$defs/SettingsUpdate");
    let valid = json!({"command_id":"settings-1", "preconditions":[{
        "resource":{"kind":"setting","id":"global_concurrency"},"revision":0
    }, {
        "resource":{"kind":"setting","id":"default_project_concurrency"},"revision":0
    }], "payload":{"global_concurrency":7,"default_project_concurrency":8}});
    assert!(validator.is_valid(&valid));
    let mut profile = json!({"command_id":"tuning","preconditions":[{
        "resource":{"kind":"setting","id":"host_tuning"},"revision":0
    }],"payload":{"host_tuning":devdesk_core::settings::HostTuning::default()}});
    assert!(validator.is_valid(&profile));
    profile["payload"]["host_tuning"]["service_slots"] = json!(1001);
    assert!(!validator.is_valid(&profile));
    for invalid in [
        json!({"global_concurrency":7}),
        json!({"command_id":"settings-1","payload":{"global_concurrency":7}}),
        json!({"command_id":"settings-1","preconditions":[],"payload":{"global_concurrency":0}}),
        json!({"command_id":"settings-1","preconditions":[],"payload":{"default_project_concurrency":33}}),
        json!({"command_id":"settings-1","preconditions":[],"payload":{"default_harness":null}}),
    ] {
        assert!(!validator.is_valid(&invalid), "{invalid}");
    }
}

#[test]
fn runtime_registration_requires_command_identity_and_explicit_absence() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    let registration = json!({"key":{"provider":"codex","version":"fixture","os":"linux","arch":"aarch64"},"artifact":{"kind":"docker_image","image_id":format!("sha256:{}","a".repeat(64))},"source":"protocol fixture","license":"test"});
    let valid = json!({"jsonrpc":"2.0","id":1,"method":"runtime.register","params":{"command_id":"register","expected_revision":0,"payload":registration}});
    assert!(validator.is_valid(&valid));
    let mut missing = valid.clone();
    missing["params"]
        .as_object_mut()
        .unwrap()
        .remove("expected_revision");
    assert!(!validator.is_valid(&missing));
    let mut replacement = valid.clone();
    replacement["params"]["expected_revision"] = json!(1);
    assert!(!validator.is_valid(&replacement));
    assert!(!validator.is_valid(
        &json!({"jsonrpc":"2.0","id":1,"method":"runtime.register","params":registration})
    ));
}

#[test]
fn execution_summary_reads_are_scoped_and_driver_selection_requires_both_versions() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    for (method, params) in [
        (
            "query.orchestration_summary",
            json!({"project_id":"project", "root_instance_id":"root"}),
        ),
        (
            "query.orchestration_summary",
            json!({"project_id":"project", "owner_id":"owner", "workspace_only":true,"decision_before":123}),
        ),
        (
            "query.workflow_driver_summary",
            json!({"project_id":"project", "id":"root"}),
        ),
        (
            "query.execution_workspace",
            json!({"project_id":"project","feature_id":"feature","offset":50,"task_offset":100,"limit":50,"connected_only":true,"work_filter":"running"}),
        ),
        (
            "query.workflow_management_summary",
            json!({"project_id":"project","id":"root","child_offset":20}),
        ),
        (
            "query.orchestration_decision",
            json!({"project_id":"project", "id":"decision"}),
        ),
        (
            "workflow.driver.select",
            json!({"project_id":"project", "command_id":"select", "target":"root", "expected_revision":7,"payload":{"mode":"rust", "expected_driver_epoch":0}}),
        ),
    ] {
        let mut request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        assert!(validator.is_valid(&request), "{request}");
        request["params"]
            .as_object_mut()
            .unwrap()
            .remove("project_id");
        assert!(!validator.is_valid(&request), "{request}");
    }
    for params in [
        json!({"project_id":"project", "root_instance_id":"root", "owner_id":"owner"}),
        json!({"project_id":"project", "root_instance_id":"root", "decision_before":0}),
        json!({"project_id":"project", "root_instance_id":"root", "workspace_only":null}),
    ] {
        assert!(!validator.is_valid(
            &json!({"jsonrpc":"2.0","id":1,"method":"query.orchestration_summary","params":params})
        ));
    }
    for params in [
        json!({"project_id":"project", "command_id":"select", "target":"root", "payload":{"mode":"rust", "expected_driver_epoch":0}}),
        json!({"project_id":"project", "command_id":"select", "target":"root", "expected_revision":7,"payload":{"mode":"rust"}}),
    ] {
        assert!(!validator.is_valid(
            &json!({"jsonrpc":"2.0","id":1,"method":"workflow.driver.select","params":params})
        ));
    }
}

#[test]
fn channel_schema_keeps_spend_local_and_requires_opt_in_for_excerpts() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    let valid = |payload: &Value| {
        validator.is_valid(&json!({
            "jsonrpc":"2.0","id":1,"method":"agent.channel.configure",
            "params":{"project_id":"here","target":"local","command_id":"test",
            "expected_revision":1,"payload":payload}
        }))
    };
    let mut grant = json!({"peer_session_id":"other","expires_at":123,
        "budget":{"max_messages":4,"max_bytes":4096,"max_turns":2,"allow_delegation":true,
        "spend":{"currency":"CNY","max_micros":100}}});
    assert!(valid(&grant));
    grant["remote"] = json!({"peer":{"host":"peer","project_id":"there","session_id":"other",
        "agent_instance_id":"worker","agent_revision_id":"worker:1"}});
    assert!(!valid(&grant));
    grant["budget"].as_object_mut().unwrap().remove("spend");
    assert!(valid(&grant));
    let mut joint = grant.clone();
    joint["local_allocation"] = json!({"agent_steps":1,"tool_steps":0,"human_decisions":2});
    assert!(!valid(&joint));
    joint["contract"] = json!({"goal":"review","version":1,"acceptance":"check","deadline":123,
        "deliverables":["review"],"allowed_effects":[]});
    joint["local_spend"] = json!({"currency":"CNY","max_micros":100});
    assert!(valid(&joint));
    joint["local_allocation"]["agent_steps"] = json!(4097);
    assert!(!valid(&joint));
    joint["local_allocation"]["agent_steps"] = json!(1);
    joint.as_object_mut().unwrap().remove("remote");
    assert!(!valid(&joint));
    joint.as_object_mut().unwrap().remove("local_allocation");
    assert!(!valid(&joint));
    grant["remote"]["exports"] = json!([{"excerpt":"summary","source":{
        "project_id":"here","session_id":"local","turn_id":"turn","input_digest":"hash"}}]);
    assert!(!valid(&grant));
    grant["remote"]["allow_excerpts"] = json!(false);
    assert!(!valid(&grant));
    grant["remote"]["allow_excerpts"] = json!(true);
    assert!(valid(&grant));
    grant["rules"] = json!({"session_id":"analyst","digest":"a".repeat(64)});
    assert!(!valid(&grant));
    grant.as_object_mut().unwrap().remove("remote");
    assert!(valid(&grant));
}

#[test]
fn rpc_request_dispatch_validates_the_current_parameter_contracts() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    for method in [
        "workflow.create",
        "execution.retry_cleanup",
        "permission.bindings.apply",
        "permission.source.select",
        "permission.profile.reload",
        "workflow.step.rework",
    ] {
        assert!(
            validator.is_valid(
                &json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"command_id":"command-1"}})
            ),
            "{method}"
        );
        assert!(
            !validator.is_valid(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}})),
            "{method}"
        );
    }
    round_trip::<Command>("Command", json!({"command_id":"command-1"}));
    assert!(validator.is_valid(&json!({"jsonrpc":"2.0","id":1,"method":"query.workspace"})));
    assert!(validator.is_valid(
        &json!({"jsonrpc":"2.0","id":1,"method":"runtime.prepare","params":{"provider":"codex"}})
    ));
    assert!(!validator.is_valid(
        &json!({"jsonrpc":"2.0","id":1,"method":"runtime.prepare","params":{"provider":"sim"}})
    ));
    assert!(!validator.is_valid(&json!({"jsonrpc":"2.0","id":1,"method":"runtime.prepare"})));
}

#[test]
fn immutable_manifests_reject_incomplete_current_shapes() {
    let validator = SCHEMAS.validator("manifest.schema.json");
    for invalid in [
        json!({"schema_version":1}),
        json!({"schema_version":1,"origin":"external","delivery_id":"delivery-1"}),
        json!({"schema_version":1,"snapshot":null,"execution_mode":"live","merge":null,"repository_receipts":[]}),
    ] {
        assert!(!validator.is_valid(&invalid));
    }
}

#[test]
fn test_recipe_schema_rejects_the_same_unsafe_paths_as_the_domain() {
    let automatic = VerificationConfiguration::default();
    automatic.validate().unwrap();
    round_trip::<VerificationConfiguration>("ProjectTestConfiguration", json!(automatic));
    assert!(automatic.regression.is_none());
    for path in [
        "tests/example.test.mjs",
        "tests/nested/test.mjs",
        "a..b.mjs",
    ] {
        let recipe = VerificationRecipe {
            command: None,
            preparation: vec![],
            runner: TestRunner::NodeTest,
            files: vec![path.into()],
            image: format!("sha256:{}", "a".repeat(64)),
            timeout_seconds: 30,
        };
        recipe.validate().unwrap();
        SCHEMAS.assert_valid(&definition("TestRecipe"), &json!(recipe));
    }
    for path in [
        "/absolute.mjs",
        "-option.mjs",
        "../escape.mjs",
        "tests/../escape.mjs",
        "tests/./example.mjs",
        "tests//example.mjs",
        "tests/",
        "tests\\example.mjs",
        "tests/line\nbreak.mjs",
    ] {
        let recipe = VerificationRecipe {
            command: None,
            preparation: vec![],
            runner: TestRunner::NodeTest,
            files: vec![path.into()],
            image: format!("sha256:{}", "a".repeat(64)),
            timeout_seconds: 30,
        };
        assert!(recipe.validate().is_err(), "{path}");
        assert!(
            !SCHEMAS
                .validator(&definition("TestRecipe"))
                .is_valid(&json!(recipe)),
            "{path}"
        );
    }
}

#[test]
fn configuration_schemas_cover_stage_intent_capability_and_standard_snapshot() {
    round_trip::<DefinitionVisibility>(
        "DefinitionVisibility",
        json!({"kind":"projects","project_ids":["one","two"]}),
    );
    round_trip::<HarnessDefinition>(
        "HarnessDefinition",
        json!({"provider":"dsh","runtime_version":"0.2.2-rc.1","capabilities":["tool-calling"]}),
    );
    round_trip::<ConfiguredSpecification>(
        "ConfiguredSpecification",
        json!({"schema_version":3,"body":"# 内容规范","checks":[]}),
    );
    round_trip::<ConfiguredStandard>("ConfiguredStandard", json!({"schema_version":4}));
    let project = json!({"schema_version":4,"workflow_ref":"workflow:1","standard_ref":"standard:1","role_agent_bindings":{"product":"analyst-v2"},"harness_permission_ref":"authorization:1"});
    SCHEMAS.assert_valid("project-configuration.schema.json", &project);
    let dir = tempfile::tempdir().unwrap();
    let e = Engine::new(
        Arc::new(SqliteStore::open_fixture(dir.path()).unwrap()),
        Arc::new(FileArtifacts::new(dir.path().into())),
        runtime::adapters(),
    );
    e.bootstrap().unwrap();
    runtime::install_software_domain(&e);
    let state = e.store.snapshot().unwrap();
    for row in state.governance.iter().filter(|r| r.r#type == "workflow") {
        let id = &row.id;
        let value = state.configuration(id).unwrap().data.clone();
        SCHEMAS.assert_valid("workflow.schema.json", &value);
        let doc: WorkflowDefinition = serde_json::from_value(value).unwrap();
        if row.definition_id.starts_with("software-development.") {
            assert!(doc.stages.iter().all(|s| !s.description.is_empty()), "{id}");
        }
    }
    let defaults = e.configuration_defaults(None).unwrap();
    for role in [
        "analyst",
        "architect",
        "team-manager",
        "developer",
        "tester",
        "reviewer",
    ] {
        let selection = &defaults["role_agent_bindings"]
            [crate::runtime::shipped(&format!("software-development.role-{role}"))];
        let agent = state.configuration(selection.as_str().unwrap()).unwrap();
        SCHEMAS.assert_valid(
            "agent-composition.schema.json",
            &json!({"role_ref":reference_value(&agent.refs,"role_ref"),"capability_ref":reference_value(&agent.refs,"capability_ref")}),
        );
        let cap = state
            .configuration(
                reference_value(&agent.refs, "capability_ref")
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
        SCHEMAS.assert_valid("capability.schema.json", &json!(cap.refs));
    }
}

#[test]
fn integration_contracts_cover_current_serde_and_optional_structured_output() {
    let source = round_trip::<IntegrationDefinition>(
        "IntegrationDefinition",
        json!({"source":{"kind":"http_api","base_url":"https://example.test"}}),
    );
    SCHEMAS.assert_valid("integration.schema.json", &source);
    let pending = round_trip::<IntegrationAuth>(
        "IntegrationAuth",
        json!({"kind":"oauth_pending","account":"team","scopes":["read"]}),
    );
    assert_eq!(pending["kind"], "oauth_pending");
    let binding = round_trip::<IntegrationBinding>(
        "IntegrationBinding",
        json!({"integration_ref":"source","harness_ref":"harness","sandbox_ref":"sandbox"}),
    );
    SCHEMAS.assert_valid("integration-binding.schema.json", &binding);
    let tool = round_trip::<ExternalTool>(
        "ExternalTool",
        json!({"schema_version":2,"qualified_name":"read_item","description":"Read one scoped item","integration_ref":"source","implementation":{"kind":"http_api","method":"GET","path":"/item"},"input_schema":{"type":"object","additionalProperties":false},"effect":"read_only"}),
    );
    assert!(tool.get("output_schema").is_none());
    SCHEMAS.assert_valid("tool.schema.json", &tool);
    let package = round_trip::<SkillPackage>(
        "SkillPackage",
        json!({"body":"# Method\n\nKeep source.","description":"Review source"}),
    );
    SCHEMAS.assert_valid("skill-package.schema.json", &package);
    round_trip::<IntegrationLock>("IntegrationLock", json!({}));
    round_trip::<ToolReceipt>(
        "ToolReceipt",
        json!({"invocation_id":"call","success":false,"content":[],"remote_effect":"unknown","origin":"external"}),
    );
}

#[test]
fn business_metadata_versions_do_not_gate_structurally_valid_definitions() {
    let specification = json!({"schema_version":999,"body":"明确的内容标准","checks":[]});
    round_trip::<ConfiguredSpecification>("ConfiguredSpecification", specification.clone());
    serde_json::from_value::<ConfiguredSpecification>(specification)
        .unwrap()
        .validate()
        .unwrap();
    let standard = json!({"schema_version":999});
    round_trip::<ConfiguredStandard>("ConfiguredStandard", standard.clone());
    serde_json::from_value::<ConfiguredStandard>(standard)
        .unwrap()
        .validate()
        .unwrap();
    let workflow = json!({"schema_version":999,"stages":[{"key":"work","name":"Work"}],"steps":[{"key":"done","name":"Done","stage":"work","executor":{"type":"control"}}]});
    round_trip::<WorkflowDefinition>("WorkflowDefinition", workflow.clone());
    serde_json::from_value::<WorkflowDefinition>(workflow)
        .unwrap()
        .validate()
        .unwrap();
    SCHEMAS.assert_valid("template-manifest.schema.json", &{
        let mut manifest: Value =
            serde_json::from_str(include_str!("../../../kernel/core/manifest.json")).unwrap();
        manifest["schema_version"] = json!(999);
        manifest
    });
}

#[test]
fn configuration_change_contracts_cover_sources_operations_and_precise_edges() {
    round_trip::<devdesk_core::ConfigurationChangeSet>(
        "ConfigurationChangeSet",
        json!({"operations":[{"type":"create","source":{"type":"spec","identity":"contract-test","revision":1,"name":"Contract","scope":"global","data":{"schema_version":123,"body":"Contract"}}}]}),
    );
    round_trip::<ConfigurationEdge>(
        "ConfigurationEdge",
        json!({"from":"flow:1","path":"/data/steps/0/spec_refs/0","relation":"reference","expected_type":"spec","to":"contract-test:1"}),
    );
    assert!(
        !SCHEMAS
            .validator("rpc.schema.json#/$defs/ConfigurationChangeSet")
            .is_valid(&json!({"operations":[]}))
    );
}

#[test]
fn workflow_action_eligibility_has_a_published_bounded_shape() {
    let ready = devdesk_core::WorkflowActionEligibility {
        allowed: true,
        code: "ready".into(),
        reason: String::new(),
    };
    let blocked = devdesk_core::WorkflowActionEligibility {
        allowed: false,
        code: "foreach_capacity".into(),
        reason: "子流程并发已满".into(),
    };
    SCHEMAS.assert_valid(&definition("WorkflowActionEligibility"), &json!(ready));
    SCHEMAS.assert_valid(
        &definition("WorkflowStepActions"),
        &json!(devdesk_core::WorkflowStepActions {
            dispatch: blocked,
            accept: ready.clone(),
            retry: ready
        }),
    );
}

#[test]
fn trusted_execution_failure_fields_and_unknown_effects_round_trip() {
    round_trip::<ExecutionFailureDisposition>(
        "ExecutionFailureDisposition",
        json!({"kind":"technical","effect":"not_applied"}),
    );
    round_trip::<WorkflowFailure>(
        "WorkflowFailure",
        json!({"code":"fixture_transient","message":"port rejected before apply","source_ref":"receipt-id","kind":"technical","effect":"not_applied"}),
    );
    round_trip::<WorkflowFailure>(
        "WorkflowFailure",
        json!({"code":"fixture_unknown","message":"result unavailable","source_ref":"operation-id","kind":"technical","effect":"unknown"}),
    );
}

#[test]
fn execution_workspace_schema_matches_strict_pagination() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    for params in [
        json!({"project_id":"project","limit":0}),
        json!({"project_id":"project","limit":101}),
        json!({"project_id":"project","feature_id":null}),
        json!({"project_id":"project","task_offset":-1}),
        json!({"project_id":"project","offset":1000001}),
        json!({"project_id":"project","connected_only":null}),
        json!({"project_id":"project","work_filter":"unknown"}),
        json!({"project_id":"project","detail_pages":{}}),
    ] {
        assert!(!validator.is_valid(&json!({"jsonrpc":"2.0","id":1,"method":"query.execution_workspace","params":params})),"{params}");
        assert!(
            devdesk_core::read_models::ExecutionWorkspaceQuery::parse(&params).is_err(),
            "{params}"
        );
    }
}

#[test]
fn credential_publication_requires_original_binding_and_provider_versions() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    let params = json!({"command_id":"credential-test","expected_revision":0,"provider":"dsh","model_provider":"custom-provider","provider_ref":"custom-provider:1","api_key":"dummy-test-key"});
    assert!(validator.is_valid(
        &json!({"jsonrpc":"2.0","id":1,"method":"credentials.configure","params":params})
    ));
    assert!(devdesk_core::credential_updates::parse(&params).is_ok());
    for key in [
        "command_id",
        "expected_revision",
        "model_provider",
        "provider_ref",
        "api_key",
    ] {
        let mut missing = params.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            !validator.is_valid(
                &json!({"jsonrpc":"2.0","id":1,"method":"credentials.configure","params":missing})
            ),
            "{missing}"
        );
        assert!(devdesk_core::credential_updates::parse(&missing).is_err());
    }
    for (key, value) in [
        ("expected_revision", json!(-1)),
        ("provider_ref", serde_json::Value::Null),
        ("api_key", json!("invalid key with spaces")),
        ("unexpected", json!(true)),
    ] {
        let mut invalid = params.clone();
        invalid[key] = value;
        assert!(
            !validator.is_valid(
                &json!({"jsonrpc":"2.0","id":1,"method":"credentials.configure","params":invalid})
            ),
            "{invalid}"
        );
        assert!(devdesk_core::credential_updates::parse(&invalid).is_err());
    }
}

#[test]
fn t01_policy_selectors_and_preview_never_grant_mutation() {
    let rpc = SCHEMAS.validator("rpc.schema.json");
    let probe = |params: Value| {
        rpc.is_valid(
            &json!({"jsonrpc":"2.0","id":1,"method":"query.workflow_improvement","params":params}),
        )
    };
    assert!(probe(json!({"project_id":"p","view":"match","trigger":{
        "source":"workflow_failure","workflow_ref":"base:1","step":"s","code":"e","kind":"business"}})));
    assert!(probe(
        json!({"project_id":"p","view":"sources","id":"req","limit":16})
    ));
    for view in ["adoption_preview", "rollback_preview"] {
        assert!(probe(json!({"project_id":"p","id":"req","view":view})));
        assert!(!probe(json!({"project_id":"p","view":view})));
        assert!(!probe(
            json!({"project_id":"p","view":view,"id":"req","policy_id":"other"})
        ));
    }
    for bad in [
        json!({"project_id":"p","id":null}),
        json!({"project_id":"p","view":"sources"}),
        json!({"project_id":"p","view":"sources","id":"req","limit":17}),
        json!({"project_id":"p","view":"match"}),
        json!({"project_id":"p","policy_id":"other:policy"}),
        json!({"project_id":"p","view":"match","trigger":{"source":"discussion","proposer_ref":"a","role_ref":"r","grant":true}}),
    ] {
        assert!(!probe(bad));
    }
    let rule = SCHEMAS.validator(&definition("ImprovementMatching"));
    assert!(rule.is_valid(&json!({"scope":"role","role_ref":"r:2","priority":5,"threshold":3,"sources":["discussion"]})));
    for bad in [
        json!({"scope":"role"}),
        json!({"priority":-1}),
        json!({"scope":"team","role_ref":"r"}),
        json!({"threshold":0}),
        json!({"sources":["discussion","discussion"]}),
        json!({"delegation":{}}),
    ] {
        assert!(!rule.is_valid(&bad));
    }
}

#[test]
fn t18_scoped_scheduling_requires_a_versioned_bounded_handoff() {
    let validator = SCHEMAS.validator("rpc.schema.json");
    let mut input = json!({"jsonrpc":"2.0","method":"workflow.segment.dispatch","id":1,"params":{"command_id":"allocate","target":"root","project_id":"p","expected_revision":2,
        "payload":{"steps":["a"],"control_version":1,"plan_revision_id":"base","reason":"Delegate",
            "planner":{"session_id":"sender","expires_at":300,"max_operations":4}}}});
    assert!(validator.is_valid(&input));
    for (field, value) in [
        ("max_operations", json!(65)),
        ("expires_at", json!(0)),
        ("approve", json!(true)),
    ] {
        let mut invalid = input.clone();
        invalid["params"]["payload"]["planner"][field] = value;
        assert!(!validator.is_valid(&invalid));
    }
    input["params"]["payload"]["handoff"] = json!({"id":"prior","revision":3,"epoch":1});
    assert!(validator.is_valid(&input));
    input["params"]["payload"]
        .as_object_mut()
        .unwrap()
        .remove("planner");
    assert!(validator.is_valid(&input));
    input["params"]["payload"]["handoff"]
        .as_object_mut()
        .unwrap()
        .remove("epoch");
    assert!(!validator.is_valid(&input));
}

#[test]
fn t03_diagnosis_cannot_preload_a_route_code_or_editable_candidate() {
    let policy = SCHEMAS.validator(&definition("WorkflowImprovementPolicy"));
    let grant = json!({"enabled":true,"policy_id":"routing","baseline_ref":"base:1",
        "proposer_ref":"actor:1","proposal_workflow_ref":"read:1","required_skill_refs":["skill:1"],
        "matching":{"failure_kind":"technical"},"diagnosis":{"delegates":{"actor:2":"read:2"}},"max_attempts":3});
    assert!(policy.is_valid(&grant));
    for (k, v) in [
        ("failure_step", json!("known")),
        ("failure_code", json!("known")),
        ("max_attempts", json!(4)),
        (
            "editable_fields",
            json!({"/steps/0/executor/arguments/value":[42]}),
        ),
        ("diagnosis", json!({"delegates":{},"route":"ready"})),
    ] {
        let mut invalid = grant.clone();
        invalid[k] = v;
        assert!(!policy.is_valid(&invalid), "{k}");
    }
    let mut ordinary = grant.clone();
    ordinary.as_object_mut().unwrap().remove("diagnosis");
    assert!(!policy.is_valid(&ordinary));
}

/// A service contract has one definition: the standalone `service.json` schema
/// is exactly the manifest's service item, and the daily-report service of the
/// built-in example validates against it.
#[test]
fn the_service_contract_schema_is_the_manifest_service_item() {
    let read = |name: &str| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/../../schemas/{name}",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap()
    };
    let package = read("domain-package.schema.json");
    let mut service = read("domain-service.schema.json");
    let object = service.as_object_mut().unwrap();
    for key in ["$schema", "$id", "title", "description"] {
        object.remove(key);
    }
    let defs = object.remove("$defs").unwrap();
    assert_eq!(
        Value::Object(object.clone()),
        package["properties"]["services"]["items"]
    );
    for (name, def) in defs.as_object().unwrap() {
        assert_eq!(*def, package["$defs"][name], "{name}");
    }
    SCHEMAS.assert_valid(
        "domain-service.schema.json",
        &json!({"id":"daily_report","version":1,"title":"打桩日报","handler":"daily_report",
            "modes":["none","interactive"],"input_schema":{"type":"object"},
            "output_schema":{"type":"object"},"min_files":1,"max_files":200,
            "interactions":[{"role":"reviewer","actions":["confirm"]}]}),
    );
}

/// The receipt a delivery carries is either issued, bound to the criteria,
/// source tree, platform and both archives, or absent with its reason.
#[test]
fn delegation_acceptance_receipts_follow_the_published_contract() {
    let sha = |c: char| c.to_string().repeat(64);
    let issued = json!({"status":"issued","version":1,"criteria_sha256":"criteria",
        "source_manifest_digest":sha('c'),
        "toolchain":{"sdk_version":"1.0.0","catalog_sha256":sha('d'),"runner_sha256":"runner",
            "host_sha256":sha('e')},
        "candidate_archive_sha256":sha('a'),"delivered_archive_sha256":sha('b'),
        "result":{"archive_sha256":sha('a'),"trial":{"passed":true,"cases":[]}},
        "products":{(sha('f')):{"material_id":"m"}}});
    SCHEMAS.assert_valid("delegation-acceptance-receipt.schema.json", &issued);
    SCHEMAS.assert_valid(
        "delegation-acceptance-receipt.schema.json",
        &json!({"status":"absent","reason":"交付源码树与通过核验的候选不同"}),
    );
    let validator = SCHEMAS.validator("delegation-acceptance-receipt.schema.json");
    for key in [
        "toolchain",
        "source_manifest_digest",
        "delivered_archive_sha256",
    ] {
        let mut missing = issued.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(!validator.is_valid(&missing), "{key}");
    }
    let mut holdout = issued.clone();
    holdout["holdout_cases"] = json!([]);
    assert!(!validator.is_valid(&holdout));
    assert!(!validator.is_valid(&json!({"status":"absent"})));
}

/// The criteria both sides accept a delegation against are described by the
/// published contract, including every case in the two sides' shared table.
#[test]
fn delegation_acceptance_criteria_follow_the_published_contract() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../host/src/domains/package_acceptance_cases.json"
    ))
    .unwrap();
    for case in cases {
        SCHEMAS.assert_valid(
            "delegation-acceptance-criteria.schema.json",
            &case["criteria"],
        );
    }
    let mut extra = json!({"package_id":"demo","business":{"id":"b","entry":"none"},"requires_rpc":[],
        "service":{"id":"demo.s","version":1,"handler":"string","internal":false,"modes":["none"],
            "input_schema":null,"output_schema":null}});
    SCHEMAS.assert_valid("delegation-acceptance-criteria.schema.json", &extra);
    // An empty list is never stated: the SDK manifest refuses it, and a developer copies it.
    extra["service"]["dependencies"] = json!([]);
    assert!(
        !SCHEMAS
            .validator("delegation-acceptance-criteria.schema.json")
            .is_valid(&extra)
    );
    extra["service"]
        .as_object_mut()
        .unwrap()
        .remove("dependencies");
    SCHEMAS.assert_valid("delegation-acceptance-criteria.schema.json", &extra);
    // What the Host adds beside the signed statement: names, the signed
    // quality policy, the implied test kinds and the numbered addenda.
    extra["naming"] = json!({"service_title":"称重登记"});
    extra["quality_policy"] =
        json!({"min_samples":2,"min_field_accuracy":0.5,"max_unflagged_errors":0});
    extra["review_ids"] = json!(["R1", "A1", "C1", "B1"]);
    extra["signed_acceptance"] = json!([{"id":"B1","text":"研发自动化记录单张耗时"}]);
    extra["required_cases"] = json!([{"kind":"boundary","basis":["文件数 1 和 4"]}]);
    extra["addenda"] = json!([
        {"version":1,"kind":"clarification","question":"q","answer":"a","at":1},
        {"version":2,"kind":"holdout_scenario","clause":"outputs","cases":[],"at":2}]);
    SCHEMAS.assert_valid("delegation-acceptance-criteria.schema.json", &extra);
    for (pointer, bad) in [
        ("/quality_policy/min_samples", json!(0)),
        ("/quality_policy/min_field_accuracy", json!(1.5)),
        ("/naming", json!({"nickname":"x"})),
        ("/required_cases/0/kind", json!("anything")),
        ("/review_ids/0", json!("AC-1")),
        ("/addenda/0/question", Value::Null),
    ] {
        let mut wrong = extra.clone();
        if bad.is_null() {
            wrong["addenda"][0]
                .as_object_mut()
                .unwrap()
                .remove("question");
        } else {
            *wrong.pointer_mut(pointer).unwrap() = bad;
        }
        assert!(
            !SCHEMAS
                .validator("delegation-acceptance-criteria.schema.json")
                .is_valid(&wrong),
            "{pointer}"
        );
    }
    extra["unsigned_rule"] = json!(true);
    assert!(
        !SCHEMAS
            .validator("delegation-acceptance-criteria.schema.json")
            .is_valid(&extra)
    );
}

/// A platform tool definition may name its handler, categories and declared semantics; the
/// published contract rejects unknown categories, unknown semantics fields and empty names.
#[test]
fn tool_definition_schema_accepts_explicit_binding_and_rejects_unknown_semantics() {
    let tool = SCHEMAS.validator("tool.schema.json");
    let mut definition = json!({
        "qualified_name": "spec.lint", "implementation": "platform", "handler": "spec.lint",
        "categories": ["data_plane"], "semantics": {"read_only": true},
        "input_schema": {"type": "object"}, "output_schema": {"type": "object"}
    });
    assert!(tool.is_valid(&definition));
    let decoded: ToolDefinition = serde_json::from_value(definition.clone()).unwrap();
    assert_eq!(decoded.handler_id(), "spec.lint");
    assert_eq!(decoded.primary_category(), Some(ToolCategory::DataPlane));
    definition["categories"] = json!(["everything"]);
    assert!(!tool.is_valid(&definition));
    definition["categories"] = json!(["data_plane"]);
    definition["semantics"] = json!({"read_only": true, "superuser": true});
    assert!(!tool.is_valid(&definition));
    definition["semantics"] = json!({"reconciliation": ""});
    assert!(!tool.is_valid(&definition));
}
