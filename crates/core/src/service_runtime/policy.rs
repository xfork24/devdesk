//! The rules of a production deployment that change while it runs: what a change may contain, what
//! it makes of the rules, who may decide it alone, and when a deployment file contradicts them.
//!
//! The rules are one object. `concurrency`, `queue_limit` and `retry_limit` are always there. The
//! other fields may be null: `limits`, `stall_ms`, `agent_stall_ms`, `approval_warning_ms`,
//! `trusted_keys`, `release_approvers`, and `access`, whose credentials are kept by the SHA-256 of
//! their token. Without `access` every deployment file decides itself which tokens it accepts.
//! `withdrawn` and `withdrawn_keys` keep what was taken back, so that it never returns by mistake.
use super::*;
use devdesk_domain::MaterialRef;
use serde_json::Map;
use std::collections::{BTreeMap, BTreeSet};

/// Always present, with their first value and the range a deployment may choose from.
const SCHEDULING: [(&str, u64, u64, u64); 3] = [
    ("concurrency", 64, 1, 65_536),
    ("queue_limit", 1000, 1, 1_000_000),
    ("retry_limit", 8, 0, 100),
];
/// Null means the value of the platform.
const TIMES: [(&str, u64, u64, u64); 3] = [
    ("stall_ms", 300_000, 100, 86_400_000),
    ("agent_stall_ms", 1_800_000, 100, 86_400_000),
    ("approval_warning_ms", 86_400_000, 100, 2_592_000_000),
];
/// What `set` may name.
pub const NUMBERS: [&str; 7] = [
    "concurrency",
    "queue_limit",
    "retry_limit",
    "limits",
    "stall_ms",
    "agent_stall_ms",
    "approval_warning_ms",
];
/// Everything a file only starts with, except the tokens. A field that is null in the rules counts
/// as not named.
pub const ONLINE: [&str; 9] = [
    "concurrency",
    "queue_limit",
    "retry_limit",
    "limits",
    "stall_ms",
    "agent_stall_ms",
    "approval_warning_ms",
    "trusted_keys",
    "release_approvers",
];
pub const METERS: [&str; 4] = ["queue", "running", "bytes", "micros"];
pub const ROLES: [&str; 10] = [
    "requester",
    "reviewer",
    "approver",
    "agent",
    "signal",
    "worker",
    "observer",
    "compensator",
    "admin",
    "evidence_reader",
];
/// What a request is accepted with and keeps.
pub const ALLOWANCE: [&str; 3] = ["retry_limit", "stall_ms", "agent_stall_ms"];

fn refuse<T>(code: &str, why: impl Into<String>) -> Result<T> {
    Err(err(code, why))
}
fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}
fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The first value of a number, and the smallest and largest a deployment may choose.
pub fn range(field: &str) -> Option<(u64, u64, u64)> {
    let known = SCHEDULING.iter().chain(&TIMES);
    let mut known = known.filter(|(name, ..)| *name == field);
    known
        .next()
        .map(|(_, first, low, high)| (*first, *low, *high))
}
/// One of the times, in milliseconds.
pub fn time(rules: &Value, field: &str) -> u64 {
    TIMES
        .iter()
        .find(|(name, ..)| *name == field)
        .map_or(0, |(_, default, low, high)| {
            rules[field].as_u64().unwrap_or(*default).clamp(*low, *high)
        })
}

/// The limits per level, each with at least one meter.
pub fn limits(value: &Value) -> Result<()> {
    let levels = value.as_object().filter(|levels| {
        levels.iter().all(|(level, limits)| {
            matches!(level.as_str(), "tenant" | "project" | "service")
                && limits.as_object().is_some_and(|l| {
                    !l.is_empty()
                        && l.iter()
                            .all(|(k, v)| METERS.contains(&k.as_str()) && v.is_u64())
                })
        })
    });
    match levels {
        Some(_) => Ok(()),
        None => refuse(
            "invalid_limits",
            "limits 按 tenant、project、service 给出，每级至少一项 queue、running、bytes 或 micros，取非负整数",
        ),
    }
}

