//! One acceptance run, adopted by both sides: the implementer project keeps the
//! Host's receipt of a passed candidate, the delivery carries it with the
//! captured products, and the delegating project adopts it without a trial.
//! The trial itself is replaced by a recorded result; everything around it
//! (ledger, materials, cross-project grants, binding) is the real code.
use super::*;
use crate::workspace::Workspace;
use devdesk_domain::MaterialRef;
use protocol::Trust;
use std::cell::Cell;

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
    let criteria = handoff::acceptance::example(&["positive"]);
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
        handoff::content::package(&[
            (handoff::content::MANIFEST, &manifest),
            ("services/a/handler.mjs", code),
        ])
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
    // A second check of the same package finds the receipt and needs no trial.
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

/// What the runner replies for the stored cases of `criteria`.
fn reply(criteria: &Value, recognized: bool, restarted: bool) -> Value {
    let rows: Vec<Value> = criteria["verification"]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, case)| {
            let mut row = json!({"kind":case["kind"],"passed":true,"status":"completed",
                "digest":CANDIDATE,"request_id":format!("r{i}"),"operations":["service.submit","service.get"]});
            if recognized {
                row["recognition"] = json!([{"operation":"recognize",
                    "engines":[{"engine":"local_model","extension":"ocr.local/1"}]}]);
            }
            row
        })
        .collect();
    let mut trial = json!({"kind":"service","archive_sha256":CANDIDATE,"digest":CANDIDATE,
        "passed":true,"cases":rows,"scenarios":release::evidence::sound_scenarios()});
    if restarted {
        trial["cases"][0]["restart_verified"] = json!(true);
    }
    json!({"ok":true,"result":{"archive_sha256":CANDIDATE,"domain":{"id":"demo","version":"1.0.0"},"trial":trial}})
}

/// A signed delegation of a service that recognizes files and keeps state, and
/// a package manifest that meets it.
fn delegation(destination: &str) -> (Value, Value) {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("package_acceptance_cases.json")).unwrap();
    let case = cases.iter().find(|c| c["accept"] == true).unwrap();
    let (mut criteria, mut contract, mut manifest) = (
        case["criteria"].clone(),
        case["signed_contract"].clone(),
        case["manifest"].clone(),
    );
    let operations = json!({"keep":{"kind":"command","target":"domain.entity.put",
        "effect":"state_put","fixed":{"type_ref":"demo.item:1"}}});
    for service in [
        &mut criteria["service"],
        &mut contract["service_schema"],
        &mut manifest["services"][0],
    ] {
        service["materials"] = json!(["recognize"]);
        service["operations"] = operations.clone();
    }
    let file = json!([{"name":"a.png","sha256":TREE}]);
    criteria["verification"] = json!({"kind":"service","service":"demo.report","version":1,
        "business_id":"daily","cases":[
            {"kind":"positive","input":{"a":"1","b":1},"files":file,"expected":{}},
            {"kind":"regression","input":{"a":"2","b":2},"files":file,"expected":{}}]});
    let ticket = json!({"id":"d".repeat(64),"request":{"destination":destination,"revision":1},
        "source_basis":{"confirmation_id":"signed","digest":"d","contract":contract,
            "acceptance_criteria":criteria}});
    (ticket, manifest)
}

/// The implementing side's check of the cases with a runner that replies `reply`.
fn check(
    ticket: &Value,
    kept: Option<Value>,
    reply: &dyn Fn() -> Value,
) -> devdesk_domain::Result<handoff::candidate::Tried> {
    let criteria = &ticket["source_basis"]["acceptance_criteria"];
    let signed = handoff::candidate::signed(ticket, criteria);
    handoff::candidate::settle(
        kept,
        &handoff::candidate::Local {
            run: &|| Ok(reply()),
            gaps: &|trial| release::evidence::trial_gaps(&signed, &criteria["verification"], trial),
        },
    )
}

/// N5: the receipt was issued on passed cases alone. The missing restart check
/// then surfaced in the delegating side's build, which ran the cases again.
#[test]
fn a_checkpoint_without_its_restart_check_is_refused_on_the_developers_side() {
    let (ticket, _) = delegation("software");
    let criteria = &ticket["source_basis"]["acceptance_criteria"];
    let skipped = check(&ticket, None, &|| reply(criteria, true, false)).unwrap_err();
    assert!(skipped.message.starts_with("[E11]"), "{}", skipped.message);
    assert!(skipped.message.contains("acceptance.restart"));
    // The runner skipped it: the step is retried, nobody changes the code.
    assert_eq!(skipped.code, "trial_unavailable");
    assert!(skipped.execution_failure.is_some());

    let canned = check(&ticket, None, &|| reply(criteria, false, false)).unwrap_err();
    assert_eq!(canned.code, "invalid_params");
    assert!(canned.message.contains("acceptance.recognition"));
    assert!(canned.message.contains("acceptance.restart"), "all at once");

    let sound = check(&ticket, None, &|| reply(criteria, true, true)).unwrap();
    assert!(sound.ran);
    // A receipt an earlier Host issued without the evidence is not relied on.
    let old = reply(criteria, true, false)["result"].clone();
    assert!(
        check(&ticket, Some(old), &|| reply(criteria, true, true))
            .unwrap()
            .ran
    );
    assert!(
        !check(&ticket, Some(sound.result), &|| unreachable!())
            .unwrap()
            .ran
    );
}

