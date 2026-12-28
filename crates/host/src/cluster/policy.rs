//! The rules in force, as this process uses them: who may call, what counts in place of the
//! deployment file, and whether that file still agrees. A process whose file contradicts the rules
//! takes no more work, names the fields, and goes on by itself once they agree again.
use super::*;
use deployment::Role;
use kernel::policy as rules;
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock, RwLock},
    time::Instant,
};
mod change;
mod pins;
pub(super) use change::{adopt, handle};

pub(super) const METHODS: [&str; 2] = ["service.policy", "service.policy.update"];
/// The code of a process that has to agree first. The fields follow after a space.
const DIFFERS: &str = "configuration_differs";
/// How soon a changed file is seen.
pub(super) const LOOK: Duration = Duration::from_secs(3);
/// A process that differs repeats it this often. It counts as gone after three times as long.
const REPEAT_MS: u64 = 10_000;

/// Fields in which this process contradicts the rules.
#[derive(Clone, PartialEq)]
pub(super) struct Differs {
    pub fields: Vec<String>,
    pub since: u64,
}
impl Differs {
    pub fn code(&self) -> String {
        format!("{DIFFERS} {}", self.fields.join(", "))
    }
}
/// The fields a code of this kind names.
pub(super) fn named(code: &str) -> Option<Vec<&str>> {
    let fields = code.strip_prefix(DIFFERS)?.strip_prefix(' ')?;
    Some(fields.split(", ").collect())
}

/// What a process keeps about the rules of one deployment.
#[derive(Default)]
pub(super) struct Local {
    /// The file with the rules of this revision in the place of its first values.
    effective: RwLock<(i64, Arc<Value>)>,
    differs: RwLock<Option<Differs>>,
    /// When a token nobody knew last made this process ask for the rules.
    asked: Mutex<Option<Instant>>,
    /// The file as it was last read, and the revision it was compared with.
    file: Mutex<Option<(Value, i64)>>,
}

/// The publisher keys the deployment was created with. Releases carry this digest, so it stays the
/// same when keys come and go.
pub(super) fn trust_root(deployment: &Value) -> Value {
    deployment[6].clone()
}

fn effective(file: &Value, rules: &Value) -> Value {
    let mut cfg = file.clone();
    if let Some(fields) = cfg.as_object_mut() {
        fields.remove("tokens");
        for field in rules::ONLINE {
            fields.remove(field);
            if !rules[field].is_null() {
                fields.insert(field.into(), rules[field].clone());
            }
        }
        fields.insert("withdrawn_keys".into(), rules["withdrawn_keys"].clone());
    }
    cfg
}

impl Cluster {
    /// The configuration that counts now. Inside a transaction it is never older than what the
    /// transaction works under.
    pub(super) fn rules(&self) -> Arc<Value> {
        let latest = self.db.policy();
        let known = &self.local.effective;
        {
            let known = known.read().unwrap_or_else(|p| p.into_inner());
            if known.0 == latest.revision {
                return known.1.clone();
            }
        }
        let new = Arc::new(effective(&self.cfg, &latest.rules));
        *known.write().unwrap_or_else(|p| p.into_inner()) = (latest.revision, new.clone());
        new
    }
    pub(super) fn differs(&self) -> Option<Differs> {
        let differs = &self.local.differs;
        differs.read().unwrap_or_else(|p| p.into_inner()).clone()
    }
    /// Reads the rules once more, because a token is not known here. Everybody who waits shares the
    /// next question, so strangers cause one at a time and a few in a second.
    fn asks_again(&self) -> bool {
        const PAUSE: Duration = Duration::from_millis(20);
        let arrived = Instant::now();
        let mut asked = self.local.asked.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(last) = *asked {
            if last >= arrived {
                return true;
            }
            std::thread::sleep(PAUSE.saturating_sub(last.elapsed()));
        }
        *asked = Some(Instant::now());
        self.db.read(|_| Ok(())).is_ok()
    }
    /// The credential behind a token under the rules this process knows.
    pub(super) fn credential(&self, token: &str) -> Option<Value> {
        match &self.db.policy().rules["access"] {
            Value::Null => self.cfg["tokens"].get(token).cloned(),
            access => access.get(rules::fingerprint(token)).cloned(),
        }
    }
    /// The credential behind a token, with the digest under which it can be withdrawn.
    pub(super) fn caller(&self, token: &str) -> Outcome<Value> {
        let digest = rules::fingerprint(token);
        let find = || self.credential(token);
        let known = find().or_else(|| self.asks_again().then(find).flatten());
        let mut actor = known.ok_or("denied")?;
        actor["credential"] = json!(digest);
        Ok(actor)
    }
}

