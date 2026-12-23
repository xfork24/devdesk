//! The development project works in the repository the onboarding run prepared, without a
//! person who connects it in between.
use super::*;
use crate::domains::delegation::reuse_tests::{project, start, status, workflow};
use devdesk_domain::StepExecutionStatus;

const REPOSITORY: &str = "owner/new-package";

/// A run whose first step reported the repository it prepared.
fn preparing_run(w: &Workspace, source: &str) -> String {
    let run = start(w, source, &workflow(w));
    let root = run["id"].as_str().unwrap().to_owned();
    let step = status(w, source, &run)["runtime"]["steps"][0].clone();
    let engine = w.project_engine(Some(source)).unwrap();
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            let mut output = devdesk_core::extension_runtime::record(
                "workflow_output",
                root.clone(),
                devdesk_domain::Scope::project(source),
                "receipt".into(),
                1,
                None,
                json!({"execution_id":step["id"],"input_digest":step["input_digest"],"port":"result",
                    "provenance":{"kind":"platform","tool":"github.repository.prepare","pointer":""},
                    "value":{"repository":REPOSITORY,"default_branch":"trunk"}}),
                true,
            );
            output.id = "receipt-output".into();
            state.governance.push(output);
            let instance = state
                .governance
                .iter_mut()
                .find(|row| row.id == root)
                .unwrap();
            let mut data = instance.data.clone();
            data["steps"][0]["status"] = json!(StepExecutionStatus::Completed);
            data["steps"][0]["outputs"] = json!({"result":"receipt-output"});
            devdesk_core::extension_runtime::update_record(instance, data);
            Ok(Value::Null)
        })
        .unwrap();
    root
}

fn operations(w: &Workspace, project: &str) -> Vec<Value> {
    let view = w
        .dispatch("query.repository", json!({"project_id":project}))
        .unwrap();
    view["operations"].as_array().unwrap().clone()
}

#[test]
fn an_unconnected_project_is_connected_once_to_the_prepared_repository() {
    let directory = tempfile::tempdir().unwrap();
    let w =
        Workspace::open_with_adapters(directory.path(), crate::test_runtime::adapters()).unwrap();
    let (source, target) = (project(&w, "source"), project(&w, "target"));
    let root = preparing_run(&w, &source);
    let (sender, receiver) = (
        w.project_engine(Some(&source)).unwrap(),
        w.project_engine(Some(&target)).unwrap(),
    );
    let provider = provider(&json!(SERVICE_ENTRY)).unwrap();
    let bind = |project: &str, engine: &Engine| {
        provider.bind_prepared_repository(&sender, &root, engine, project)
    };
    provider
        .check_prepared_repository(&sender, &root, &receiver, &target)
        .unwrap();
    for _ in 0..2 {
        assert!(!bind(&target, &receiver).unwrap(), "still being connected");
    }
    let made = operations(&w, &target);
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0]["action"]["repository"], REPOSITORY);
    assert_eq!(made[0]["action"]["mainline"], "trunk");

    // Another project's repository is never replaced, and the refusal names both.
    let other = project(&w, "other");
    let engine = w.project_engine(Some(&other)).unwrap();
    let revision = engine.store.project_metadata().unwrap().revision;
    w.dispatch(
        "repository.connect",
        json!({"project_id":other,"command_id":devdesk_core::id(),"target":other,
            "expected_revision":revision,"payload":{"repository":"owner/old","mainline":"main"}}),
    )
    .unwrap();
    let refused = bind(&other, &engine).unwrap_err();
    assert_eq!(refused.code, "repository_mismatch");
    assert!(refused.message.contains("owner/old") && refused.message.contains(REPOSITORY));
    assert_eq!(operations(&w, &other).len(), 1);
}

#[test]
fn a_run_that_chose_no_repository_leaves_the_project_as_it_is() {
    let directory = tempfile::tempdir().unwrap();
    let w =
        Workspace::open_with_adapters(directory.path(), crate::test_runtime::adapters()).unwrap();
    let (source, target) = (project(&w, "source"), project(&w, "target"));
    let run = start(&w, &source, &workflow(&w));
    let ready = provider(&json!(SERVICE_ENTRY))
        .unwrap()
        .bind_prepared_repository(
            &w.project_engine(Some(&source)).unwrap(),
            run["id"].as_str().unwrap(),
            &w.project_engine(Some(&target)).unwrap(),
            &target,
        )
        .unwrap();
    assert!(ready);
    assert!(operations(&w, &target).is_empty());
}

#[test]
fn a_repository_connected_later_is_the_delivery_target_too() {
    let directory = tempfile::tempdir().unwrap();
    let w =
        Workspace::open_with_adapters(directory.path(), crate::test_runtime::adapters()).unwrap();
    let target = project(&w, "target");
    let engine = w.project_engine(Some(&target)).unwrap();
    assert!(delivery_connection(&engine).unwrap().is_null());
    engine
        .store
        .seed_fixture_state(None, &mut |state| {
            let project = state.projects.iter_mut().find(|p| p.id == target).unwrap();
            project.workspace_definition = Some(
                serde_json::from_value(
                    json!({"path":"/tmp/repository","repository":REPOSITORY,"mainline":"main"}),
                )
                .unwrap(),
            );
            Ok(Value::Null)
        })
        .unwrap();
    assert_eq!(
        delivery_connection(&engine).unwrap(),
        json!({"repository":REPOSITORY,"mainline":"main"})
    );
}