/// The key under which a token is kept.
pub fn fingerprint(token: &str) -> String {
    MaterialRef::digest(token.as_bytes())
}
fn fingerprinted(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
/// A credential as the rules keep it: always with its epoch, and with an end only if it has one.
fn credential(given: &Value) -> Value {
    let mut kept = given.clone();
    kept["auth_epoch"] = json!(given["auth_epoch"].as_u64().unwrap_or(1));
    if let Some(fields) = kept.as_object_mut()
        && fields.get("expires_at").is_some_and(Value::is_null)
    {
        fields.remove("expires_at");
    }
    kept
}
/// The credentials of a deployment file. The tokens themselves stay behind.
pub fn credentials(tokens: &Value) -> Value {
    let kept: Map<_, _> = entries(tokens)
        .map(|(token, actor)| (fingerprint(token), credential(actor)))
        .collect();
    Value::Object(kept)
}
/// Whom a credential speaks for: everything but how long it counts.
fn standing(credential: &Value) -> Value {
    let mut who = credential.clone();
    if let Some(fields) = who.as_object_mut() {
        fields.remove("auth_epoch");
        fields.remove("expires_at");
    }
    who
}

/// The epochs of principals whose rights were revoked. Everybody else is in the first one.
#[derive(Default)]
pub struct Epochs(pub BTreeMap<(String, String), u64>);
impl Epochs {
    pub fn of(&self, credential: &Value) -> u64 {
        let part = |key: &str| credential[key].as_str().unwrap_or_default().to_owned();
        self.0
            .get(&(part("principal"), part("role")))
            .copied()
            .unwrap_or(1)
    }
    pub fn live(&self, credential: &Value, now: u64) -> bool {
        credential["auth_epoch"].as_u64().unwrap_or(1) == self.of(credential)
            && credential["expires_at"].as_u64().is_none_or(|u| u > now)
    }
}
/// The principals who are administrators at this moment.
pub fn administrators<'a>(access: &'a Value, epochs: &Epochs, now: u64) -> BTreeSet<&'a str> {
    entries(access)
        .filter(|(_, c)| c["role"] == "admin" && epochs.live(c, now))
        .filter_map(|(_, c)| c["principal"].as_str())
        .collect()
}

/// The first rules of a deployment, from its file. `access`: whether the rules keep its tokens.
pub fn initial(file: &Value, access: bool) -> Result<Value> {
    let mut rules = json!({"limits":null,"trusted_keys":file["trusted_keys"],
        "release_approvers":file["release_approvers"],"access":null,
        "withdrawn":{},"withdrawn_keys":[]});
    for (field, default, low, high) in SCHEDULING {
        let value = file.get(field).cloned().unwrap_or(json!(default));
        if !value.as_u64().is_some_and(|n| (low..=high).contains(&n)) {
            return refuse("invalid_scheduler_policy", format!("{field} 超出范围"));
        }
        rules[field] = value;
    }
    for (field, ..) in TIMES {
        rules[field] = json!(file[field].as_u64());
    }
    if file.get("limits").is_some() {
        limits(&file["limits"])?;
        rules["limits"] = file["limits"].clone();
    }
    if access {
        rules["access"] = credentials(&file["tokens"]);
    }
    rules["accepted_before"] = allowance(&rules);
    Ok(rules)
}
/// What a request that is accepted under these rules may use.
pub fn allowance(rules: &Value) -> Value {
    let kept = ALLOWANCE.map(|field| (field.to_owned(), rules[field].clone()));
    Value::Object(Map::from_iter(kept))
}

