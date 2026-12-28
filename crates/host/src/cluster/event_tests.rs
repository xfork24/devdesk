//! A timeline name is written where the event happens. Read the sources, so that a name
//! nobody registered fails here instead of reaching a platform that does not know it.
use devdesk_core::service_runtime::events::TIMELINE;
use std::{collections::BTreeSet, fs, path::Path};

const FAMILIES: &[&str] = &[
    "request",
    "file",
    "interaction",
    "effect",
    "signals",
    "transaction",
    "agent",
    "tool",
    "delivery",
    "child",
    "delegation",
    "saga",
];
/// Principals of the Saga worker and one digest domain. None of them is an event.
const OTHER: &[&str] = &[
    "saga.worker",
    "saga.observer",
    "saga.reverse",
    "saga.resource",
    "agent.inventory",
];

fn sources(path: &Path, out: &mut String) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("event_tests.rs") {
            out.push_str(&fs::read_to_string(path).unwrap());
        }
    }
}

/// Text between any two neighbouring quotes. This includes text outside literals, which
/// never has the shape of a name.
fn quoted(source: &str) -> impl Iterator<Item = &str> {
    source.split('"').filter(|text| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.')
    })
}

/// The source without the names of lines in the log. Those are no events of a request.
fn recorded(source: &str) -> impl Iterator<Item = &str> {
    let mut parts = source.split("journal::");
    let first = parts.next().into_iter();
    first.chain(parts.flat_map(|rest| {
        let logs = rest.starts_with("write(") || rest.starts_with("failed(");
        match rest.split('"').nth(1) {
            Some(name) if logs => {
                let at = rest.find('"').unwrap();
                [&rest[..at], &rest[at + name.len() + 2..]]
            }
            _ => [rest, ""],
        }
    }))
}

fn unregistered(source: &str) -> BTreeSet<&str> {
    recorded(source)
        .flat_map(quoted)
        .filter(|name| {
            name.split_once('.')
                .is_some_and(|(family, rest)| FAMILIES.contains(&family) && !rest.is_empty())
                && !TIMELINE.contains(name)
                && !OTHER.contains(name)
        })
        .collect()
}

#[test]
fn every_event_the_cluster_records_is_registered() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut source = String::new();
    sources(&root.join("src/cluster"), &mut source);
    source.push_str(
        &fs::read_to_string(root.join("../core/src/service_runtime/decision.rs")).unwrap(),
    );
    // Decided by the core, recorded as `effect.deferred` or returned as an error.
    let names: BTreeSet<_> = unregistered(&source)
        .into_iter()
        .filter(|name| *name != "request.waiting")
        .collect();
    assert_eq!(names, BTreeSet::new());
    assert_eq!(
        unregistered(r#"c.save(t, r, "request.lost", None)"#),
        BTreeSet::from(["request.lost"])
    );
    let both = r#"journal::write(Warn, "agent.cut", f); c.save(t, r, "agent.left", None)"#;
    assert_eq!(unregistered(both), BTreeSet::from(["agent.left"]));
}

#[test]
fn every_saga_step_has_a_registered_event() {
    let source = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/src/service_transactions/saga.rs"),
    )
    .unwrap();
    // `decision` answers either `entry.step(OP, ..)` or `{"op":OP, ..}`, and the driver
    // records `saga.OP`.
    let mut steps: BTreeSet<&str> = source
        .split(".step(")
        .skip(1)
        .filter_map(|call| quoted(call).next())
        .collect();
    steps.extend(
        source
            .split("\"op\":\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next()),
    );
    assert!(
        steps.contains("probe") && steps.contains("settle"),
        "{steps:?}"
    );
    for step in steps {
        assert!(
            TIMELINE.contains(&format!("saga.{step}").as_str()),
            "saga.{step}"
        );
    }
}