/// Standard 2: from the implementation checkpoint to a finished build, through a
/// second check before publishing, the delivered build and a retried and a
/// repeated onboarding build, every check runs exactly once.
#[test]
fn a_fault_free_delivery_runs_each_check_once() {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let (delegating, implementing) = (create(&w, "接入"), create(&w, "研发"));
    let source = w.project_engine(Some(&delegating)).unwrap();
    let target = w.project_engine(Some(&implementing)).unwrap();
    let (ticket, manifest) = delegation(&implementing);
    let criteria = ticket["source_basis"]["acceptance_criteria"].clone();
    let toolchain = trial_toolchain::current().unwrap();
    let (cases, compared_here, holdouts) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let compared = || handoff::acceptance::COMPARED.with(Cell::get) + compared_here.get();
    let before = compared();
    let archive = |commit: &str| {
        let manifest = json!({"id":"demo","source":{"commit":commit}}).to_string();
        handoff::content::package(&[(handoff::content::MANIFEST, &manifest)])
    };
    let tree = json!(TREE);
    let captured = root.path().join("nothing-captured");

    // The candidate check, at the checkpoint and again before publishing.
    let candidate = archive("candidate");
    let content = handoff::content::digest(&candidate).unwrap();
    let mut proof = json!({"commit":"c"});
    let rules = handoff::contract::candidate(&ticket, &manifest, &mut proof, None).unwrap();
    for _ in 0..2 {
        let kept =
            handoff::receipt::kept_result(&target, &ticket, &tree, &content, &toolchain).unwrap();
        let tried = check(&ticket, kept, &|| {
            cases.set(cases.get() + 1);
            reply(&criteria, true, true)
        })
        .unwrap();
        if tried.ran {
            let checked = handoff::receipt::Checked {
                source_tree: &tree,
                content: &content,
                rules: rules.clone(),
                result: &tried.result,
                captured: &captured,
                toolchain: &toolchain,
            };
            handoff::receipt::keep(&target, &ticket, &checked).unwrap();
        }
    }

    // The delivery is built from the merged commit of the same tree.
    let delivered = archive("merged");
    let mut package =
        json!({"source_manifest_digest":TREE,"archive_sha256":MaterialRef::digest(&delivered)});
    let settled = handoff::receipt::settled_rules(&target, &ticket, &package, &delivered).unwrap();
    assert_eq!(settled.as_ref(), Some(&rules));
    handoff::contract::candidate(&ticket, &manifest, &mut proof, settled).unwrap();
    package["acceptance_receipt"] =
        handoff::receipt::find(&target, &ticket, &package, &delivered).unwrap();

    // The delegating side builds, fails for an outside reason, retries, and is
    // sent back once more with the same content.
    let mut definition = handoff::candidate::signed(&ticket, &criteria);
    definition["verification"]["cases"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"holdout","input":{"a":"3","b":3},"expected":{}}));
    for _ in 0..3 {
        let (_, record) = release::delivered::settle(
            &release::delivered::Delivery {
                package: &package,
                ticket: &ticket,
                criteria: &criteria,
                trust: Trust::Internal,
            },
            &delivered,
            &toolchain,
            &release::delivered::Local {
                compare: &|| {
                    compared_here.set(compared_here.get() + 1);
                    Ok(())
                },
                run: &|| {
                    cases.set(cases.get() + 1);
                    Ok(reply(&criteria, true, true)["result"].clone())
                },
                gaps: &|trial| {
                    release::evidence::trial_gaps(&definition, &criteria["verification"], trial)
                },
                materialize: &|_| Ok(()),
            },
        )
        .unwrap();
        assert_eq!(record["mode"], "adopted");
        let sealed = release::kept_holdout::identity(&delivered, &definition, &toolchain).unwrap();
        release::kept_holdout::settle(&source, &sealed, || {
            holdouts.set(holdouts.get() + 1);
            Ok((json!({"passed":true,"cases":1}), None))
        })
        .unwrap();
    }
    assert_eq!(
        (cases.get(), compared() - before, holdouts.get()),
        (1, 1, 1),
        "public cases, contract comparison, hold-out"
    );
}
