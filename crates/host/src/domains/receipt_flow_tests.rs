//! One acceptance run, adopted by both sides: the implementer project keeps the
//! Host's receipt of a passed candidate, the delivery carries it with the
//! captured products, and the delegating project adopts it without a trial.
//! The trial itself is replaced by a recorded result; everything around it
//! (ledger, materials, cross-project grants, binding) is the real code.
use super::*;
use crate::workspace::Workspace;
use devdesk_domain::MaterialRef;
use protocol::Trust;

const CANDIDATE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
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
            "cases":[{"digest":CANDIDATE,"kind":"positive","passed":true,"status":"completed",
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
        "source_basis":{"confirmation_id":"signed","digest":"d","acceptance_criteria":criteria}});

    // The candidate check captured one product file.
    let scratch = tempfile::tempdir().unwrap();
    let captured = scratch.path().join("products");
    std::fs::create_dir(&captured).unwrap();
    let bytes = b"daily report".to_vec();
    let product = MaterialRef::digest(&bytes);
    std::fs::write(captured.join(&product), &bytes).unwrap();
    let tree = json!(TREE);
    let toolchain = trial_toolchain::current().unwrap();
    let archive = |commit: &str, code: &str| {
        let manifest = json!({"id":"report","source":{"commit":commit}}).to_string();
        handoff::content::package(&[("domain.json", &manifest), ("services/a/handler.mjs", code)])
    };
    let (candidate, delivered) = (archive("candidate", "a"), archive("merged", "a"));
    let content = handoff::content::digest(&candidate).unwrap();
    let rules: Vec<Value> = handoff::acceptance::RULES
        .iter()
        .map(|rule| {
            json!({"rule":rule,"result":if matches!(*rule, "R8" | "R10" | "R11") { "not_applicable" } else { "passed" }})
        })
        .collect();
    let result = trial_result(&product);
    let keep = |result: &Value, content: &str, toolchain: &Value| {
        handoff::receipt::keep(
            &target,
            &ticket,
            &handoff::receipt::Checked {
                source_tree: &tree,
                content,
                rules: json!(rules),
                result,
                captured: &captured,
                toolchain,
            },
        )
    };
    let delivery = |tree: &str, bytes: &[u8]| json!({"source_manifest_digest":tree,"archive_sha256":MaterialRef::digest(bytes)});
    let proof = delivery(TREE, &delivered);
    let find = |proof: &Value, bytes: &[u8]| {
        handoff::receipt::find(&target, &ticket, proof, bytes).unwrap()
    };
    // A receipt of other verdict logic, or a partial one, answers nothing.
    let stale = json!({"rules_version":"0.0.1","runner_sha256":TREE});
    keep(&result, &content, &stale).unwrap();
    assert_eq!(find(&proof, &delivered)["status"], "absent");
    assert!(keep(&json!({}), &content, &toolchain).is_err());
    assert_eq!(find(&proof, &delivered)["status"], "absent");
    keep(&result, &content, &toolchain).unwrap();
    // A second check of the same package keeps the first receipt and needs no trial.
    keep(&json!({}), &content, &toolchain).unwrap();
    let kept = |content: &str| {
        handoff::receipt::kept_result(&target, &ticket, &tree, content, &toolchain).unwrap()
    };
    assert_eq!(kept(&content), Some(result.clone()));
    assert_eq!(kept(TREE), None);

    // The delivery is built from the same tree.
    let mut package = proof.clone();
    package["acceptance_receipt"] = find(&proof, &delivered);
    assert_eq!(package["acceptance_receipt"]["status"], "issued");
    handoff::receipt::share(&target, &source, &id, &mut package).unwrap();
    let grant: MaterialRef =
        serde_json::from_value(package["acceptance_receipt"]["products"][&product].clone())
            .unwrap();
    assert_eq!(grant.project_id, delegating);

    // The delegating side adopts it and gets the product without a trial.
    let sha = MaterialRef::digest(&delivered);
    let adopted = release::receipt::adopt_delivery(
        &package,
        &ticket,
        &delivered,
        &toolchain,
        Trust::External,
    )
    .unwrap();
    assert_eq!(adopted.build["trial"]["digest"], json!(sha));
    assert_eq!(adopted.rules, json!(rules));
    assert_eq!(
        release::receipt::adopt(&package, &criteria, &sha, &toolchain, Trust::External).unwrap(),
        adopted.build
    );
    let local = tempfile::tempdir().unwrap();
    let products = local.path().join("products");
    release::receipt::materialize(&source, &delegating, &package, &products).unwrap();
    assert_eq!(std::fs::read(products.join(&product)).unwrap(), bytes);

    // A delivery from a different tree, or one that packs other content, carries
    // no receipt, only the reason.
    let changed = archive("merged", "b");
    for (proof, bytes, why) in [
        (delivery(&"e".repeat(64), &delivered), &delivered, "源码树"),
        (delivery(TREE, &changed), &changed, "内容"),
    ] {
        let mut other = proof.clone();
        other["acceptance_receipt"] = find(&proof, bytes);
        assert_eq!(other["acceptance_receipt"]["status"], "absent");
        assert!(
            release::receipt::adopt_delivery(&other, &ticket, bytes, &toolchain, Trust::External)
                .unwrap_err()
                .contains(why)
        );
    }
}
