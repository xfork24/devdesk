//! The published schema against the code that reads a deployment file. Whoever reads a new field
//! without describing it fails here, and so does a description of something nobody reads.
use super::*;
use devdesk_adapters::schema_report::Report;
use std::{collections::BTreeSet, fs, path::Path};

/// Structures of `serde` that read a part of the file: source, name, definition of the schema.
/// `true`: the structure ignores what it does not know, so the schema may say more.
const STRUCTURES: &[(&str, &str, &str, bool)] = &[
    ("src/cluster/scrape.rs", "Place", "Metrics", false),
    ("src/cluster/startup.rs", "Containers", "Containers", false),
    ("src/cluster/alerts/push.rs", "Settings", "Alerts", false),
    (
        "src/cluster/executor/config.rs",
        "Config",
        "Executor",
        false,
    ),
    ("src/cluster/executor/config.rs", "Model", "Model", false),
    ("src/cluster/executor/config.rs", "Prices", "Prices", false),
    (
        "../adapters/src/storage/service_cluster/objects.rs",
        "Options",
        "ObjectStore",
        false,
    ),
    (
        "../adapters/src/domain_packages/signature.rs",
        "TrustedKey",
        "PublisherKey",
        false,
    ),
    (
        "../spi/src/protocol/service_binding.rs",
        "TargetCapabilities",
        "TransactionTarget",
        false,
    ),
    (
        "../core/src/service_runtime/provider.rs",
        "Candidate",
        "AgentCandidate",
        true,
    ),
    (
        "../core/src/service_runtime/provider.rs",
        "Measurement",
        "Quality",
        false,
    ),
];
/// Parameters that hold a part of the file: source, name, place.
const PARAMETERS: &[(&str, &str, &str)] = &[
    ("src/cluster/coordination.rs", "durability", "durability"),
    (
        "src/cluster/material/gateway.rs",
        "conn",
        "ocr_connections.*",
    ),
    ("src/cluster/saga/wire.rs", "route", "saga_targets.*"),
    (
        "../adapters/src/storage/service_cluster/manager.rs",
        "value",
        "durability.manager",
    ),
    (
        "../adapters/src/storage/service_cluster/durability.rs",
        "value",
        "durability",
    ),
    (
        "../adapters/src/storage/service_cluster/objects.rs",
        "place",
        "mirror",
    ),
    (
        "../adapters/src/storage/service_cluster/objects/keys.rs",
        "place",
        "mirror",
    ),
];
/// Reads that take the name of a field from a list or a parameter: source, place, names. The scan
/// does not see these names, so whoever adds one to such a list writes it here as well.
const LISTS: &[(&str, &str, &[&str])] = &[
    (
        "src/cluster/api.rs",
        "",
        &["stop_drain_ms", "stop_grace_ms"],
    ),
    ("src/cluster/dispatch.rs", "", &["tenant", "project_id"]),
    ("src/cluster/members.rs", "", &["containers", "metrics"]),
    (
        "src/cluster/mod.rs",
        "",
        &["project_id", "service", "version"],
    ),
    ("src/cluster/policy.rs", "", &[]),
    // See `the_digests_of_a_scope_are_made_of_known_fields`.
    ("src/cluster/policy/pins.rs", "", &[]),
    (
        "src/cluster/release/distribution.rs",
        "",
        &["project_id", "service", "version"],
    ),
    (
        "src/cluster/release/feedback.rs",
        "",
        &["tenant", "namespace"],
    ),
    (
        "src/cluster/retention.rs",
        "retention",
        &["revision", "finished_ms", "repeat_ms", "objects_ms"],
    ),
    (
        "src/cluster/material/gateway.rs",
        "ocr_connections.*",
        &[
            "model",
            "deployment",
            "revision",
            "region",
            "kind",
            "cost_micros",
            "capabilities",
        ],
    ),
    (
        "../adapters/src/storage/service_cluster/durability.rs",
        "durability",
        &["system_id", "timeline", "standby"],
    ),
];
/// Put into the configuration by the process itself (`policy::effective`).
const OWN: &str = "withdrawn_keys";

