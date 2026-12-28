//! Which state a request stands still, stops or ends in is decided in the core. Read the sources
//! of both hosts, so that a second place that decides it fails here.
use std::{fs, path::Path};

const HOSTS: &[&str] = &["src/cluster", "src/services"];

/// The states that only `service_runtime::transition` writes.
const DECIDED: &[&str] = &["blocked", "cancelling", "cancelled", "failed"];

/// Where a state is written that is not decided here, and why.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "src/cluster/policy/change.rs",
        r#"proposal["status"] = json!(status)"#,
        "the state of a proposed policy, which is not a request",
    ),
    (
        "src/services/calls.rs",
        r#"["branches"][&branch]["status"] = status.clone()"#,
        "the caller's copy of what the called request says of itself",
    ),
    (
        "src/services/calls.rs",
        r#"["calls"][index]["status"] = status.clone()"#,
        "the caller's copy of what the called request says of itself",
    ),
    (
        "src/cluster/delegation.rs",
        r#"json!({"status":"cancelled"})"#,
        "the answer for a request that was withdrawn before it arrived and never existed",
    ),
];

/// The source without its tests: an item under a test attribute ends at its closing brace, or
/// with the line when it has no body.
fn code(source: &str) -> String {
    let mut kept = String::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let bare = line.trim_start();
        if !bare.starts_with("#[test]") && !bare.starts_with("#[cfg(test)]") {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let end = format!("{}}}", &line[..line.len() - bare.len()]);
        let mut body = false;
        for line in lines.by_ref() {
            body |= line.trim_end().ends_with('{');
            if line == end || (!body && line.trim_end().ends_with(';')) {
                break;
            }
        }
    }
    kept
}

/// The statements that put a request in a state of `DECIDED`, or in one that cannot be read here.
fn writes(source: &str) -> Vec<String> {
    let code = code(source);
    let shown = |at: usize| {
        let from = code[..at].rfind('\n').map_or(0, |line| line + 1);
        let to = code[at..].find('\n').map_or(code.len(), |end| at + end);
        code[from..to].trim().to_owned()
    };
    let open = |rest: &str| {
        let value = rest.trim_start().strip_prefix("json!(").unwrap_or(rest);
        let literal = value.trim_start().strip_prefix('"');
        match literal.and_then(|text| text.split('"').next()) {
            Some(state) => DECIDED.contains(&state),
            None => true,
        }
    };
    let mut found = Vec::new();
    for (at, mark) in code.match_indices(r#"["status"]"#) {
        let rest = code[at + mark.len()..].trim_start();
        let assigned = rest
            .strip_prefix('=')
            .filter(|v| !v.starts_with(['=', '>']));
        let lent = code[..at]
            .rsplit(['(', ',', ';', '\n'])
            .next()
            .unwrap_or("");
        if assigned.is_some_and(open) || lent.trim_start().starts_with("&mut ") {
            found.push(shown(at));
        }
    }
    for (at, mark) in code.match_indices(r#""status":"#) {
        let value = code[at + mark.len()..].trim_start();
        if value.starts_with('"') && open(value) {
            found.push(shown(at));
        }
    }
    for mark in [r#"insert("status""#, r#""/status""#] {
        found.extend(code.match_indices(mark).map(|(at, _)| shown(at)));
    }
    found
}

fn scan(path: &Path, name: &str, out: &mut Vec<(String, String)>) {
    if name.contains("test") {
        return;
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{name}/{}", entry.file_name().to_str().unwrap());
            scan(&entry.path(), &name, out);
        }
    } else if name.ends_with(".rs") {
        let source = fs::read_to_string(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        out.extend(writes(&source).into_iter().map(|line| (name.into(), line)));
    }
}

#[test]
fn no_host_decides_how_a_request_stands_still_or_ends() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for host in HOSTS {
        scan(&root.join(host), host, &mut found);
    }
    let allowed = |(file, line): &(String, String)| {
        ALLOWED
            .iter()
            .position(|(place, text, _)| file == place && line.contains(text))
    };
    let decided: Vec<_> = found.iter().filter(|w| allowed(w).is_none()).collect();
    assert!(decided.is_empty(), "decide it in the core: {decided:#?}");
    for (index, exception) in ALLOWED.iter().enumerate() {
        assert!(
            found.iter().any(|w| allowed(w) == Some(index)),
            "no longer needed: {exception:?}"
        );
    }
}

#[test]
fn a_state_is_found_however_it_is_written() {
    for line in [
        r#"r["status"] = json!("blocked");"#,
        r#"r["status"]=json!("cancelled");"#,
        "r[\"status\"] =\n    json!(\"failed\");",
        r#"parent["child"]["status"] = r["close_as"].clone();"#,
        r#"r["status"] = json!(if failed { "failed" } else { "cancelled" });"#,
        r#"let r = json!({"id":1,"status": "cancelling"});"#,
        r#"*(&mut r["status"]) = ended;"#,
        r#"row.insert("status".into(), ended);"#,
        r#"*r.pointer_mut("/status").unwrap() = ended;"#,
    ] {
        assert_eq!(writes(line).len(), 1, "{line}");
    }
    for line in [
        r#"r["status"] = json!("queued");"#,
        r#"if r["status"] == "blocked" { stop() }"#,
        r#"let v = json!({"status":r["status"],"next":"failed"});"#,
        "#[test]\nfn t() {\n    r[\"status\"] = json!(\"failed\");\n}",
        "#[cfg(test)]\nmod tests {\n    fn t() {\n        r[\"status\"] = json!(\"failed\");\n    }\n}",
    ] {
        assert!(writes(line).is_empty(), "{line}");
    }
    let after = "#[cfg(test)]\nmod tests;\nfn f() {\n    r[\"status\"] = json!(\"failed\");\n}";
    assert_eq!(writes(after).len(), 1, "code behind a test module is read");
}
