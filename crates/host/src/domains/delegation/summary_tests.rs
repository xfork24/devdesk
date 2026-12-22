//! The worklist polls every delegation of a project. It needs who the work went
//! to and where it stands, not the evidence frozen with each request.
use super::*;

const ID: &str = "d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1d1";

fn project(w: &Workspace, title: &str) -> String {
    w.dispatch(
        "project.create",
        json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":title}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn scene() -> (tempfile::TempDir, Arc<Workspace>, String, String) {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let source = project(&w, "arch-utilities");
    let destination = project(&w, "arch-utilities");
    let image = "A".repeat(200_000);
    let row = json!({"id":ID,"source":source,"root":"source-root","status":"accepted","revision":1,
        "request":{"destination":destination,"entry":"package","request_key":"arch-utilities",
            "data":{"title":"生成日报","initial_requirement":"核对缺失字段。","sample":image}},
        "source_basis":{"confirmation_id":"signed","acceptance_criteria":{"verification":image}},
        "report_digest":"digest","report":{"status":"completed"},"deadline":7});
    for (owner, key) in [(&source, "out"), (&destination, "in")] {
        w.project_engine(Some(owner))
            .unwrap()
            .store
            .extension_state_put(ledger::NAMESPACE, &format!("{key}:{ID}"), Some(0), &row)
            .unwrap();
    }
    (root, w, source, destination)
}

fn query(w: &Workspace, p: Value) -> Value {
    dispatch(
        w,
        "query.workflow_delegation",
        &p,
        workspace::RequestOrigin::Fixture,
    )
    .unwrap()
}

#[test]
fn a_summary_names_the_other_party_and_leaves_the_frozen_evidence_out() {
    let (_root, w, source, destination) = scene();
    for (owner, view, other) in [
        (&source, "sent", &destination),
        (&destination, "received", &source),
    ] {
        let page = query(&w, json!({"project_id":owner,"view":view,"summary":true}));
        let row = &page["items"][0];
        assert_eq!(row["revision"], 1);
        let value = &row["value"];
        assert_eq!(value["id"], ID);
        assert_eq!(value["status"], "accepted");
        assert_eq!(value["report"]["status"], "completed");
        assert_eq!(value["report_digest"], "digest");
        assert_eq!(value["source_basis"], json!({"confirmation_id":"signed"}));
        assert_eq!(
            value["request"],
            json!({"destination":destination,"entry":"package","request_key":"arch-utilities",
                "data":{"title":"生成日报","initial_requirement":"核对缺失字段。"}})
        );
        assert_eq!(
            value["peer"],
            json!({"project_id":other,"title":"arch-utilities","domain_id":null})
        );
        assert!(page.to_string().len() < 2_000, "{view}");
    }
}

#[test]
fn a_domain_page_does_not_learn_the_other_projects_name() {
    let (_root, w, source, _) = scene();
    let page = dispatch(
        &w,
        "query.workflow_delegation",
        &json!({"project_id":source,"view":"sent","summary":true}),
        workspace::RequestOrigin::DomainFrame("fixture-domain"),
    )
    .unwrap();
    assert!(page["items"][0]["value"]["peer"].is_null());
}

#[test]
fn a_read_only_session_reads_the_summary_without_the_other_projects_name() {
    let (_root, w, source, _) = scene();
    let page = dispatch(
        &w,
        "query.workflow_delegation",
        &json!({"project_id":source,"view":"sent","summary":true}),
        workspace::RequestOrigin::Client,
    )
    .unwrap();
    assert_eq!(page["items"][0]["value"]["status"], "accepted");
    assert!(page["items"][0]["value"]["peer"].is_null());
}

#[cfg(feature = "builtin-engineering")]
#[test]
fn a_disabled_domain_does_not_hide_the_delegations_sent_to_it() {
    let (_root, w, source, destination) = scene();
    let packages = w.domain_packages().unwrap();
    let (digest, epoch) = packages
        .activate_for_test(include_bytes!(
            "../../../../../tests/fixtures/domain-packages/software-development-current.zip"
        ))
        .unwrap();
    packages.bind_project(&destination, &digest).unwrap();
    packages
        .deactivate(&digest, epoch, false, |_| Ok(()))
        .unwrap();
    let page = query(
        &w,
        json!({"project_id":source,"view":"sent","summary":true}),
    );
    assert_eq!(
        page["items"][0]["value"]["peer"]["domain_id"],
        "software-development"
    );
}

#[test]
fn the_exact_record_stays_available_one_at_a_time() {
    let (_root, w, source, _) = scene();
    let whole = query(
        &w,
        json!({"project_id":source,"view":"sent","delegation_id":ID}),
    );
    assert_eq!(
        whole["value"]["source_basis"]["acceptance_criteria"]["verification"]
            .as_str()
            .unwrap()
            .len(),
        200_000
    );
    // Agents and existing clients that never asked for a summary are unaffected.
    let list = query(&w, json!({"project_id":source,"view":"sent"}));
    assert_eq!(list["items"][0]["value"], whole["value"]);
}
