//! The part of a deployment file that only the file decides, by digests that are kept with the
//! scope: every process has to be configured alike. The rows are as old as the first release of the
//! cluster. They used to hold one digest for everything, which did not say what differs.
use super::*;
use serde_json::Map;
type Digests = Map<String, Value>;

const COORDINATION: &str = "coordination";
const RELEASE: &str = "release_policy";
const CONTROL: &str = "control_policy";
/// The digests behind `CONTROL`, whose own digest a handover replaces.
const BASIS: &str = "control_basis";
/// Part of the digest only if the file names at least one of them.
const LATER: [&str; 7] = [
    "capability_snapshot",
    "internal_services",
    "agent_providers",
    "require_execution_v1",
    "strict_trust",
    "managed_release",
    "recovery_only",
];

fn digests(cfg: &Value, fields: &[&str]) -> Digests {
    let digest = |field: &&str| ((*field).to_owned(), json!(hash(&cfg[*field])));
    fields.iter().map(digest).collect()
}
fn coordination(cfg: &Value) -> Digests {
    let mut found = digests(
        cfg,
        &[
            "arbitration",
            "dependencies",
            "delegators",
            "locality_ms",
            "paused",
        ],
    );
    let store = json!(hash(&cfg["durability"]["system_id"]));
    found.insert("durability".into(), store);
    found
}
fn release(cfg: &Value) -> Digests {
    digests(
        cfg,
        &["release_routing", "release_builds", "transaction_targets"],
    )
}
fn control(cfg: &Value) -> Outcome<Digests> {
    let mut found = digests(
        cfg,
        &[
            "webhook",
            "transaction_targets",
            "agents",
            "control_policy",
            "authorized_digests",
            "dependencies",
            "digest",
            "revoked_digests",
        ],
    );
    found.extend(digests(cfg, &LATER));
    let targets = json!(hash(&target_identities(cfg)?));
    found.insert("saga_targets".into(), targets);
    Ok(found)
}
/// The pin holds who the targets are, so that a renewed certificate is no new policy.
fn target_identities(cfg: &Value) -> Outcome<Value> {
    let Some(routes) = cfg["saga_targets"].as_object() else {
        return Ok(Value::Null);
    };
    let identities = routes
        .iter()
        .map(|(name, route)| Ok((name.clone(), saga::identity(route)?)))
        .collect::<Outcome<Map<_, _>>>()?;
    Ok(Value::Object(identities))
}

/// The digest five people sign for a handover (`catalog.py`, `policy_digest`).
fn signed(cfg: &Value) -> Outcome<Value> {
    let mut policy = vec![
        cfg["tokens"].clone(),
        cfg["webhook"].clone(),
        cfg["transaction_targets"].clone(),
        target_identities(cfg)?,
        cfg["agents"].clone(),
        cfg["control_policy"].clone(),
        cfg["trusted_keys"].clone(),
        cfg["authorized_digests"].clone(),
        cfg["dependencies"].clone(),
        cfg["digest"].clone(),
        cfg["revoked_digests"].clone(),
    ];
    if LATER.iter().any(|k| cfg.get(*k).is_some()) {
        policy.extend(LATER.map(|k| cfg[k].clone()));
    }
    Ok(json!(hash(&policy)))
}

/// A scope from before the rules could change: the file has to be the one it was working with.
pub(super) fn as_before(t: &mut Tx, cfg: &Value) -> Outcome<()> {
    let old = |t: &mut Tx, key: &str, now: Value, code: &str| {
        let known = t.get("meta", key)?;
        checked(known.is_null() || known == now, code)
    };
    let coordination = json!(hash(&(
        &cfg["arbitration"],
        &cfg["limits"],
        &cfg["dependencies"],
        &cfg["delegators"],
        &cfg["durability"]["system_id"],
        &cfg["locality_ms"],
        &cfg["stall_ms"],
        &cfg["agent_stall_ms"],
        &cfg["approval_warning_ms"],
        &cfg["paused"],
    )));
    old(t, COORDINATION, coordination, "coordination_mismatch")?;
    let named = |key: &str, default: u64| cfg.get(key).cloned().unwrap_or(json!(default));
    let scheduler = json!({"concurrency":named("concurrency",64),
        "queue_limit":named("queue_limit",1000),"retry_limit":named("retry_limit",8)});
    old(t, "scheduler", scheduler, "scheduler_policy_mismatch")?;
    if cfg["managed_release"] == true {
        let release = json!(hash(&(
            &cfg["release_routing"],
            &cfg["release_approvers"],
            &cfg["release_builds"],
            &cfg["transaction_targets"],
        )));
        old(t, RELEASE, release, "release_policy_mismatch")?;
    }
    if cfg["control_policy"].is_object() {
        return old(t, CONTROL, signed(cfg)?, "control_policy_drift");
    }
    checked(t.get("meta", CONTROL)?.is_null(), "control_policy_required")
}