fn source(path: &str) -> String {
    let whole = fs::read_to_string(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    // Modules keep their own tests at the end.
    whole
        .split("#[cfg(test)]\nmod tests {")
        .next()
        .unwrap()
        .to_owned()
}
fn sources(directory: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if name != "check" {
                sources(&path, found);
            }
        } else if name != "check.rs" && !name.contains("test") {
            found.push(path.to_str().unwrap().to_owned());
        }
    }
}
fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
/// The text in quotes at the start of `rest`, if it can be the name of a field.
fn quoted(rest: &str) -> Option<&str> {
    let text = rest.strip_prefix('"')?;
    let name = &text[..text.find('"')?];
    (!name.is_empty() && name.bytes().all(word)).then_some(name)
}

/// What is read from a value whose expression ends where `rest` starts. `*` is a name the source
/// does not say. `call`: the value is the first argument of a call that takes the field next.
fn steps(mut rest: &str, call: bool) -> Vec<String> {
    let mut found = vec![];
    loop {
        rest = rest.trim_start();
        let next = rest
            .strip_prefix('[')
            .or_else(|| rest.strip_prefix(".get("));
        if let Some(inner) = next {
            let inner = inner.trim_start();
            let close = if rest.starts_with('[') { ']' } else { ')' };
            let mut depth = 0;
            let end = inner.find(|c| {
                match c {
                    '(' | '[' => depth += 1,
                    ')' | ']' if depth > 0 => depth -= 1,
                    c if c == close => return true,
                    _ => {}
                }
                false
            });
            let Some(end) = end else { return found };
            found.push(quoted(inner).unwrap_or("*").to_owned());
            rest = &inner[end + 1..];
        } else {
            let argument = rest.strip_prefix(',').filter(|_| call).map(str::trim_start);
            found.extend(argument.and_then(quoted).map(str::to_owned));
            return found;
        }
    }
}

/// Every place where `name` is read in `code`, with the position behind the name.
fn uses<'a>(code: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(name).filter_map(move |(at, _)| {
        let end = at + name.len();
        let before = code[..at].bytes().next_back().is_some_and(word);
        let after = code[end..].bytes().next().is_some_and(word);
        (!before && !after).then_some(end)
    })
}
/// Whether the value that ends at `end` is the first argument of a function that takes a field.
fn argument(code: &str, end: usize) -> bool {
    let start = code[..end].rfind(|c: char| !(word(c as u8) || "&. ".contains(c)));
    let head = start.map_or("", |at| &code[..=at]);
    head.ends_with("text(") || head.ends_with("number(")
}
/// The name in `let NAME = &cfg…;` or `if let Some(NAME) = cfg…`, if the value that ends at `end`
/// is the whole right side, and the rest of the function in which the name counts.
fn alias(code: &str, end: usize) -> Option<(&str, &str)> {
    let line = code[..end].rfind("let ")?;
    let head = &code[line + 4..end];
    let (name, right) = head.split_once('=')?;
    let right = right.trim_start().trim_start_matches('&');
    if !right.bytes().all(|b| word(b) || b == b'.') {
        return None;
    }
    let name = name
        .trim()
        .trim_start_matches("Some(")
        .trim_end_matches(')');
    let scope = &code[end..];
    let scope = &scope[..scope.find("\n}").unwrap_or(scope.len())];
    (!name.is_empty() && name.bytes().all(word)).then_some((name, scope))
}

/// The reads of one source as places in the schema.
fn reads(code: &str) -> Vec<Vec<String>> {
    let mut found = vec![];
    for root in ["cfg", "rules()"] {
        for end in code.match_indices(root).map(|(at, _)| at + root.len()) {
            let start = end - root.len();
            let bounded = !code[..start].bytes().next_back().is_some_and(word)
                && !code[end..].bytes().next().is_some_and(word);
            if !bounded {
                continue;
            }
            let place = steps(&code[end..], argument(code, end));
            if place.is_empty() {
                continue;
            }
            if let Some((name, scope)) = alias(code, end) {
                for end in uses(scope, name) {
                    let more = steps(&scope[end..], argument(scope, end));
                    if !more.is_empty() {
                        found.push(place.iter().cloned().chain(more).collect());
                    }
                }
            }
            found.push(place);
        }
    }
    found
}

