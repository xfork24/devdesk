//! One acceptance run, adopted by both sides: the implementer project keeps the
//! Host's receipt of a passed candidate, the delivery carries it with the
//! captured products, and the delegating project adopts it without a trial.
//! The trial itself is replaced by a recorded result; everything around it
//! (ledger, materials, cross-project grants, binding) is the real code.
use super::*;
use crate::workspace::Workspace;
use devdesk_core::workflow_delegation as ledger;
use devdesk_domain::MaterialRef;
use protocol::Trust;

const CANDIDATE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DELIVERED: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TREE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn create(w: &Workspace, title: &str) -> String {
    w.dispatch(
        "project.create",
        json!({"command_id":devdesk_core::id(),"payload":{"title":title}}),
    )
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn trial_result(product: &str) -> Value {
    json!({"archive_sha256":CANDIDATE,"domain":{"id":"report","version":"1.0.0"},
        "trial":{"kind":"service","archive_sha256":CANDIDATE,"digest":CANDIDATE,"passed":true,
            "cases":[{"digest":CANDIDATE,"status":"completed",
                "actual":{"report":{"name":"日报.xlsx","sha256":product}}}]}})
}

#[test]
fn a_passed_candidate_receipt_is_adopted_by_the_delegating_project() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let delegating = create(&w, "领域接入");
    let implementing = create(&w, "软件开发");
    let source = w.project_engine(Some(&delegating)).unwrap();
    let target = w.project_engine(Some(&implementing)).unwrap();
    let criteria = json!({"package_id":"report",
        "verification":{"kind":"service","cases":[{"kind":"positive"}]}});
    let id = "d".repeat(64);
    let ticket = json!({"id":id,"request":{"destination":implementing},
        "source_basis":{"acceptance_criteria":criteria}});

    // The candidate check captured one product file.
    let scratch = tempfile::tempdir().unwrap();
    let captured = scratch.path().join("products");
    std::fs::create_dir(&captured).unwrap();
    let bytes = b"daily report".to_vec();
    let product = MaterialRef::digest(&bytes);
    std::fs::write(captured.join(&product), &bytes).unwrap();
    let tree = json!(TREE);
    let toolchain = trial_toolchain::current().unwrap();
    let stale = json!({"runner_sha256":"old"});
    handoff::receipt::keep(&target, &ticket, &tree, &json!({}), &captured, &stale).unwrap();
    let query = json!({"source_manifest_digest":TREE,"archive_sha256":DELIVERED});
    assert_eq!(
        handoff::receipt::find(&target, &ticket, &query).unwrap()["status"],
        "absent"
    );
    handoff::receipt::keep(
        &target,
        &ticket,
        &tree,
        &trial_result(&product),
        &captured,
        &toolchain,
    )
    .unwrap();
    // A second check of the same tree keeps the first receipt.
    handoff::receipt::keep(&target, &ticket, &tree, &json!({}), &captured, &toolchain).unwrap();

    // The delivery is built from the same tree.
    let proof = json!({"source_manifest_digest":TREE,"archive_sha256":DELIVERED});
    let mut package = proof.clone();
    package["acceptance_receipt"] = handoff::receipt::find(&target, &ticket, &proof).unwrap();
    assert_eq!(package["acceptance_receipt"]["status"], "issued");
    handoff::receipt::share(&target, &source, &id, &mut package).unwrap();
    let grant: MaterialRef =
        serde_json::from_value(package["acceptance_receipt"]["products"][&product].clone())
            .unwrap();
    assert_eq!(grant.project_id, delegating);

    // The delegating side adopts it and gets the product without a trial.
    let build =
        release::receipt::adopt(&package, &criteria, DELIVERED, &toolchain, Trust::External)
            .unwrap();
    assert_eq!(build["trial"]["digest"], DELIVERED);
    let local = tempfile::tempdir().unwrap();
    let products = local.path().join("products");
    release::receipt::materialize(&source, &delegating, &package, &products).unwrap();
    assert_eq!(std::fs::read(products.join(&product)).unwrap(), bytes);

    // A delivery from a different tree carries no receipt, only the reason.
    let merged = json!({"source_manifest_digest":"e".repeat(64),"archive_sha256":DELIVERED});
    let absent = handoff::receipt::find(&target, &ticket, &merged).unwrap();
    assert_eq!(absent["status"], "absent");
    let mut other = merged.clone();
    other["acceptance_receipt"] = absent;
    assert!(
        release::receipt::adopt(&other, &criteria, DELIVERED, &toolchain, Trust::External)
            .unwrap_err()
            .contains("源码树")
    );
    assert!(
        ledger::get(
            &target,
            &format!(
                "receipt:{id}:{TREE}:{}",
                devdesk_domain::configuration_hash(&(&criteria, &toolchain))
            )
        )
        .unwrap()
        .is_some()
    );
}