/// Whether the actor may still act. An approval that was given names no token: it counts as long as
/// its principal has one for the same role.
pub(super) fn authorize(t: &mut Tx, actor: &Value) -> Outcome<()> {
    let principal = text(actor, "principal")?;
    let role = text(actor, "role")?;
    let auth = t.get("access", &hash(&(principal, role)))?;
    let epoch = auth["epoch"].as_u64().unwrap_or(1);
    let alive = |credential: &Value| {
        credential["auth_epoch"].as_u64().unwrap_or(1) == epoch
            && (credential["expires_at"].is_null()
                || credential["expires_at"].as_u64().is_some_and(|u| u > t.now))
    };
    checked(alive(actor), "denied")?;
    let access = &t.policy.rules["access"];
    // The identity of an adapter is part of its own file.
    let Some(all) = access.as_object().filter(|_| role != "adapter") else {
        return Ok(());
    };
    let same = |held: &Value| held["principal"] == principal && held["role"] == role;
    let known = match actor["credential"].as_str() {
        Some(digest) => all.get(digest).is_some_and(same),
        None => all.values().any(|held| same(held) && alive(held)),
    };
    checked(known, "denied")
}

/// What the file says otherwise than the scope. Values that were in force before only lag behind.
fn compare(t: &mut Tx, file: &Value, role: Role) -> Outcome<Vec<String>> {
    let control = role == Role::Control;
    let policy = t.policy.clone();
    let found = rules::compare(&policy.rules, file, control);
    let mut fields: BTreeSet<_> = found.differs.into_iter().collect();
    if found.asks.as_object().is_some_and(|asks| !asks.is_empty()) {
        fields.extend(t.never_in_force(&found.asks)?);
    }
    fields.extend(pins::differing(t, file, control)?);
    Ok(fields.into_iter().collect())
}

/// Gives a scope without rules the ones of this file, and compares the file otherwise. `strange`:
/// the file does not trust the publisher of a package it names itself.
pub(super) fn settle(t: &mut Tx, cfg: &Value, role: Role, strange: bool) -> Outcome<()> {
    let control = role == Role::Control;
    if t.policy.revision == 0 {
        // The first Control is still at work.
        checked(control, "authority_closed")?;
        checked(!strange, "untrusted_release")?;
        pins::as_before(t, cfg)?;
        let kept = cfg["control_policy"].is_object();
        let first = rules::initial(cfg, kept).map_err(|e| e.code)?;
        put(t, &first, &json!({"by":"file","reason":"first values"}))?;
        return pins::write(t, cfg);
    }
    if control {
        pins::renew(t, cfg)?;
    }
    let fields = compare(t, cfg, role)?;
    if strange && fields.iter().any(|field| field == "trusted_keys") {
        return Err("untrusted_release".into());
    }
    if fields.is_empty() {
        return Ok(());
    }
    Err(Differs { fields, since: 0 }.code())
}

fn put(t: &mut Tx, rules: &Value, change: &Value) -> Outcome<()> {
    checked(t.set_policy(rules, change)?, "stale")?;
    let mut detail = change.clone();
    if let Some(fields) = detail.as_object_mut() {
        fields.remove("by");
        fields.remove("reason");
        fields.insert("revision".into(), json!(t.policy.revision));
    }
    let by = json!({"principal":change["by"],"role":"admin"});
    let about = json!({"reason":change["reason"],"detail":detail});
    audit::note(t, audit::Kind::Policy, "apply", &by, about)
}

/// The packages of the file under the rules in force.
pub(super) fn trusted(
    t: &Tx,
    cfg: &Value,
    packages: &BTreeMap<String, Arc<ServiceBundle>>,
) -> Outcome<()> {
    let cfg = effective(cfg, &t.policy.rules);
    for bundle in packages.values() {
        admission::validate(&cfg, bundle, admission::clock())?;
    }
    Ok(())
}

