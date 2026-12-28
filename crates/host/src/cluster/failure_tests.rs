//! An error code is written where the error happens. Read the sources of the step path, so that
//! a code nobody classified fails here instead of stopping a request in production.
use devdesk_core::service_runtime::failure::registered;
use std::{collections::BTreeSet, fs, path::Path};

/// Everything a step of either host runs through, from the handler to the ledger.
const STEP_PATH: &[&str] = &[
    "src/cluster",
    "src/services/calls.rs",
    "src/services/operations",
    "src/services/operations.rs",
    "src/services/page_data.rs",
    "src/services/receipts.rs",
    "src/services/registry.rs",
    "src/services/requests.rs",
    "src/services/routing.rs",
    "src/services/runner",
    "src/services/runner.rs",
    "src/services/store.rs",
    "src/services/watching.rs",
    "src/services/workbench.rs",
    "src/services/workflow",
    "src/services/workflow.rs",
    "src/transport/material_delegate.rs",
    "src/transport/material_processor.rs",
    "src/transport/material_v4.rs",
    "src/transport/materials.rs",
    "src/transport/ocr_policy",
    "src/transport/ocr_policy.rs",
    "src/transport/recognition_batches.rs",
    "../adapters/src/domain_packages/invocation.rs",
    "../adapters/src/domain_packages/manifest.rs",
    "../adapters/src/domain_packages/project_scope.rs",
    "../adapters/src/domain_packages/wasm_worker.rs",
    "../adapters/src/domain_packages/worker.rs",
    "../adapters/src/harness/docker.rs",
    "../adapters/src/storage/service_cluster",
    "../adapters/src/storage/service_cluster.rs",
    "../core/src/entity/domain_entities.rs",
    "../core/src/service_binding",
    "../core/src/service_binding.rs",
    "../core/src/service_runtime",
    "../core/src/service_runtime.rs",
    "../core/src/service_transactions",
];

/// Endpoints and start-up code of a cluster. Their errors answer a caller or stop the process.
const NOT_A_STEP: &[&str] = &[
    "api.rs",
    "bridge.rs",
    "caller.rs",
    "check.rs",
    "check",
    "decision.rs",
    "desk.rs",
    "desk",
    "places.rs",
    "transport.rs",
    "executor.rs",
    "executor",
    "web.rs",
    "webhook.rs",
    "release.rs",
    "release",
    "schema.rs",
    "startup.rs",
    "deployment.rs",
    "policy.rs",
    "policy",
    "members.rs",
    "retention.rs",
    "background.rs",
    "driver.rs",
    "replay.rs",
    "inbox.rs",
    "wire.rs",
    // What operators see and do.
    "access.rs",
    "alerts.rs",
    "alerts",
    "audit.rs",
    "deliveries.rs",
    "findings.rs",
    "refusals.rs",
    "scrape.rs",
];

/// `docker.rs` also prepares containers for Agents. A handler never runs into these.
const NOT_HANDLERS: &[&str] = &["rebase_runtime_unavailable"];

fn sources(path: &Path, out: &mut Vec<String>) {
    let name = path.file_name().unwrap().to_str().unwrap();
    if NOT_A_STEP.contains(&name) || name.contains("test") {
        return;
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            sources(&entry.unwrap().path(), out);
        }
    } else if path.extension().is_some_and(|e| e == "rs") {
        let source = fs::read_to_string(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        // Modules keep their own tests at the end.
        let code = source.split("#[cfg(test)]\nmod ").next().unwrap();
        out.push(code.to_owned());
    }
}

/// The literal at the start of `rest`, if it has the shape of a code.
fn literal(rest: &str) -> Option<&str> {
    let text = rest.trim_start().strip_prefix('"')?;
    let code = &text[..text.find('"')?];
    let shaped = !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    shaped.then_some(code)
}

/// The last string of a call whose arguments start at `rest`.
fn last_argument(rest: &str) -> Option<&str> {
    let mut depth = 0;
    let end = rest.char_indices().find_map(|(at, c)| {
        depth += match c {
            '(' => 1,
            ')' if depth == 0 => return Some(at),
            ')' => -1,
            _ => 0,
        };
        None
    })?;
    let call = rest[..end].trim_end().trim_end_matches(',').trim_end();
    let body = call.strip_suffix('"')?;
    literal(&call[body.rfind('"')?..])
}

fn codes(source: &str) -> BTreeSet<String> {
    let after = |mark: &'static str| source.split(mark).skip(1);
    let mut found: BTreeSet<String> = [
        "err(",
        "Err(",
        "coded(",
        "ok_or(",
        "ok_or_else(|| ",
        "map_err(|_| ",
        "=> return Err(",
    ]
    .iter()
    .flat_map(|mark| after(mark).filter_map(literal))
    .map(str::to_owned)
    .collect();
    found.extend(
        after("checked(")
            .filter_map(last_argument)
            .map(str::to_owned),
    );
    // A field the cluster cannot read is reported as `invalid_<field>`.
    if source.contains("Outcome<") {
        found.extend(
            after("text(")
                .filter_map(last_argument)
                .map(|field| format!("invalid_{field}")),
        );
    }
    found
}

#[test]
fn every_error_a_step_can_end_with_has_a_class() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut read = Vec::new();
    for path in STEP_PATH {
        sources(&root.join(path), &mut read);
    }
    let missing: BTreeSet<_> = read
        .iter()
        .flat_map(|source| codes(source))
        .filter(|code| registered(code).is_none() && !NOT_HANDLERS.contains(&code.as_str()))
        .collect();
    assert_eq!(missing, BTreeSet::new());
}

#[test]
fn a_new_code_is_found_wherever_it_is_written() {
    let source = r#"
        checked(
            a["b"].as_str().is_some_and(|v| f(v, "text")),
            "new_checked",
        )?;
        x.ok_or("new_option")?; x.ok_or_else(|| err("new_error", "说明"))?;
        y.map_err(|_| "new_mapped")?; return Err("new_returned".into());
        fn read(row: &Value) -> Outcome<&str> { text(&row, "new_field") }"#;
    let expected = [
        "invalid_new_field",
        "new_checked",
        "new_error",
        "new_mapped",
        "new_option",
        "new_returned",
    ];
    assert_eq!(codes(source), expected.map(str::to_owned).into());
}
