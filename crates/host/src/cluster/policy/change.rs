//! `service.policy` shows the rules in force, and `service.policy.update` changes them. A change
//! that gives somebody a new right only becomes a proposal, and another administrator confirms it.
use super::*;
use kernel::policy::{Changed, Epochs};

const PROPOSAL: &str = "policy_proposal";
const COMMAND: &str = "policy_command";
const DECISIONS: [&str; 3] = ["change", "confirm", "withdraw"];

/// A refusal with what the caller has to do differently.
fn said(error: devdesk_domain::Error) -> String {
    format!("{}: {}", error.code, error.message)
}

pub(in crate::cluster) fn handle(
    c: &Cluster,
    a: &Value,
    method: &str,
    p: &Value,
) -> Outcome<Value> {
    checked(a["role"] == "admin", "denied")?;
    if method == METHODS[0] {
        return c.viewed(a, |t| show(c, t, p));
    }
    let owner = text(a, "principal")?;
    let key = hash(&(owner, text(p, "command_id")?));
    let done = c.authorized(a, |t| {
        let prior = t.get(COMMAND, &key)?;
        if !prior.is_null() {
            checked(prior["signature"] == hash(p), "idempotency_conflict")?;
            return Ok(prior["receipt"].clone());
        }
        checked(p["expected_revision"] == t.policy.revision, "stale")?;
        let receipt = decide(c, t, owner, p)?;
        t.put(
            COMMAND,
            &key,
            &json!({"signature":hash(p),"receipt":receipt}),
            None,
        )?;
        Ok(receipt)
    })?;
    background::wake();
    Ok(done)
}

/// The credentials that count now. Until one of them is changed online, those of the file do.
fn credentials(c: &Cluster, t: &Tx) -> Value {
    match &t.policy.rules["access"] {
        Value::Null => rules::credentials(&c.cfg["tokens"]),
        access => access.clone(),
    }
}

/// The epochs of everybody who has a credential or is about to get one.
fn epochs(t: &mut Tx, access: &Value, change: &Value) -> Outcome<Epochs> {
    let held = access
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, held)| held);
    let new = change["credentials"]["add"].as_array();
    let people: BTreeSet<_> = held
        .chain(new.into_iter().flatten())
        .filter_map(|who| {
            let part = |key: &str| who[key].as_str().map(str::to_owned);
            Some((part("principal")?, part("role")?))
        })
        .collect();
    let keys: Vec<_> = people.iter().map(hash).collect();
    let keys: Vec<_> = keys.iter().map(String::as_str).collect();
    let found = t.several("access", &keys)?;
    let epochs = people.into_iter().filter_map(|who| {
        let epoch = found[hash(&who)]["epoch"].as_u64()?;
        Some((who, epoch))
    });
    Ok(Epochs(epochs.collect()))
}

fn decide(c: &Cluster, t: &mut Tx, owner: &str, p: &Value) -> Outcome<Value> {
    let known = ["project_id", "service", "version"]
        .into_iter()
        .chain(["command_id", "expected_revision", "reason"])
        .chain(DECISIONS);
    let known: Vec<_> = known.collect();
    let one = DECISIONS.iter().filter(|part| !p[**part].is_null()).count() == 1;
    checked(
        one && p
            .as_object()
            .is_some_and(|p| p.keys().all(|key| known.contains(&key.as_str()))),
        "invalid_params",
    )?;
    let reason = text(p, "reason")?.trim();
    if !p["change"].is_null() {
        return propose(c, t, owner, reason, p);
    }
    let id = p["confirm"].as_str().or(p["withdraw"].as_str());
    let id = id.ok_or("invalid_params")?;
    let mut proposal = t.get(PROPOSAL, id)?;
    checked(proposal["status"] == "open", "unknown_proposal")?;
    let status = if p["withdraw"].is_null() {
        confirm(c, t, owner, reason, &proposal)?;
        "applied"
    } else {
        "withdrawn"
    };
    proposal["status"] = json!(status);
    proposal["closed"] = json!({"by":owner,"reason":reason,"at":t.now});
    t.put(PROPOSAL, id, &proposal, None)?;
    let action = if status == "applied" {
        "confirm"
    } else {
        "withdraw"
    };
    proposed(t, action, owner, reason, id)?;
    Ok(json!({"status":status,"proposal":id,"revision":t.policy.revision,"at":t.now}))
}

/// The rules after this change, with the credentials in force as its basis.
fn made(c: &Cluster, t: &mut Tx, by: &str, change: &Value) -> Outcome<(Changed, Value)> {
    let access = credentials(c, t);
    let epochs = epochs(t, &access, change)?;
    let mut base = t.policy.rules.clone();
    let about_people = !change["credentials"].is_null();
    if about_people {
        base["access"] = access.clone();
    }
    let done = rules::change(&base, change, by, &epochs, t.now).map_err(said)?;
    if !change["publisher_keys"].is_null() {
        release::keys(&done.rules).map_err(
            |_| "invalid_key: 公钥应为 Ed25519 公钥的 base64，并写明 key_id 和 publisher",
        )?;
    }
    let admins = rules::administrators(&access, &epochs, t.now);
    Ok((done, json!(admins)))
}

