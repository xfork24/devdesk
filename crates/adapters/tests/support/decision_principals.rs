//! D13 exercises real workflow writes and durable SQLite receipts.
use super::*;

#[test]
fn d13_two_principals_sign_one_exact_revision_without_impersonation_or_replay() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let mut doc = document();
    doc["steps"][0]["confirmation"] = json!("human");
    let root = start(&e, doc);
    cmd(
        &e,
        "workflow.step.dispatch",
        Some(&root),
        json!({"step":"one"}),
    )
    .unwrap();
    let view = runtime(&e, &root);
    let step = &view["runtime"]["steps"][0];
    let project = e.store.project_id().unwrap();
    let principal = |id: &str, role| {
        InvocationContext::project_principal(
            id.into(),
            ProjectGrant {
                project_id: project.clone(),
                role,
                version: 3,
            },
        )
        .unwrap()
    };
    let submitter = principal("alice", ProjectRole::Operator);
    let approver = principal("bob", ProjectRole::Approver);
    let request = Command {
        command_id: id(),
        target: Some(root.clone()),
        expected_revision: view["record"]["revision"].as_u64(),
        payload: json!({
            "operation":"workflow.step.confirm","reason":"Review the exact result",
            "plan_revision_id":view["runtime"]["active_plan_revision_id"],
            "arguments":{"instance_id":root,"plan_revision_id":view["runtime"]["active_plan_revision_id"],
                "step":"one","execution_id":step["id"],"input_digest":step["input_digest"],"outputs":step["outputs"]}}),
    };
    let pending = e
        .execute_in_context("workflow.decision.request", request.clone(), &submitter)
        .unwrap();
    let target = pending["id"].as_str().unwrap();
    let revision = e
        .store
        .snapshot()
        .unwrap()
        .configuration(target)
        .unwrap()
        .revision;
    let sign = Command {
        command_id: id(),
        target: Some(target.into()),
        expected_revision: Some(revision),
        payload: json!({"approved":true,"reason":"Verified the exact result"}),
    };
    let resolve = |context: &InvocationContext, command| {
        e.execute_in_context("workflow.decision.resolve", command, context)
    };
    for denied in [
        submitter,
        principal("alice", ProjectRole::Approver),
        principal("auditor", ProjectRole::Auditor),
        principal("service", ProjectRole::Service),
        InvocationContext::human(Some(project.clone())),
        InvocationContext::domain_frame(Some(project.clone()), "domain".into()),
        InvocationContext::operator(Some(project.clone()), "shared".into(), "configured_token"),
    ] {
        assert_eq!(
            resolve(&denied, sign.clone()).unwrap_err().code,
            "permission_denied"
        );
    }
    assert!(
        e.execute("workflow.decision.resolve", sign.clone())
            .is_err()
    );
    let other_project = InvocationContext::project_principal(
        "bob".into(),
        ProjectGrant {
            project_id: "other".into(),
            role: ProjectRole::Approver,
            version: 3,
        },
    )
    .unwrap();
    assert_eq!(
        resolve(&other_project, sign.clone()).unwrap_err().code,
        "invalid_scope"
    );
    let mut stale = sign.clone();
    stale.expected_revision = Some(revision + 1);
    assert_eq!(
        resolve(&approver, stale).unwrap_err().code,
        "revision_conflict"
    );
    let mut forged = sign.clone();
    forged.payload["operator"] = json!({"subject_id":"someone-else"});
    assert_eq!(
        resolve(&approver, forged).unwrap_err().code,
        "permission_denied"
    );
    let signed = resolve(&approver, sign.clone()).unwrap();
    assert_eq!(signed, resolve(&approver, sign.clone()).unwrap());
    assert!(resolve(&principal("carol", ProjectRole::Approver), sign.clone()).is_err());
    assert!(
        resolve(
            &approver,
            Command {
                command_id: id(),
                ..sign
            }
        )
        .is_err()
    );
    drop(e);
    let reopened = SqliteStore::open_fixture(dir.path()).unwrap();
    let state = reopened.snapshot().unwrap();
    let decision = &state
        .configuration(signed["decision_ref"].as_str().unwrap())
        .unwrap()
        .data;
    assert_eq!(decision["operator"]["subject_id"], "bob");
    assert_eq!(decision["operator"]["source"], "local_principal");
    assert_eq!(decision["operator"]["grant"]["version"], 3);
    assert_eq!(decision["binding"]["project_id"], project);
    assert_eq!(decision["binding"]["requester"]["subject_id"], "alice");
    assert_eq!(decision["binding"]["request_revision"], revision);
    assert_eq!(decision["binding"]["same_subject"], false);
    assert_eq!(
        decision["binding"]["request_digest"],
        configuration_hash(&decision["request"])
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_human_decision")
            .count(),
        1
    );
    assert_eq!(
        state
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_confirmation")
            .count(),
        1
    );
}

#[test]
fn d13_improvement_delegation_can_only_be_issued_by_the_authenticated_project_operator() {
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path());
    let _root = start(&e, document());
    let project = e.store.project_id().unwrap();
    let method = "workflow.improvement.configure";
    let operator = InvocationContext::project_principal(
        "alice".into(),
        ProjectGrant {
            project_id: project.clone(),
            role: ProjectRole::Operator,
            version: 1,
        },
    )
    .unwrap();
    let mut command = Command {
        command_id: id(),
        target: Some(project.clone()),
        expected_revision: Some(0),
        payload: json!({
            "enabled":false,"baseline_ref":"test","proposer_ref":"test","proposal_workflow_ref":"test",
            "required_skill_refs":[],"failure_step":"test","failure_code":"test","feedback_workflow_ref":"test",
            "verification_cases":[],"max_attempts":1
        }),
    };
    command.payload["delegation"] = json!({"delegator":{"subject_id":"other"}});
    assert!(
        e.execute_in_context(method, command.clone(), &operator)
            .is_err()
    );
    command
        .payload
        .as_object_mut()
        .unwrap()
        .remove("delegation");
    let configured = e
        .execute_in_context(method, command.clone(), &operator)
        .unwrap();
    let delegation = &configured["policy"]["delegation"];
    assert_eq!(delegation["delegator"]["subject_id"], "alice");
    assert_eq!(delegation["project_id"], project);
    assert_eq!(delegation["configured_revision"], 1);
    let state = e.store.snapshot().unwrap();
    let source = state
        .configuration(delegation["command_context"].as_str().unwrap())
        .unwrap();
    assert_eq!(source.data["operator"], delegation["delegator"]);
    assert_eq!(source.data["request_digest"], delegation["request_digest"]);
}