/// What a change makes of the rules.
pub struct Changed {
    pub rules: Value,
    /// Somebody gets a right that nobody had in this way. Two administrators decide on that.
    pub widens: bool,
    /// Only what differs, field by field.
    pub before: Value,
    pub after: Value,
}
struct Draft<'a> {
    old: &'a Value,
    by: &'a str,
    epochs: &'a Epochs,
    now: u64,
    made: Changed,
}

/// `rules["access"]` must hold the credentials in force if the change is about credentials. `by` is
/// the administrator who asks for it.
pub fn change(
    rules: &Value,
    change: &Value,
    by: &str,
    epochs: &Epochs,
    now: u64,
) -> Result<Changed> {
    let parts = change
        .as_object()
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| err("invalid_change", "change 需要写明要改的内容"))?;
    let mut draft = Draft {
        old: rules,
        by,
        epochs,
        now,
        made: Changed {
            rules: rules.clone(),
            widens: false,
            before: json!({}),
            after: json!({}),
        },
    };
    for (part, wanted) in parts {
        match part.as_str() {
            "set" => draft.set(wanted)?,
            "credentials" => draft.credentials(wanted)?,
            "publisher_keys" => draft.keys(wanted)?,
            "release_approvers" => draft.approvers(wanted)?,
            // The name itself is not repeated: it may be a token in the wrong place.
            _ => {
                return refuse(
                    "invalid_change",
                    "可用的变更：set、credentials、publisher_keys、release_approvers",
                );
            }
        }
    }
    if draft.made.rules == *rules {
        return refuse("nothing_to_change", "内容与现行规则相同");
    }
    Ok(draft.made)
}