fn propose(c: &Cluster, t: &mut Tx, owner: &str, reason: &str, p: &Value) -> Outcome<Value> {
    let change = &p["change"];
    let (done, admins) = made(c, t, owner, change)?;
    if !done.widens {
        let said = json!({"by":owner,"reason":reason,"command_id":p["command_id"]});
        return apply(c, t, done, said);
    }
    checked(
        admins.as_array().is_some_and(|all| all.len() > 1),
        "second_administrator_required",
    )?;
    let id = hash(&(owner, &p["command_id"], change));
    let row = json!({"status":"open","change":change,"by":owner,"reason":reason,"at":t.now,
        "before":done.before,"after":done.after});
    t.put(PROPOSAL, &id, &row, None)?;
    proposed(t, "propose", owner, reason, &id)?;
    Ok(
        json!({"status":"proposed","proposal":id,"revision":t.policy.revision,"at":t.now,
        "before":done.before,"after":done.after}),
    )
}

/// The change itself stands in the proposal, and once it is in force in the history of the rules.
fn proposed(t: &mut Tx, action: &str, owner: &str, reason: &str, id: &str) -> Outcome<()> {
    let by = json!({"principal":owner,"role":"admin"});
    let about = json!({"reason":reason,"detail":{"proposal":id}});
    audit::note(t, audit::Kind::Policy, action, &by, about)
}

fn confirm(c: &Cluster, t: &mut Tx, owner: &str, reason: &str, proposal: &Value) -> Outcome<()> {
    let by = text(proposal, "by")?;
    checked(by != owner, "second_administrator_required")?;
    let (done, admins) = made(c, t, by, &proposal["change"])?;
    // Whoever asked may have lost the right to ask meanwhile.
    let still = admins
        .as_array()
        .is_some_and(|all| all.iter().any(|one| one == by));
    checked(still, "proposal_void")?;
    let said = json!({"by":by,"reason":proposal["reason"],"confirmed_by":owner,"confirmed":reason});
    apply(c, t, done, said).map(drop)
}

fn apply(c: &Cluster, t: &mut Tx, done: Changed, mut said: Value) -> Outcome<Value> {
    if done.after.get("limits").is_some() {
        coordination::regroup(t, &c.cfg, &done.rules["limits"])?;
    }
    said["before"] = done.before;
    said["after"] = done.after;
    put(t, &done.rules, &said)?;
    Ok(
        json!({"status":"applied","revision":t.policy.revision,"at":t.now,
        "before":said["before"],"after":said["after"]}),
    )
}

/// The public part of a list of keys, and credentials by their digest. Neither is a secret.
fn show(c: &Cluster, t: &mut Tx, p: &Value) -> Outcome<Value> {
    let before = match &p["before_revision"] {
        Value::Null => i64::MAX,
        n => n.as_i64().ok_or("invalid_before_revision")?,
    };
    let limit = match &p["limit"] {
        Value::Null => 50,
        n => n.as_i64().filter(|n| *n > 0).ok_or("invalid_limit")?,
    };
    let policy = t.policy.clone();
    let rules = &policy.rules;
    let mut values = json!({});
    for field in rules::NUMBERS {
        values[field] = rules[field].clone();
    }
    let access = credentials(c, t);
    let rows = |credentials: &Value| {
        let all = credentials.as_object().into_iter().flatten();
        let all = all.map(|(digest, held)| {
            let mut row = held.clone();
            row["digest"] = json!(digest);
            row
        });
        json!(all.collect::<Vec<_>>())
    };
    let open = t.all(PROPOSAL)?.into_iter().filter_map(|(id, mut row)| {
        (row["status"] == "open").then(|| {
            row["proposal"] = json!(id);
            row
        })
    });
    Ok(json!({"revision":policy.revision,"values":values,
        "publisher_keys":rules["trusted_keys"],"withdrawn_publisher_keys":rules["withdrawn_keys"],
        "release_approvers":rules["release_approvers"],"credentials":rows(&access),
        "credentials_from":if rules["access"].is_null() {"file"} else {"store"},
        "withdrawn_credentials":rows(&rules["withdrawn"]),
        "proposals":open.collect::<Vec<_>>(),"differing":differing(t)?,
        "history":t.policy_changes(before,limit)?,"at":t.now}))
}

/// `migrate --adopt-policy`: the owner of the tables takes over what the file says where it
/// contradicts the rules. It is the way of a deployment with one administrator, and of one that
/// lost its last token.
pub(in crate::cluster) fn adopt(cfg: &Value, reason: &str) -> Outcome<Value> {
    let who = devdesk_adapters::service_cluster::schema_owner(text(cfg, "database")?)?;
    let plan = deployment::Plan::new(Role::Control, cfg, 1)?;
    plan.store(false)?.write(|t| {
        checked(t.policy.revision > 0, "authority_closed")?;
        let fields = compare(t, cfg, Role::Control)?;
        checked(!fields.is_empty(), "nothing_to_change")?;
        let online = |field: &String| field == "tokens" || rules::ONLINE.contains(&field.as_str());
        let fixed: Vec<_> = fields.iter().filter(|f| !online(f)).cloned().collect();
        checked(fixed.is_empty(), &format!("{DIFFERS} {}", fixed.join(", ")))?;
        let people = |field: &String| field == "tokens" || field == "trusted_keys";
        checked(
            t.get("meta", "control_policy")?.is_null() || !fields.iter().any(people),
            "handover_required",
        )?;
        let done = rules::adopt(&t.policy.rules, cfg, &fields).map_err(said)?;
        if fields.iter().any(|field| field == "limits") {
            coordination::regroup(t, cfg, &done.rules["limits"])?;
        }
        let change = json!({"by":who,"offline":true,"reason":reason,
            "before":done.before,"after":done.after});
        put(t, &done.rules, &change)?;
        Ok(json!({"revision":t.policy.revision,"fields":fields}))
    })
}
