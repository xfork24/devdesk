//! Cross-project approval and paired-evaluation policy admission against two real stores.
use super::*;

#[path = "approval_fixture.rs"]
mod approval_fixture;

fn cmd(e: &Engine, method: &str, target: Option<&str>, payload: Value) -> Result<Value> {
    let s = e.store.snapshot()?;
    let revision = target.and_then(|key| {
        s.configuration(key)
            .ok()
            .map(|r| r.revision)
            .or_else(|| s.projects.iter().find(|p| p.id == key).map(|p| p.revision))
    });
    e.execute(
        method,
        Command {
            target: target.map(str::to_owned),
            expected_revision: revision,
            ..super::cmd(payload)
        },
    )
}

#[test]
fn x16_x17_only_the_recipient_can_bind_an_approved_suggestion_to_its_local_policy() {
    let dirs = [0, 1].map(|_| tempfile::tempdir().unwrap());
    let [a, b] = prepare_sites(&dirs);
    a.send(json!({"message_id":"assignment","kind":"delegate","text":"Draft summary"}));
    until(&a, &b, || a.messages().len() == 3);
    settle(&a.e);
    settle(&b.e);
    let submit = |site: &Site, payload: Value| {
        site.configure(payload, site.view()["revision"].as_u64().unwrap())
            .unwrap()
    };
    let proof = a.view()["delegations"][0].clone();
    let rid = &proof["result_id"];
    let hash = &proof["result_digest"];
    submit(
        &a,
        json!({"result_review":{"message_id":rid,"digest":hash,"accepted":true,"reason":"Checked"}}),
    );
    submit(
        &a,
        json!({"learning":{"action":"offer","result_id":rid,"result_digest":hash,"issue":"Ambiguous receipt","obligation":"Check result","difference":"Include proof","scope":"Peer tasks"}}),
    );
    until(&a, &b, || b.view()["suggestions"][0]["incoming"] == true);
    let offer = &b.view()["suggestions"][0];
    let e = &b.e;
    let role = "builtin-devdesk-role-administrator:2";
    let proposer = cmd(
        e,
        "agent.create",
        None,
        json!({"name":"Target improver","role_ref":role,
        "capability_ref":crate::runtime::kernel_shipped("builtin-capability-agent-improvement"),"data":{}}),
    )
    .unwrap();
    let (proposal, feedback, evaluation) = approval_fixture::approval_flows(e, role);
    let (doc, path) = approval_fixture::broken_handoff(e);
    let draft = cmd(
        e,
        "workflow.create",
        None,
        json!({"name":"Target baseline","document":doc}),
    )
    .unwrap();
    let baseline = cmd(e, "workflow.publish", draft["id"].as_str(), json!({})).unwrap();
    let project = &b.addr.project_id;
    cmd(e,"project.configuration.update",Some(project),json!({"workflow_ref":baseline["id"],
        "role_agent_bindings":{role:proposer["id"]},
        "harness_permission_ref":"builtin-permission-harness-full-access:2","sandbox_permission_ref":"builtin-permission-sandbox-full-access:2",
        "orchestration":{"mode":"rust"},"test_configuration":runtime::fixture_test_configuration()})).unwrap();
    let settings = json!({"enabled":true,"baseline_ref":baseline["id"],"proposer_ref":proposer["id"],
        "proposal_workflow_ref":proposal,"evaluation":evaluation,"required_skill_refs":["builtin-skill-agent-improvement:1"],
        "feedback_workflow_ref":feedback,"failure_code":"invalid_output","failure_step":"capture",
        "verification_cases":approval_fixture::approval_cases(),"editable_fields":{path:["devdesk-smoke"]},"max_attempts":1,
        "peer_suggestion":{"session_id":b.addr.session_id,"message_id":offer["id"],"digest":offer["digest"]}});
    let configure = |payload: Value, revision| {
        e.execute(
            "workflow.improvement.configure",
            Command {
                target: Some(project.clone()),
                expected_revision: Some(revision),
                ..super::cmd(payload)
            },
        )
    };
    assert!(configure(settings.clone(), 0).is_err());
    submit(
        &b,
        json!({"learning":{"action":"evaluate","offer_id":offer["id"],"digest":offer["digest"],"reason":"Local issue confirmed"}}),
    );
    let mut unchecked = settings.clone();
    unchecked.as_object_mut().unwrap().remove("evaluation");
    assert!(configure(unchecked, 0).is_err());
    let accepted = configure(settings.clone(), 0).unwrap();
    let source = &accepted["policy"]["delegation"]["peer_suggestion"];
    assert_eq!(source["source_project"], a.addr.project_id);
    assert_eq!(source["offer"]["result_digest"], *hash);
    assert_ne!(source["decision"], offer["id"]);
    until(&a, &b, || a.view()["suggestions"][1]["incoming"] == true);
    submit(
        &a,
        json!({"learning":{"action":"withdraw","offer_id":offer["id"],"digest":offer["digest"],"reason":"Updated obligations"}}),
    );
    // Even before the withdrawal notice arrives, the sender no longer authorizes adoption.
    assert!(configure(settings, 1).is_err());
    let local = e
        .query(
            "query.workflow_improvement",
            &json!({"project_id":project}),
            0,
        )
        .unwrap();
    assert_eq!(local["revision"], 1);
    assert_eq!(local["data"]["baseline_ref"], baseline["id"]);
}