fn deployment() -> Report {
    let document: Value = serde_json::from_str(SCHEMA).unwrap();
    Report::new(&document, "Deployment")
}
/// Whether the schema describes this place, or leaves open what stands there.
fn described(schema: &Report, place: &[String]) -> bool {
    (1..=place.len()).all(|end| {
        let holder = schema.at(&place[..end - 1]);
        let open = end > 1 && holder["additionalProperties"] != false;
        open || !schema.at(&place[..end]).is_null()
    })
}

fn listed(file: &str, place: &[String]) -> bool {
    let known = |at: &str| {
        LISTS
            .iter()
            .any(|(source, place, _)| *source == file && *place == at)
    };
    let unnamed = (0..place.len()).filter(|at| place[*at] == "*");
    unnamed.map(|at| place[..at].join(".")).any(|at| known(&at))
}

#[test]
fn whatever_the_code_reads_is_in_the_schema() {
    let schema = deployment();
    let mut files = vec![];
    sources(Path::new("src/cluster"), &mut files);
    let (mut unknown, mut top) = (vec![], BTreeSet::new());
    for file in &files {
        // It reads a structure instead of names.
        if file.starts_with("src/cluster/executor") {
            continue;
        }
        let code = source(file);
        for place in reads(&code) {
            if place[0] != OWN && !described(&schema, &place) && !listed(file, &place) {
                unknown.push(format!("{file}: {}", place.join(".")));
            }
            top.insert(place[0].clone());
        }
    }
    for (file, name, at) in PARAMETERS {
        let code = source(file);
        let at: Vec<_> = at.split('.').map(str::to_owned).collect();
        for end in uses(&code, name) {
            let more = steps(&code[end..], argument(&code, end));
            let place: Vec<_> = at.iter().cloned().chain(more).collect();
            if !described(&schema, &place) && !listed(file, &place) {
                unknown.push(format!("{file}: {}", place.join(".")));
            }
        }
    }
    unknown.sort();
    unknown.dedup();
    let help = "describe it in schemas/runtime-deployment.schema.json, and run \
                scripts/check/check-docs.py --write";
    assert!(unknown.is_empty(), "{unknown:#?}\n{help}");
    // The scan sees something at all.
    assert!(top.len() > 60, "{top:?}");
}

#[test]
fn names_from_a_list_are_in_the_schema() {
    let schema = deployment();
    for (file, place, names) in LISTS {
        let code = source(file);
        for name in *names {
            let place = place.split('.').filter(|step| !step.is_empty());
            let place: Vec<_> = place.chain([*name]).map(str::to_owned).collect();
            assert!(code.contains(&format!("\"{name}\"")), "{file}: {name}");
            assert!(described(&schema, &place), "{file}: {place:?}");
        }
    }
}

#[test]
fn the_digests_of_a_scope_are_made_of_known_fields() {
    let schema = deployment();
    let code = source("src/cluster/policy/pins.rs");
    // Everything in quotes between brackets that names several fields.
    for list in code.split('[').skip(1) {
        let list = &list[..list.find(']').unwrap_or(0)];
        let names: Vec<_> = list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let names: Option<Vec<_>> = names.iter().map(|name| quoted(name)).collect();
        for name in names
            .unwrap_or_default()
            .iter()
            .filter(|_| list.contains(','))
        {
            let known = [&[][..], &["saga_targets".to_owned(), "*".to_owned()]]
                .iter()
                .any(|holder| {
                    let place: Vec<_> = holder.iter().cloned().chain([(*name).into()]).collect();
                    !schema.at(&place).is_null()
                });
            assert!(known, "{name}");
        }
    }
}

