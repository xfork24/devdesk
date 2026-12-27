use super::*;
use crate::{domains::multi_domain_tests::test_archive, workspace::RequestOrigin};
use devdesk_core::{Command, id};

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}

fn service(name: &str, title: &str) -> Value {
    json!({"id":format!("{name}.check"),"version":1,"title":title,"handler":format!("{name}.check"),
        "input_schema":{"type":"object"},"modes":["interactive"]})
}

fn enable(workspace: &Workspace, name: &str, version: &str, service: Value) -> String {
    let packages = workspace.domain_packages().unwrap();
    let installed = packages
        .install(&test_archive(name, version, Some(service)))
        .unwrap();
    let digest = installed["digest"].as_str().unwrap().to_owned();
    packages
        .activate(&digest, packages.epoch().unwrap(), |_| Ok(()), |_| Ok(()))
        .unwrap();
    workspace
        .create_project(
            RequestOrigin::Fixture,
            Command {
                command_id: id(),
                target: None,
                expected_revision: None,
                payload: json!({"title":name}),
            },
            |project| packages.bind_project(project, &digest),
        )
        .unwrap();
    digest
}

fn enabled(workspace: &Workspace) -> Value {
    let status = workspace.domain_packages().unwrap().status().unwrap();
    json!(
        status["domains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| json!([d["id"], d["version"]]))
            .collect::<Vec<_>>()
    )
}

#[test]
fn builtin_package_options_name_a_directory() {
    assert!(builtin(&args(&["--data", "d"])).unwrap().is_none());
    let report = builtin(&args(&["--builtin-packages", "p"]))
        .unwrap()
        .unwrap();
    assert_eq!((report.directory, report.enable), ("p".into(), false));
    let enable = builtin(&args(&[
        "--enable-builtin-packages",
        "--builtin-packages",
        "p",
    ]));
    assert!(enable.unwrap().unwrap().enable);
    for wrong in [
        vec!["--enable-builtin-packages"],
        vec!["--builtin-packages"],
        vec!["--builtin-packages", "--enable-builtin-packages"],
    ] {
        assert!(builtin(&args(&wrong)).is_err(), "{wrong:?}");
    }
}

#[test]
fn trial_options_become_the_two_variables_once() {
    let root = tempfile::tempdir().unwrap();
    let browser = root.path().join("browser");
    std::fs::write(&browser, b"").unwrap();
    let (web, browser) = (
        root.path().canonicalize().unwrap(),
        browser.canonicalize().unwrap(),
    );
    let given = args(&[
        "--trial-web-root",
        web.to_str().unwrap(),
        "--trial-browser",
        browser.to_str().unwrap(),
    ]);
    assert_eq!(trial_environment(&args(&[]), |_| None).unwrap(), None);
    assert_eq!(
        trial_environment(&given, |_| Some("other".into())).unwrap(),
        Some(vec![
            ("DEVDESK_TRIAL_WEB_ROOT", web.clone()),
            ("DEVDESK_TRIAL_BROWSER_BIN", browser.clone())
        ]),
        "an option wins over the environment"
    );
    // The replaced process finds its environment already set and goes on.
    let set = |name: &str| {
        Some(if name.ends_with("ROOT") {
            web.clone().into()
        } else {
            browser.clone().into()
        })
    };
    assert_eq!(trial_environment(&given, set).unwrap(), None);
    assert!(trial_environment(&given[..2], |_| None).is_err());
    let missing = args(&[
        "--trial-web-root",
        "/nowhere",
        "--trial-browser",
        "/nowhere",
    ]);
    assert!(
        trial_environment(&missing, |_| None)
            .unwrap_err()
            .message
            .contains("--trial-web-root")
    );
}

#[test]
fn a_start_enables_newer_packages_and_lists_what_needs_a_new_authorization() {
    let root = tempfile::tempdir().unwrap();
    let supplied = tempfile::tempdir().unwrap();
    std::fs::write(
        supplied.path().join("orders.zip"),
        test_archive("orders", "1.1.0", Some(service("orders", "v2"))),
    )
    .unwrap();
    let open =
        || Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let workspace = open();
    enable(&workspace, "orders", "1.0.0", service("orders", "v1"));
    let old = json!([["orders", "1.0.0"]]);
    assert_eq!(enabled(&workspace), old);

    // Without the option a start reports the drift and changes nothing.
    let report = apply(&workspace, supplied.path(), false).unwrap();
    assert_eq!(report["packages"][0]["state"], "outdated", "{report}");
    assert_eq!(report["packages"][0]["enabled_version"], "1.0.0");
    assert_eq!(report["packages"][0]["supplied_version"], "1.1.0");
    assert_eq!(enabled(&workspace), old);

    let report = apply(&workspace, supplied.path(), true).unwrap();
    assert_eq!(report["packages"][0]["state"], "enabled", "{report}");
    let activated = &report["packages"][0];
    assert_eq!(activated["previous_version"], "1.0.0");
    assert_eq!(activated["enabled_version"], "1.1.0");
    assert_ne!(activated["previous_digest"], activated["enabled_digest"]);
    assert_eq!(activated["enabled_digest"], activated["supplied_digest"]);
    assert_eq!(enabled(&workspace), json!([["orders", "1.1.0"]]));
    assert_eq!(report["renewals"], json!([]));

    // It survives a restart, and the next start has nothing left to do.
    drop(workspace);
    let workspace = open();
    assert_eq!(enabled(&workspace), json!([["orders", "1.1.0"]]));
    let report = apply(&workspace, supplied.path(), true).unwrap();
    assert_eq!(report["packages"][0]["state"], "current");
}

#[test]
fn a_data_set_another_host_holds_is_never_touched() {
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    enable(&workspace, "orders", "1.0.0", service("orders", "v1"));
    let before = workspace.domain_packages().unwrap().epoch().unwrap();
    // Packages are compared only after the data set was opened, and that needs its lock.
    let refused = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters());
    assert_eq!(refused.err().unwrap().code, "dataset_locked");
    assert_eq!(
        workspace.domain_packages().unwrap().epoch().unwrap(),
        before
    );
}
