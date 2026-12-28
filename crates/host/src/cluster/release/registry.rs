//! The registry in the store. Every part has rows of its own (`sql/runtime/006.sql`).
//!
//! A command of the administrator has the scope for itself (`Store::write`), so it may read all
//! rows as one state, decide, and write back the ones that differ. Nobody accepts, claims, ends a
//! request or reports a node meanwhile, and of two commands with the same revision the second one
//! finds a new revision. Work on requests only reads single rows, and writes none of these.
use super::*;
use crate::cluster::{Cluster, Outcome, Tx, audit, authorize, checked, number};
use std::collections::BTreeMap;

/// The part of the state that is a map by release, and the field of the row `release/ID`.
const RELEASE: [(&str, &str); 5] = [
    ("manifests", "manifest"),
    ("published", "published"),
    ("rejected", "rejected"),
    ("legacy_bindings", "legacy"),
    ("improvements", "improvement"),
];
/// Receipts of the administrator: the kind of the row, and the map in the state.
const RECEIPTS: [(&str, &str); 3] = [
    ("release_decision", "decisions"),
    ("release_command", "improvement_commands"),
    ("release_grant", "improvement_grants"),
];
/// Facts that are read with the state and stored elsewhere.
const DERIVED: [&str; 3] = ["bound", "evidence_cursor", "cited"];

