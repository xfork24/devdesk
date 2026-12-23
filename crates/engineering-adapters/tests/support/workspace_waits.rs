//! A step waits for a working copy only while the platform is still making it.
use super::*;

const HEAD: &str = "2331185d4be8cbb229890088a6ac7c6bf01f3a89";

/// Runs one step that reads the working copy of its own work, after `seed` recorded what the
/// platform knows of the repository, and returns its platform call.
fn reading_step(
    kind: &str,
    seed: impl Fn(&mut ProjectState, &str, &str, &str) -> Result<()>,
) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let project = id();
    let e = Engine::new(
        Arc::new(SqliteStore::open_project(directory.path(), &project).unwrap()),
        Arc::new(FileArtifacts::new(directory.path().into())),
        runtime::adapters(),
    )
    .with_tool_executor(Arc::new(NativeTools::new(directory.path()).unwrap()));
    e.bootstrap().unwrap();
    runtime::retired_configuration::install(&e);
    runtime::bind_default_permissions(&e);
    command(&e, "project.create", None, json!({"title":"等待工作副本"})).unwrap();
    let (feature, task) = (id(), id());
    let owner = if kind == "task" { &task } else { &feature };
    seed_entity(
        &e,
        &project,
        &feature,
        "software-development.feature:1",
        json!({"title":"功能"}),
        json!({}),
    );
    seed_entity(
        &e,
        &project,
        &task,
        "software-development.task:1",
        json!({"title":"任务"}),
        json!({"feature":[feature]}),
    );
    e.store
        .seed_fixture_state(None, &mut |state| {
            seed(state, &project, &feature, &task)?;
            Ok(Value::Null)
        })
        .unwrap();
    let state = e.store.snapshot().unwrap();
    let key = domain_entity_key(&project, owner);
    let revision = state.configuration(&key).unwrap().revision;
    let workflow = publish(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"工作"}],
            "inputs":{"work":{"delivery_ref":"fixture-delivery-object:1","required":false}},
            "steps":[{"key":"current","name":"读取基线","stage":"work",
                "executor":{"type":"tool","tool_ref":"engineering-tool-workspace-current:2",
                    "arguments":{"owner_id":{"type":"constant","value":owner}}},
                "outputs":{"workspace":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    e.start_domain_workflow(
        &Command {
            command_id: id(),
            target: Some(owner.clone()),
            expected_revision: Some(revision),
            payload: json!({"orchestration":{"mode":"manual"},"workflow_ref":workflow["id"],
                "role_agent_bindings":{}}),
        },
        &DomainWorkflowBinding {
            digest: "fixture-digest".into(),
            owner_type: format!("software-development.{kind}:1"),
            input: "work".into(),
            outputs: Default::default(),
        },
    )
    .unwrap();
    drive(&e, 4);
    let state = e.store.snapshot().unwrap();
    state
        .governance
        .iter()
        .find(|row| row.r#type == "platform_call")
        .unwrap()
        .data
        .clone()
}

pub(super) fn main_head(state: &mut ProjectState, project: &str) -> Result<()> {
    push_extension_row(
        state,
        "revision",
        &GitHead {
            id: format!("main:{project}"),
            project_id: project.into(),
            revision: HEAD.into(),
        },
    )
}

fn creation(
    state: &mut ProjectState,
    project: &str,
    owner: &str,
    status: RepositoryOperationStatus,
    reason: &str,
) -> Result<()> {
    push_extension_row(
        state,
        "operation",
        &RepositoryOperation {
            id: id(),
            project_id: project.into(),
            action: RepositoryAction::CreateWorktree {
                owner: owner.into(),
                worktree_kind: WorkspaceSlotKind::Primary,
                base: HEAD.into(),
                branch: None,
            },
            status,
            receipt: None,
            reason: reason.into(),
            revision: 1,
        },
    )
}

#[test]
fn a_working_copy_that_could_not_be_made_stops_the_step_with_the_reason() {
    let call = reading_step("feature", |state, project, feature, _| {
        main_head(state, project)?;
        creation(
            state,
            project,
            feature,
            RepositoryOperationStatus::NeedsReconciliation,
            "git_failed · 磁盘空间不足",
        )
    });
    assert_eq!(call["status"], "failed", "{call}");
    assert!(
        call["error"]
            .to_string()
            .contains("git_failed · 磁盘空间不足"),
        "{call}"
    );
}

#[test]
fn work_below_a_working_copy_that_could_not_be_made_is_told_the_same() {
    let call = reading_step("task", |state, project, feature, task| {
        main_head(state, project)?;
        // Work a parent created itself is cut from the parent's working copy.
        let key = domain_entity_key(project, task);
        let row = state
            .governance
            .iter_mut()
            .find(|row| row.id == key)
            .unwrap();
        let mut data = row.data.clone();
        let mut entity: Value = serde_json::from_str(data["payload"].as_str().unwrap()).unwrap();
        entity["origin"] = json!({"owner_id":feature});
        data["payload"] = json!(entity.to_string());
        devdesk_core::extension_runtime::update_record(row, data);
        creation(
            state,
            project,
            feature,
            RepositoryOperationStatus::NeedsReconciliation,
            "git_failed · 磁盘空间不足",
        )
    });
    assert_eq!(call["status"], "failed", "{call}");
    assert!(call["error"].to_string().contains("磁盘空间不足"), "{call}");
}

#[test]
fn a_working_copy_being_made_is_only_waited_for() {
    let call = reading_step("feature", |state, project, feature, _| {
        main_head(state, project)?;
        creation(
            state,
            project,
            feature,
            RepositoryOperationStatus::Prepared,
            "",
        )
    });
    assert_eq!(call["status"], "prepared", "{call}");
}

#[test]
fn a_project_imported_with_its_working_copy_counts_as_connected() {
    let call = reading_step("feature", |state, project, _, _| main_head(state, project));
    assert_eq!(call["status"], "prepared", "{call}");
}

#[test]
fn a_project_without_a_repository_is_told_to_connect_one() {
    let call = reading_step("feature", |_, _, _, _| Ok(()));
    assert_eq!(call["status"], "failed", "{call}");
    assert!(
        call["error"].to_string().contains("还没有接入代码仓库"),
        "{call}"
    );
}