/// The name of this process in the rows of the scope.
fn process(cfg: &Value, role: Role) -> (String, Value) {
    static ID: OnceLock<String> = OnceLock::new();
    let kind = role.name();
    let node = cfg["node"].as_str().unwrap_or(kind);
    let key = format!("{kind}:{node}-{}", ID.get_or_init(id));
    (key, json!({"node":node,"role":kind}))
}
/// Tells the others in what this process differs, or that it agrees again. It is the only thing a
/// process that differs writes on its own account.
pub(super) fn tell(db: &Store, cfg: &Value, role: Role, fields: &[&str]) -> Outcome<()> {
    let (key, mut row) = process(cfg, role);
    db.shared(|t| {
        let old = t.get("replica", &key)?;
        let same = old["fields"] == json!(fields);
        let recent = |at: u64| at + REPEAT_MS > t.now;
        let quiet = fields.is_empty() && (old.is_null() || same);
        if quiet || same && old["at_ms"].as_u64().is_some_and(recent) {
            return Ok(());
        }
        let known = old["since"].as_u64().filter(|_| !fields.is_empty());
        row["fields"] = json!(fields);
        row["since"] = json!(known);
        if known.is_none() && !fields.is_empty() {
            row["since"] = json!(t.now);
        }
        row["at_ms"] = json!(t.now);
        t.put("replica", &key, &row, None)
    })
}
/// The processes that differ now.
pub(super) fn differing(t: &mut Tx) -> Outcome<Vec<Value>> {
    let now = t.now;
    let rows = t.all("replica")?.into_iter().map(|(_, row)| row);
    Ok(rows
        .filter(|row| {
            row["at_ms"]
                .as_u64()
                .is_some_and(|at| at + 3 * REPEAT_MS > now)
                && row["fields"].as_array().is_some_and(|f| !f.is_empty())
        })
        .collect())
}

/// Reads the rules, because somebody changed them. Whoever works learns of it anyway.
pub(super) fn refresh(c: &Arc<Cluster>) -> Outcome<()> {
    c.db.read(|_| Ok(()))
}
/// Compares the file on the disk with the rules. One that cannot be read says nothing new.
pub(super) fn look(c: &Arc<Cluster>) -> Outcome<()> {
    let Some(path) = &c.path else {
        return Ok(());
    };
    let known = {
        let file = c.local.file.lock().unwrap_or_else(|p| p.into_inner());
        file.clone().unwrap_or_else(|| (c.cfg.clone(), 0))
    };
    let read = private_config(path).ok().filter(Value::is_object);
    let file = read.unwrap_or_else(|| known.0.clone());
    let before = c.differs();
    let revision = c.db.policy().revision;
    if before.is_none() && known == (file.clone(), revision) {
        return Ok(());
    }
    let fields = c.db.read(|t| {
        let mut fields = compare(t, &file, c.role)?;
        // What the process was started with still decides some of its work.
        fields.extend(compare(t, &c.cfg, c.role)?);
        fields.extend(pins::moved(t, &c.cfg, &file)?);
        fields.sort();
        fields.dedup();
        Ok(fields)
    })?;
    *c.local.file.lock().unwrap_or_else(|p| p.into_inner()) = Some((file, revision));
    let after = (!fields.is_empty()).then(|| Differs {
        since: before.as_ref().map_or_else(admission::clock, |b| b.since),
        fields,
    });
    if before.as_ref().map(Differs::code) != after.as_ref().map(Differs::code) {
        match &after {
            Some(why) => journal::failed(
                Error,
                "configuration.differs",
                DIFFERS,
                json!({"fields":why.fields}),
            ),
            None => journal::write(Info, "configuration.agrees", json!({})),
        }
    }
    let changed = before != after;
    *c.local.differs.write().unwrap_or_else(|p| p.into_inner()) = after.clone();
    if changed {
        background::wake();
    }
    if before.is_none() && after.is_none() {
        return Ok(());
    }
    let fields = after.map(|d| d.fields).unwrap_or_default();
    let fields: Vec<_> = fields.iter().map(String::as_str).collect();
    tell(&c.db, &c.cfg, c.role, &fields)
}