impl Draft<'_> {
    fn note(&mut self, field: &str, before: Value, after: Value) {
        self.made.before[field] = before;
        self.made.after[field] = after;
    }
    fn set(&mut self, wanted: &Value) -> Result<()> {
        let fields = wanted
            .as_object()
            .filter(|fields| !fields.is_empty())
            .ok_or_else(|| err("invalid_change", "set 需要字段和新值"))?;
        for (field, value) in fields {
            let within = |(_, _, low, high): &(&str, u64, u64, u64)| {
                value.as_u64().is_some_and(|n| (*low..=*high).contains(&n))
            };
            let named = |known: &&(&str, u64, u64, u64)| known.0 == field;
            if field == "limits" {
                if !value.is_null() {
                    limits(value)?;
                }
            } else if let Some(known) = SCHEDULING.iter().find(named) {
                if !within(known) {
                    let (_, _, low, high) = known;
                    return refuse("invalid_change", format!("{field} 应为 {low} 到 {high}"));
                }
            } else if let Some(known) = TIMES.iter().find(named) {
                if !value.is_null() && !within(known) {
                    let (_, _, low, high) = known;
                    return refuse(
                        "invalid_change",
                        format!("{field} 应为 {low} 到 {high} 毫秒，或 null"),
                    );
                }
            } else {
                return refuse(
                    "invalid_change",
                    format!("能在线修改的字段：{}", NUMBERS.join("、")),
                );
            }
            if self.old[field] != *value {
                self.note(field, self.old[field].clone(), value.clone());
                self.made.rules[field] = value.clone();
            }
        }
        Ok(())
    }

    fn credentials(&mut self, wanted: &Value) -> Result<()> {
        only(wanted, &["add", "withdraw"])?;
        let (mut gone, mut new) = (json!({}), json!({}));
        for digest in list(&wanted["withdraw"]) {
            let digest = fingerprinted(digest)
                .ok_or_else(|| err("invalid_credential", "withdraw 需要令牌的 SHA-256"))?;
            let taken = take(&mut self.made.rules["access"], digest)
                .ok_or_else(|| err("unknown_credential", "现行规则中没有这个令牌"))?;
            self.made.rules["withdrawn"][digest] = taken.clone();
            gone[digest] = taken;
        }
        for given in list(&wanted["add"]) {
            let (digest, added) = self.added(given)?;
            self.made.widens |= !self.rotates(&added);
            self.made.rules["access"][&digest] = added.clone();
            new[digest] = added;
        }
        if administrators(&self.made.rules["access"], self.epochs, self.now).is_empty() {
            return refuse("last_administrator", "至少要保留一个有效的管理员令牌");
        }
        self.note("credentials", gone, new);
        Ok(())
    }
    fn added(&self, given: &Value) -> Result<(String, Value)> {
        only(
            given,
            &[
                "digest",
                "principal",
                "role",
                "expires_at",
                "position",
                "namespace",
                "tenant",
                "project_id",
                "service",
            ],
        )?;
        let digest = fingerprinted(&given["digest"]).ok_or_else(|| {
            err(
                "invalid_credential",
                "digest 是令牌的 SHA-256，不要提交令牌本身",
            )
        })?;
        if self.old["access"].get(digest).is_some() || self.old["withdrawn"].get(digest).is_some() {
            return refuse(
                "credential_known",
                "这个令牌已经登记过或已撤销，请换一个新令牌",
            );
        }
        let named = entries(given).all(|(field, value)| {
            matches!(field.as_str(), "digest" | "expires_at")
                || value
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512)
        });
        let known = given["role"].as_str().is_some_and(|r| ROLES.contains(&r));
        if !named || !known || given["principal"].is_null() {
            return refuse("invalid_credential", "需要 principal 和有效的 role");
        }
        if !given["expires_at"].is_null()
            && given["expires_at"].as_u64().is_none_or(|u| u <= self.now)
        {
            return refuse("invalid_credential", "expires_at 应为将来的毫秒时间戳");
        }
        let mut added = credential(given);
        added["auth_epoch"] = json!(self.epochs.of(given));
        if let Some(fields) = added.as_object_mut() {
            fields.remove("digest");
        }
        Ok((digest.to_owned(), added))
    }
    /// Whether the same principal already has everything this credential would give, for as long.
    /// Whoever holds the token of another administrator could confirm what he proposed himself.
    fn rotates(&self, added: &Value) -> bool {
        (added["role"] != "admin" || added["principal"] == self.by)
            && entries(&self.old["access"]).any(|(_, held)| {
                standing(held) == standing(added)
                    && self.epochs.live(held, self.now)
                    && held["expires_at"].as_u64().is_none_or(|end| {
                        added["expires_at"]
                            .as_u64()
                            .is_some_and(|wanted| wanted <= end)
                    })
            })
    }

    fn keys(&mut self, wanted: &Value) -> Result<()> {
        only(wanted, &["add", "withdraw"])?;
        let mut keys = self.old["trusted_keys"]
            .as_array()
            .cloned()
            .ok_or_else(|| {
                err(
                    "unsigned_deployment",
                    "该部署按摘要授权领域包，没有发布公钥",
                )
            })?;
        let mut gone = vec![];
        for id in list(&wanted["withdraw"]) {
            let at = keys
                .iter()
                .position(|key| id.is_string() && key["key_id"] == *id)
                .ok_or_else(|| err("unknown_key", "现行规则中没有这个 key_id"))?;
            gone.push(keys.remove(at));
        }
        let new: Vec<_> = list(&wanted["add"]).cloned().collect();
        for key in &new {
            let taken = |other: &Value| {
                other["key_id"] == key["key_id"] || other["public_key"] == key["public_key"]
            };
            if keys.iter().any(taken) {
                return refuse("invalid_key", "key_id 或公钥已经在使用");
            }
            if gone.iter().any(taken) || list(&self.old["withdrawn_keys"]).any(taken) {
                return refuse("key_withdrawn", "这个 key_id 或公钥已经撤销，不能再次使用");
            }
            keys.push(key.clone());
        }
        self.made.widens |= !new.is_empty();
        let mut withdrawn: Vec<_> = list(&self.old["withdrawn_keys"]).cloned().collect();
        withdrawn.extend(gone.iter().cloned());
        self.made.rules["trusted_keys"] = json!(keys);
        self.made.rules["withdrawn_keys"] = json!(withdrawn);
        self.note("publisher_keys", json!(gone), json!(new));
        Ok(())
    }

    fn approvers(&mut self, wanted: &Value) -> Result<()> {
        let names = |v: &Value| v.as_array().is_some_and(|l| l.iter().all(Value::is_string));
        if !wanted.is_null() && !wanted.as_object().is_some_and(|m| m.values().all(names)) {
            return refuse(
                "invalid_change",
                "release_approvers 按操作列出主体，或为 null",
            );
        }
        let old = &self.old["release_approvers"];
        // Without a list every administrator may decide.
        self.made.widens |= !old.is_null()
            && (wanted.is_null() || pairs(wanted).difference(&pairs(old)).next().is_some());
        if old != wanted {
            self.note("release_approvers", old.clone(), wanted.clone());
            self.made.rules["release_approvers"] = wanted.clone();
        }
        Ok(())
    }
}
fn pairs(approvers: &Value) -> BTreeSet<(&str, &str)> {
    entries(approvers)
        .flat_map(|(op, who)| list(who).filter_map(move |w| Some((op.as_str(), w.as_str()?))))
        .collect()
}
fn only(value: &Value, known: &[&str]) -> Result<()> {
    match value.as_object() {
        Some(fields)
            if !fields.is_empty() && fields.keys().all(|k| known.contains(&k.as_str())) =>
        {
            Ok(())
        }
        _ => refuse("invalid_change", format!("可用字段：{}", known.join("、"))),
    }
}
fn take(map: &mut Value, key: &str) -> Option<Value> {
    map.as_object_mut()?.remove(key)
}

