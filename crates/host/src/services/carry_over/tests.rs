//! Neutral packages stand for the built-in ones: `alpha` calls `beta`.
use super::*;
use crate::{domains::multi_domain_tests::test_archive, workspace::RequestOrigin};
use devdesk_core::Command;

struct Site {
    _data: tempfile::TempDir,
    supplied: tempfile::TempDir,
    w: Arc<Workspace>,
    spec: Value,
}

fn provider(input: Value) -> Value {
    json!({"id":"beta.check","version":1,"title":"Check","handler":"beta.check","internal":true,
        "input_schema":input,"modes":["interactive"]})
}

fn consumer(title: &str, workflow: &str) -> Value {
    json!({"id":"alpha.check","version":1,"title":title,"handler":"alpha.check",
        "input_schema":{"type":"object"},"modes":["interactive"],
        "dependencies":[{"service":"beta.check","version":1}],
        "operations":{"launch":{"kind":"command","target":"domain.workflow.start",
            "fixed":{"workflow_ref":workflow}}}})
}

fn install(w: &Workspace, name: &str, version: &str, service: Value) -> String {
    let packages = w.domain_packages().unwrap();
    let installed = packages
        .install(&test_archive(name, version, Some(service)))
        .unwrap();
    let digest = text(&installed, "digest").unwrap().to_owned();
    packages
        .activate(&digest, packages.epoch().unwrap(), |_| Ok(()), |_| Ok(()))
        .unwrap();
    digest
}

fn project(w: &Workspace, name: &str, digest: &str) -> String {
    let command = Command {
        command_id: uid(),
        target: None,
        expected_revision: None,
        payload: json!({"title":name}),
    };
    let row = w
        .create_project(RequestOrigin::Fixture, command, |id| {
            w.domain_packages()?.bind_project(id, digest)
        })
        .unwrap();
    text(&row, "id").unwrap().to_owned()
}

impl Site {
    /// Both packages at 1.0.0, with an approved binding from `alpha` to `beta`.
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(data.path(), crate::test_runtime::adapters()).unwrap();
        let beta = install(&w, "beta", "1.0.0", provider(json!({"type":"object"})));
        let target = project(&w, "beta", &beta);
        let alpha = install(&w, "alpha", "1.0.0", consumer("Check", "alpha.flow:1"));
        let source = project(&w, "alpha", &alpha);
        let spec = json!({"service":"alpha.check","version":1,"project_id":source,"enabled":true,
            "target_project_id":target,"target_service":"beta.check","target_version":1});
        Ledger::open(&w)
            .unwrap()
            .write(|tx| {
                let op = Access::authorize(tx, &Credential::Local("op".into(), true), &spec)?;
                registry::admin(tx, &w, &op, "service.bind", &spec)
            })
            .unwrap();
        Self {
            _data: data,
            supplied: tempfile::tempdir().unwrap(),
            w,
            spec,
        }
    }

    fn supply(&self, name: &str, version: &str, service: Value) {
        std::fs::write(
            self.supplied.path().join(format!("{name}.zip")),
            test_archive(name, version, Some(service)),
        )
        .unwrap();
    }

    /// A start of a Host that brings the supplied packages and enables them.
    fn start(&self) -> Value {
        crate::startup::apply(&self.w, self.supplied.path(), true).unwrap()
    }

    fn status(&self) -> Value {
        let project = text(&self.spec, "project_id").unwrap();
        binding_status(&self.w, project, "alpha.check", 1).unwrap()[0].clone()
    }

    fn stored(&self) -> Value {
        let rows = Ledger::open(&self.w)
            .unwrap()
            .read()
            .entries("binding")
            .unwrap();
        assert_eq!(rows.len(), 1);
        rows[0].1.clone()
    }
}

#[test]
fn a_builtin_upgrade_with_the_same_contract_keeps_its_bindings() {
    let site = Site::new();
    let approved = site.stored();
    // The new releases reword texts and start the next revision of a workflow.
    let mut reworded = consumer("Check again", "alpha.flow:2");
    reworded["description"] = json!("Checks one delivery");
    reworded["slo"] = json!([{"metric":"completion_p95","target":600}]);
    reworded["examples"] = json!([{"title":"One","input":{}}]);
    site.supply("alpha", "1.1.0", reworded);
    site.supply(
        "beta",
        "1.1.0",
        provider(json!({"type":"object","description":"reworded"})),
    );
    let report = site.start();
    assert_eq!(report["renewals"], json!([]), "{report}");
    assert_eq!(report["carried"].as_array().unwrap().len(), 1);
    assert_eq!(site.status()["status"], "bound");
    // Calls that already run name the binding, so it stays the same one.
    let carried = site.stored();
    assert_eq!(carried["binding_id"], approved["binding_id"]);
    assert_eq!(carried["subject"], approved["subject"]);
    let record = &carried["carried"][0];
    assert_eq!(record["consumer_package"]["from"], approved["consumer"]);
    assert_eq!(record["consumer_package"]["to"], carried["consumer"]);
    assert_eq!(record["provider_package"]["from"], approved["digest"]);
    assert_eq!(record["provider_package"]["to"], carried["digest"]);
    // The next start has nothing left to carry.
    assert_eq!(site.start()["carried"], json!([]));
    assert_eq!(site.stored(), carried);
}

#[test]
fn a_changed_contract_still_waits_for_the_operator() {
    let narrower = provider(json!({"type":"object","required":["day"]}));
    let mut wider = consumer("Check", "alpha.flow:1");
    wider["operations"]["save"] = json!({"kind":"command","target":"domain.entity.put"});
    let other = consumer("Check", "alpha.other:1");
    for (name, changed) in [("beta", narrower), ("alpha", wider), ("alpha", other)] {
        let site = Site::new();
        let approved = site.stored();
        site.supply(name, "1.1.0", changed);
        let report = site.start();
        assert_eq!(report["carried"], json!([]), "{report}");
        assert_eq!(report["renewals"][0]["kind"], "binding", "{report}");
        assert_eq!(site.status()["status"], "stale");
        assert_eq!(site.stored(), approved);
    }
}

#[test]
fn a_package_from_elsewhere_never_carries_its_binding_over() {
    let site = Site::new();
    install(&site.w, "beta", "1.1.0", provider(json!({"type":"object"})));
    // This Host brings another package, and an older one of this name.
    site.supply("beta", "1.0.0", provider(json!({"type":"object"})));
    site.supply("alpha", "1.0.0", consumer("Check", "alpha.flow:1"));
    assert_eq!(site.start()["carried"], json!([]));
    assert_eq!(site.status()["status"], "stale");
}

/// The services this checkout supplies, as they were when a request began and as
/// they are now: the revisions they start moved on, nothing else did.
#[test]
fn the_revisions_a_service_starts_are_not_part_of_its_contract() {
    let now: Value = serde_json::from_str(include_str!(
        "../../../../../plugins/domain-onboarding/services/lifecycle/service.json"
    ))
    .unwrap();
    let mut before = now.clone();
    before["operations"]["launch"]["fixed"] = json!({
        "workflow_ref":"domain-onboarding.onboarding:1",
        "standard_ref":"domain-onboarding.standard:1"});
    assert_ne!(before, now);
    assert_eq!(contract(&before), contract(&now));
    before["dependencies"].as_array_mut().unwrap().pop();
    assert_ne!(contract(&before), contract(&now));
}
