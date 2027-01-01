//! The scheduler reads the header of every open workflow on each pass, and a pass follows
//! every event. An instance that did not change is not decoded again.
use super::*;
use devdesk_adapters::performance;
use devdesk_core::extension_runtime::{WorkflowHeaderFacts, WorkflowResources};

fn decoded(e: &Engine, root: &str) -> (WorkflowHeaderFacts, u64) {
    let trace = performance::Trace::start();
    let facts = WorkflowHeaderFacts::read(e, root).unwrap();
    let report = trace.finish();
    assert_eq!(report["spans"]["workflow.header"]["calls"], 1);
    // However it was decoded, it is what the stored row says.
    let whole = facts.record.restored(e.store.as_ref()).unwrap();
    let whole: ConfiguredWorkflowInstance = whole.decode().unwrap();
    assert_eq!(json!(*facts.instance), json!(whole));
    let calls = report["spans"]["workflow.header_decode"]["calls"].as_u64();
    (facts, calls.unwrap_or_default())
}

#[test]
fn an_unchanged_workflow_is_decoded_once_and_every_change_is_seen() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let step = |key: &str| {
        json!({"stage":"work","key":key,"name":key,"executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
         "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":1,"retry_limit":0},
         "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}})
    };
    let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],
        "steps":[step("write"), step("check")]});
    let root = start(&e, document.clone());
    let dispatch = |step: &str| {
        cmd(
            &e,
            "workflow.step.dispatch",
            Some(&root),
            json!({"step":step}),
        )
        .unwrap()
    };
    // The first step also starts the run itself.
    dispatch("check");
    decoded(&e, &root);
    let (first, calls) = decoded(&e, &root);
    assert_eq!(calls, 0, "nothing changed since the last read");
    let (again, _) = decoded(&e, &root);
    assert!(std::sync::Arc::ptr_eq(&first.record, &again.record));
    assert_eq!(first.header.revision, again.header.revision);

    dispatch("write");
    let (changed, calls) = decoded(&e, &root);
    assert_eq!(calls, 0, "a step has changed, not the whole run");
    assert!(std::sync::Arc::ptr_eq(
        &first.instance.plan,
        &changed.instance.plan
    ));
    assert!(changed.record.revision > first.record.revision);
    assert_eq!(
        changed.instance.steps[0].status,
        StepExecutionStatus::Running
    );
    assert_eq!(first.instance.steps[0].status, StepExecutionStatus::Queued);
    assert_eq!(decoded(&e, &root).1, 0);

    cmd(&e, "workflow.pause", Some(&root), json!({})).unwrap();
    let (paused, _) = decoded(&e, &root);
    assert!(paused.instance.paused);
    assert_eq!(decoded(&e, &root).1, 0);

    // The definitions inside the instance come from the catalog. Publishing the workflow of
    // the next one makes a new catalog.
    let before = e.store.catalog_revision().unwrap();
    let next = start(&e, document);
    assert_ne!(e.store.catalog_revision().unwrap(), before);
    assert_eq!(decoded(&e, &root).1, 1);
    let (other, _) = decoded(&e, &next);
    assert_eq!(other.record.id, next);
    assert_eq!(decoded(&e, &root).1 + decoded(&e, &next).1, 0);
}

/// Every platform call reads its step several times. The bodies of all steps come with it.
#[test]
fn a_call_shares_the_decoded_workflow_and_sees_every_change() {
    let directory = tempfile::tempdir().unwrap();
    let e = engine(directory.path());
    let root = start(
        &e,
        json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
        {"stage":"work","key":"write","name":"Write","executor":{"type":"agent","role_ref":"software-development.role-analyst:2"},
         "task_instructions":"Write the report.","budget":{"timeout_seconds":600,"max_turns":1,"retry_limit":0},
         "outputs":{"report":{"delivery_ref":"fixture-delivery-object:1"}}}]}),
    );
    let (header, _) = decoded(&e, &root);
    let step = header.instance.steps[0].id.clone();
    let read = || WorkflowResources::read(e.store.as_ref(), &root, &step).unwrap();
    let before = read();
    assert!(std::sync::Arc::ptr_eq(&before.instance, &header.instance));
    assert!(std::sync::Arc::ptr_eq(&before.record, &read().record));
    assert_eq!(before.execution.status, StepExecutionStatus::Queued);

    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"write"}),
    )
    .unwrap();
    let after = read();
    assert_eq!(after.execution.status, StepExecutionStatus::Running);
    assert!(after.step.revision > before.step.revision);
    assert_eq!(
        json!(after.execution),
        json!(decoded(&e, &root).0.instance.steps[0])
    );
}