type Rows = BTreeMap<(&'static str, String), Value>;

fn load(t: &mut Tx) -> Outcome<Value> {
    let mut s = t.peek("meta", "release")?;
    if s.is_null() {
        s = json!({});
    }
    for (id, row) in t.all("release")? {
        for (part, field) in RELEASE {
            if let Some(value) = row.get(field) {
                s[part][&id] = value.clone();
            }
        }
    }
    for (kind, part) in RECEIPTS {
        for (key, row) in t.all(kind)? {
            s[part][key] = row;
        }
    }
    for (name, mut node) in t.all("node")? {
        // Without a protocol it belongs to a deployment without managed releases.
        if let Some(fields) = node.as_object_mut().filter(|n| n.contains_key("protocol")) {
            if fields.remove("draining") == Some(json!(true)) {
                s["draining"][&name] = json!(true);
            }
            s["nodes"][name] = node;
        }
    }
    s["bound"] = json!(t.bound_releases()?);
    s["evidence_cursor"] = json!(
        t.peek("release_feed", "all")?["count"]
            .as_u64()
            .unwrap_or(0)
    );
    Ok(s)
}

fn rows(s: &Value) -> Rows {
    let mut rows = Rows::new();
    let mut head = s.clone();
    let mut take = |part: &str| match head.as_object_mut().and_then(|h| h.remove(part)) {
        Some(Value::Object(map)) => map,
        _ => Default::default(),
    };
    for (part, field) in RELEASE {
        for (id, value) in take(part) {
            rows.entry(("release", id)).or_insert(json!({}))[field] = value;
        }
    }
    for (kind, part) in RECEIPTS {
        for (key, value) in take(part) {
            rows.insert((kind, key), value);
        }
    }
    let draining = take("draining");
    for (name, mut node) in take("nodes") {
        if draining.get(&name) == Some(&json!(true)) {
            node["draining"] = json!(true);
        }
        rows.insert(("node", name), node);
    }
    for part in DERIVED {
        take(part);
    }
    rows.insert(("meta", "release".into()), head);
    rows
}

fn store(t: &mut Tx, before: &Value, after: &Value) -> Outcome<()> {
    let (old, new) = (rows(before), rows(after));
    for ((kind, key), row) in &new {
        if old.get(&(*kind, key.clone())) != Some(row) {
            t.put(kind, key, row, None)?;
        }
    }
    for (kind, key) in old.keys().filter(|place| !new.contains_key(*place)) {
        match *kind {
            // It was only staged. An empty row says that nothing is known about the release.
            "release" => t.put(kind, key, &json!({}), None)?,
            "node" => checked(t.remove_node(key)?, "release_error")?,
            _ => return Err("release_error".into()),
        }
    }
    Ok(())
}

/// Every change leaves who asked for it and what came of it.
fn audited(t: &mut Tx, by: &Value, command: &Value, receipt: &Value) -> Outcome<()> {
    let action = text(command, "op")?;
    let about = json!({"reason":command["reason"],"detail":{"command":command,"receipt":receipt}});
    audit::note(t, audit::Kind::Release, action, by, about)
}

/// `node_expiry_ms`: how long a node may be silent before it counts as removed. Without it only
/// an administrator removes a node that did not say it leaves.
fn expired(c: &Cluster, s: &mut Value, now: u64) -> Outcome<Vec<String>> {
    let Some(limit) = c.cfg.get("node_expiry_ms") else {
        return Ok(vec![]);
    };
    checked(!limit.is_null(), "invalid_node_expiry_ms")?;
    let limit = (number(&c.cfg, "node_expiry_ms", 1)? as u64).max(SILENT_MS);
    Ok(rollout::expire(s, now.saturating_sub(limit)))
}

fn view(c: &Cluster, t: &mut Tx) -> Outcome<Value> {
    let mut s = load(t)?;
    let now = t.now;
    expired(c, &mut s, now)?;
    Ok(status(&s, now))
}

/// A command that needs more than the state of the registry.
fn decide(c: &Cluster, t: &mut Tx, a: &Value, s: &mut Value, cmd: &Value) -> Outcome<Value> {
    match cmd["op"].as_str() {
        Some("authorize_improvement") => return improvement::authorize(c, a, s, cmd, t.now),
        Some("migrate") => return migration::apply(c, t, s, cmd),
        _ => improvement::check(c, s, cmd)?,
    }
    if let Some(fact) = cmd["manifest"]["improvement"]["evidence_id"].as_str() {
        s["cited"] = t.peek("release_evidence", fact)?;
    }
    manage(s, cmd, t.now)
}

fn change(c: &Cluster, t: &mut Tx, a: &Value, cmd: &Value) -> Outcome<Value> {
    let before = load(t)?;
    let mut s = before.clone();
    if matches!(cmd["op"].as_str(), Some("promote" | "rollback" | "migrate")) {
        let candidate = &s["manifests"][text(cmd, "release_id")?];
        if let Some(digest) = candidate["package_digest"].as_str() {
            let bundle = c.bundle(digest).ok_or("missing_package")?;
            crate::cluster::admission::validate(&c.rules(), &bundle, t.now)?;
        }
    }
    let now = t.now;
    for node in expired(c, &mut s, now)? {
        let command = json!({"op":"expire_node","node":node});
        audited(
            t,
            &json!({"principal":"node_expiry_ms"}),
            &command,
            &before["nodes"][&node],
        )?;
    }
    distribution::legacy_bindings(c, &mut s, cmd)?;
    let receipt = decide(c, t, a, &mut s, cmd)?;
    store(t, &before, &s)?;
    audited(t, a, cmd, &receipt)?;
    Ok(receipt)
}

/// `POST /release`, for an actor whose token is known.
pub(in crate::cluster) fn command(c: &Cluster, a: &Value, cmd: &Value) -> Outcome<Value> {
    checked(
        c.cfg["managed_release"] == true && c.cfg["recovery_only"] != true,
        "denied",
    )?;
    let reader = a["role"] == "evidence_reader";
    checked(reader || a["role"] == "admin", "denied")?;
    c.viewed(a, |_| Ok(()))?;
    let op = cmd["op"].as_str().unwrap_or_default();
    if reader || matches!(op, "status" | "evidence") {
        // What ended before this question is in the answer.
        while feedback::settle(c)? {}
        return c.viewed(a, |t| match (reader, op) {
            (true, _) => feedback::position_page(t, cmd, a, &c.cfg),
            (false, "evidence") => feedback::page(t, cmd),
            _ => view(c, t),
        });
    }
    if op == "distribute" {
        return distribution::publish(c, a, cmd);
    }
    if op == "stage" {
        distribution::ensure(c, text(&cmd["manifest"], "package_digest")?)?;
        checked(
            c.matches_manifest(&cmd["manifest"]),
            "release_scope_mismatch",
        )?;
    }
    let cmd = distribution::prepare(c, a, cmd)?;
    c.db.write(|t| {
        authorize(t, a)?;
        if !cmd["approved_by"].is_null() {
            // The approvers may have changed since the command was prepared.
            distribution::entitled(c, &a["principal"], op)?;
        }
        change(c, t, a, &cmd)
    })
}

/// The staged releases, for a process that prepares their packages.
pub(in crate::cluster) fn staged_now(t: &mut Tx) -> Outcome<Vec<Value>> {
    let rows = t.all("release")?.into_iter();
    Ok(rows
        .filter_map(|(_, row)| row.get("manifest").cloned())
        .collect())
}

/// What the service offers to new requests: the release and its package.
pub(in crate::cluster) fn offered(t: &mut Tx) -> Outcome<(Value, Value)> {
    let active = t.peek("meta", "release")?["active"].clone();
    let digest = match active.as_str() {
        Some(id) => t.peek("release", id)?["manifest"]["package_digest"].clone(),
        None => Value::Null,
    };
    Ok((active, digest))
}

/// The release a new request is bound to. The transaction shares the scope with others, and a
/// promotion waits until it has ended, so what it reads here stays in force until its commit.
pub(in crate::cluster) fn bind(t: &mut Tx, routing: &str) -> Outcome<Value> {
    let head = t.peek("meta", "release")?;
    let chosen = choose(&head, routing)?;
    let manifest = t.peek("release", chosen)?["manifest"].clone();
    checked(manifest.is_object(), "missing_release")?;
    Ok(bound(manifest, revision(&head)))
}

/// What decides which requests this node may claim, as `ready_node` reads it.
pub(in crate::cluster) struct Standing(Value);
impl Standing {
    pub(in crate::cluster) fn read(t: &mut Tx, c: &Cluster) -> Outcome<Self> {
        let mut s = t.peek("meta", "release")?;
        if s.is_null() {
            s = json!({});
        }
        let node = t.peek("node", &c.node)?;
        // Removed, or not registered yet: it has no right from before.
        if node.is_object() && c.registered(&node) {
            s["draining"][&c.node] = node["draining"].clone();
            s["nodes"][&c.node] = node;
        }
        Ok(Self(s))
    }
    /// The releases this node has prepared.
    pub(in crate::cluster) fn prepared(&self, node: &str) -> Vec<String> {
        let row = &self.0["nodes"][node];
        match (&row["packages"], &row["prepared"]) {
            (Value::Object(items), _) => items.keys().cloned().collect(),
            (_, Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            _ => vec![],
        }
    }
    pub(in crate::cluster) fn allows(
        &mut self,
        t: &mut Tx,
        node: &str,
        release: &Value,
    ) -> Outcome<bool> {
        let Some(release) = release.as_str() else {
            return Ok(false);
        };
        self.0["manifests"][release] = t.peek("release", release)?["manifest"].clone();
        Ok(rollout::ready_node(&self.0, node, release, t.now))
    }
}

/// What a node says about the releases it can run. The same rule for every node, so an
/// administrator cannot put a node into the ready set.
pub(in crate::cluster) fn inventory(
    t: &mut Tx,
    protocol: &Value,
    able: impl Fn(&Value) -> bool,
) -> Outcome<Value> {
    let head = t.peek("meta", "release")?;
    let staged = staged_now(t)?;
    let protocol = protocol.as_u64().ok_or("missing_protocol")?;
    Ok(prepared(&head, protocol, staged.iter().filter(|m| able(m))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_writes_back_only_the_rows_it_changed() {
        let before = json!({"revision":3,"active":"a","bound":["a"],"evidence_cursor":9,
            "manifests":{"a":{"version":1},"b":{"version":2}},"published":{"a":true},
            "decisions":{"k":{"revision":3}},
            "nodes":{"n":{"protocol":1,"packages":{"a":"x"}},"m":{"protocol":1}},
            "draining":{"m":true}});
        let all = rows(&before);
        assert_eq!(
            all[&("meta", "release".into())],
            json!({"revision":3,"active":"a"})
        );
        assert_eq!(
            all[&("release", "a".into())],
            json!({"manifest":{"version":1},"published":true})
        );
        assert_eq!(all[&("node", "m".into())]["draining"], true);
        assert_eq!(all.len(), 6);
        let mut after = before.clone();
        after["draining"]["n"] = json!(true);
        after["nodes"].as_object_mut().unwrap().remove("m");
        let new = rows(&after);
        let changed: Vec<_> = new.iter().filter(|(k, v)| all.get(k) != Some(v)).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, &("node", "n".to_owned()));
        assert!(!new.contains_key(&("node", "m".into())));
    }
}