/// Where a deployment file contradicts the rules. A field the file does not name says nothing.
#[derive(Debug, PartialEq)]
pub struct Compared {
    /// The file names something the rules never had.
    pub differs: Vec<String>,
    /// The file has another value than the one in force. It contradicts the rules unless the value
    /// was in force before: then the file only lags behind.
    pub asks: Value,
}
/// `control`: the file belongs to a Control, which also names the tokens and the scheduling.
pub fn compare(rules: &Value, file: &Value, control: bool) -> Compared {
    let mut found = Compared {
        differs: vec![],
        asks: json!({}),
    };
    let scheduling = SCHEDULING.iter().filter(|_| control).map(|(f, ..)| *f);
    let approvers = control.then_some("release_approvers");
    let times = TIMES.iter().map(|(f, ..)| *f);
    for field in scheduling.chain(times).chain(["limits"]).chain(approvers) {
        let given = &file[field];
        // A time that is no number has always meant the value of the platform.
        let says = !given.is_null() && (!field.ends_with("_ms") || given.is_u64());
        if says && *given != rules[field] {
            found.asks[field] = given.clone();
        }
    }
    let known = |key: &Value| {
        list(&rules["trusted_keys"])
            .chain(list(&rules["withdrawn_keys"]))
            .any(|k| k == key)
    };
    let keys = &file["trusted_keys"];
    if !keys.is_null() && (rules["trusted_keys"].is_null() || !list(keys).all(known)) {
        found.differs.push("trusted_keys".into());
    }
    if control && !rules["access"].is_null() {
        let named = credentials(&file["tokens"]);
        let kept = |digest: &str, given: &Value| {
            ["access", "withdrawn"]
                .iter()
                .any(|part| rules[part].get(digest) == Some(given))
        };
        if !entries(&named).all(|(digest, given)| kept(digest, given)) {
            found.differs.push("tokens".into());
        }
    }
    found
}