pub(super) fn write(t: &mut Tx, cfg: &Value) -> Outcome<()> {
    t.put("meta", COORDINATION, &json!(coordination(cfg)), None)?;
    if cfg["managed_release"] == true {
        t.put("meta", RELEASE, &json!(release(cfg)), None)?;
    }
    if cfg["control_policy"].is_object() {
        base(t, cfg, &signed(cfg)?)?;
    }
    Ok(())
}
fn base(t: &mut Tx, cfg: &Value, pin: &Value) -> Outcome<()> {
    t.put("meta", CONTROL, pin, None)?;
    t.put(
        "meta",
        BASIS,
        &json!({"pin":pin,"fields":control(cfg)?}),
        None,
    )
}

/// What a Control takes over when it starts: the policy that was signed for a new generation, the
/// first policy of a scope that had none, and the arbitration an offline import has prepared.
pub(super) fn renew(t: &mut Tx, cfg: &Value) -> Outcome<()> {
    if t.get("meta", COORDINATION)?.is_null() {
        t.put("meta", COORDINATION, &json!(coordination(cfg)), None)?;
    }
    if cfg["managed_release"] == true && t.get("meta", RELEASE)?.is_null() {
        t.put("meta", RELEASE, &json!(release(cfg)), None)?;
    }
    if !cfg["control_policy"].is_object() {
        return Ok(());
    }
    let pin = t.get("meta", CONTROL)?;
    if !pin.is_null() && t.get("meta", BASIS)?["pin"] == pin {
        return Ok(());
    }
    let mine = signed(cfg)?;
    if !pin.is_null() && pin != mine {
        return Ok(());
    }
    // Without a signature the file only gives the first tokens.
    let reason = match pin {
        Value::Null if t.policy.rules["access"].is_null() => Some("control_policy"),
        Value::Null => None,
        _ => Some("handover"),
    };
    let made = rules::hand_over(&t.policy.rules, cfg);
    if let Some(reason) = reason.filter(|_| made.rules != t.policy.rules) {
        let change = json!({"by":"file","reason":reason,"before":made.before,"after":made.after});
        put(t, &made.rules, &change)?;
    }
    base(t, cfg, &mine)
}

fn unlike(pinned: &Value, now: &Digests) -> Vec<String> {
    let Some(pinned) = pinned.as_object() else {
        return vec![];
    };
    now.iter()
        .filter(|(field, digest)| pinned.get(*field) != Some(*digest))
        .map(|(field, _)| field.clone())
        .collect()
}
/// The fields in which a file differs from what the scope was pinned to.
pub(super) fn differing(t: &mut Tx, cfg: &Value, is_control: bool) -> Outcome<Vec<String>> {
    let pinned = t.get("meta", COORDINATION)?;
    // A Control comes first, after an import as well.
    checked(!pinned.is_null(), "authority_closed")?;
    let mut fields = unlike(&pinned, &coordination(cfg));
    let mirrored = t.get("meta", "redundant")?;
    if !mirrored.is_null() && mirrored != cfg.get("mirror").is_some() {
        fields.push("mirror".into());
    }
    if !is_control {
        return Ok(fields);
    }
    if cfg["managed_release"] == true {
        fields.extend(unlike(&t.get("meta", RELEASE)?, &release(cfg)));
    }
    let pin = t.get("meta", CONTROL)?;
    if pin.is_null() {
        return Ok(fields);
    }
    let basis = t.get("meta", BASIS)?;
    if !cfg["control_policy"].is_object() || basis["pin"] != pin {
        fields.push("control_policy".into());
    } else {
        fields.extend(unlike(&basis["fields"], &control(cfg)?));
    }
    Ok(fields)
}

/// The fields in which a file that was changed later names another deployment.
pub(super) fn moved(t: &mut Tx, started: &Value, file: &Value) -> Outcome<Vec<String>> {
    let deployment = t.get("meta", "deployment")?;
    let managed = file["managed_release"] == true;
    let named = [
        ("project_id", file["project_id"].clone()),
        ("service", file["service"].clone()),
        ("version", file["version"].clone()),
        ("transaction_only", json!(file["transaction_only"] == true)),
        (
            "digest",
            if managed {
                Value::Null
            } else {
                file["digest"].clone()
            },
        ),
        ("managed_release", json!(managed)),
    ];
    let other = named
        .iter()
        .zip(deployment.as_array().into_iter().flatten())
        .filter(|((_, now), known)| now != *known)
        .map(|((field, _), _)| *field);
    let place = ["tenant", "namespace"]
        .into_iter()
        .filter(|field| started[*field] != file[*field]);
    Ok(other.chain(place).map(str::to_owned).collect())
}