/// The names a structure takes from JSON.
fn structure(code: &str, name: &str) -> BTreeSet<String> {
    let start = code.find(&format!("struct {name} {{")).expect(name);
    let body = &code[start..];
    let body = &body[..body.find("\n}").expect(name)];
    let mut renamed = None;
    let mut found = BTreeSet::new();
    for line in body.lines().skip(1).map(str::trim) {
        if let Some((_, rest)) = line.split_once("rename = ") {
            renamed = quoted(rest).map(str::to_owned);
        }
        let line = line.strip_prefix("pub(super) ").unwrap_or(line);
        let line = line.strip_prefix("pub ").unwrap_or(line);
        let field = line.split_once(": ").map(|(name, _)| name);
        if let Some(field) = field.filter(|f| f.bytes().all(word)) {
            found.insert(renamed.take().unwrap_or_else(|| field.to_owned()));
        }
    }
    found
}

#[test]
fn structures_and_the_schema_have_the_same_fields() {
    let document: Value = serde_json::from_str(SCHEMA).unwrap();
    for (file, name, definition, open) in STRUCTURES {
        let read = structure(&source(file), name);
        let fields = document["$defs"][definition]["properties"]
            .as_object()
            .unwrap();
        let known: BTreeSet<_> = fields.keys().cloned().collect();
        let missing: Vec<_> = read.difference(&known).collect();
        assert!(
            missing.is_empty(),
            "{definition} does not describe {missing:?}"
        );
        let unread: Vec<_> = known.difference(&read).filter(|_| !open).collect();
        assert!(unread.is_empty(), "{name} does not read {unread:?}");
    }
}

#[test]
fn nothing_is_described_that_nobody_reads() {
    let mut files = vec![];
    sources(Path::new("src/cluster"), &mut files);
    let more = [
        "../core/src/service_runtime",
        "../adapters/src/storage/service_cluster",
    ];
    more.iter()
        .for_each(|place| sources(Path::new(place), &mut files));
    let code: String = files.iter().map(|file| source(file)).collect();
    let document: Value = serde_json::from_str(SCHEMA).unwrap();
    let structures: BTreeSet<_> = STRUCTURES.iter().map(|(_, _, name, _)| *name).collect();
    // The rest of a target belongs to its own protocol. The database is asked about `scheduler_…`.
    for (definition, schema) in document["$defs"].as_object().unwrap() {
        if structures.contains(definition.as_str()) {
            continue;
        }
        for name in schema["properties"].as_object().into_iter().flatten() {
            let quoted = format!("\"{}\"", name.0);
            let test = name.0 == "scheduler_fixture";
            assert!(
                test || code.contains(&quoted),
                "{definition}.{} is not read",
                name.0
            );
        }
    }
}

#[test]
fn a_new_field_is_seen_however_it_is_read() {
    let code = r#"
fn a(c: &Cluster) {
    let first = c.cfg["webhook"]["url"].as_str();
    text(&c.cfg, "tenant")?;
    c.rules()
        .get("limits");
    let target = &c.cfg["webhook"];
    text(target, "secret")?;
    if let Some(given) = cfg.get("retention") { given["revision"] }
    cfg["agents"][text(role, "name")?]["model"];
    cfg[*k];
}
fn b() { target["other"]; own_cfg["x"]; }
"#;
    let mut found: Vec<_> = reads(code).iter().map(|place| place.join(".")).collect();
    found.sort();
    let expected = [
        "*",
        "agents.*.model",
        "limits",
        "retention",
        "retention.revision",
        "tenant",
        "webhook",
        "webhook.secret",
        "webhook.url",
    ];
    assert_eq!(found, expected);
    let schema = deployment();
    let known = |place: &str| {
        let place: Vec<_> = place.split('.').map(str::to_owned).collect();
        described(&schema, &place)
    };
    assert!(expected[1..].iter().all(|place| known(place)));
    assert!(!known("new_field") && !known("webhook.retries") && !known("agents.*.modle"));
}