/// After a handover to a new generation: five people signed exactly the tokens and the publisher
/// keys of this file. Whatever it does not name is taken back, and nothing taken back returns.
pub fn hand_over(rules: &Value, file: &Value) -> Changed {
    let (mut kept, mut gone) = (json!({}), json!({}));
    let mut made = rules.clone();
    for (digest, given) in entries(&credentials(&file["tokens"])) {
        if rules["withdrawn"].get(digest).is_none() {
            kept[digest] = given.clone();
        }
    }
    for (digest, held) in entries(&rules["access"]) {
        if kept.get(digest).is_none() {
            gone[digest] = held.clone();
            made["withdrawn"][digest] = held.clone();
        }
    }
    let new: Map<_, _> = entries(&kept)
        .filter(|(digest, given)| rules["access"].get(*digest) != Some(given))
        .map(|(digest, given)| (digest.clone(), given.clone()))
        .collect();
    let mut before = json!({"credentials":gone});
    let mut after = json!({"credentials":new});
    made["access"] = kept;
    if file["trusted_keys"].is_array() {
        let named = |keys: &Value, key: &Value| list(keys).any(|k| k == key);
        let keys: Vec<_> = list(&file["trusted_keys"])
            .filter(|key| !named(&rules["withdrawn_keys"], key))
            .cloned()
            .collect();
        let lost: Vec<_> = list(&rules["trusted_keys"])
            .filter(|key| !keys.contains(key))
            .cloned()
            .collect();
        let added: Vec<_> = keys
            .iter()
            .filter(|key| !named(&rules["trusted_keys"], key))
            .cloned()
            .collect();
        let mut withdrawn: Vec<_> = list(&rules["withdrawn_keys"]).cloned().collect();
        withdrawn.extend(lost.iter().cloned());
        made["trusted_keys"] = json!(keys);
        made["withdrawn_keys"] = json!(withdrawn);
        before["publisher_keys"] = json!(lost);
        after["publisher_keys"] = json!(added);
    }
    Changed {
        rules: made,
        widens: true,
        before,
        after,
    }
}

/// Takes over what a file says in the fields in which it contradicts the rules. Nothing that was
/// taken back returns, and nobody who has a credential loses it.
pub fn adopt(rules: &Value, file: &Value, fields: &[String]) -> Result<Changed> {
    let mut made = Changed {
        rules: rules.clone(),
        widens: true,
        before: json!({}),
        after: json!({}),
    };
    let first = initial(file, true)?;
    for field in fields {
        let field = field.as_str();
        match field {
            "tokens" => {
                let mut new = json!({});
                for (digest, given) in entries(&first["access"]) {
                    if rules["withdrawn"].get(digest).is_some() {
                        // The file lags behind. The token stays withdrawn.
                        continue;
                    }
                    if rules["access"].get(digest) != Some(given) {
                        new[digest] = given.clone();
                        if made.rules["access"].is_null() {
                            made.rules["access"] = json!({});
                        }
                        made.rules["access"][digest] = given.clone();
                    }
                }
                made.before["credentials"] = json!({});
                made.after["credentials"] = new;
            }
            "trusted_keys" => {
                let mut keys: Vec<_> = list(&rules["trusted_keys"]).cloned().collect();
                let same = |a: &Value, b: &Value| {
                    a["key_id"] == b["key_id"] || a["public_key"] == b["public_key"]
                };
                let new: Vec<_> = list(&file["trusted_keys"])
                    .filter(|key| !list(&rules["withdrawn_keys"]).any(|gone| same(gone, key)))
                    .filter(|key| !keys.contains(key))
                    .cloned()
                    .collect();
                if new.iter().any(|key| keys.iter().any(|k| same(k, key))) {
                    return refuse("invalid_key", "key_id 或公钥已经在使用");
                }
                keys.extend(new.iter().cloned());
                made.rules["trusted_keys"] = json!(keys);
                made.before["publisher_keys"] = json!([]);
                made.after["publisher_keys"] = json!(new);
            }
            _ => {
                made.before[field] = rules[field].clone();
                made.after[field] = first[field].clone();
                made.rules[field] = first[field].clone();
            }
        }
    }
    Ok(made)
}

#[cfg(test)]
#[path = "policy/tests.rs"]
mod tests;
