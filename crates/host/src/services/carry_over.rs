//! An operator binding names the two packages it was approved for. When this Host
//! replaces a package it supplies itself and the bound service still asks for and
//! offers the same, the binding goes on with the new package and keeps a record
//! of it. Every other change waits for the operator, as before: a package that
//! came from elsewhere, and a service whose contract or permissions changed.
use super::*;
use crate::domains;
use std::collections::{BTreeMap, BTreeSet};

/// `demo.flow:3` without its revision. Which revision of its own configuration a
/// service uses changes with every release and is neither its interface nor a
/// permission; which configuration it uses is.
fn identity(text: &str) -> &str {
    match text.rsplit_once(':') {
        Some((identity, revision))
            if !identity.is_empty()
                && !revision.is_empty()
                && revision.bytes().all(|b| b.is_ascii_digit()) =>
        {
            identity
        }
        _ => text,
    }
}

fn unversioned(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(identity(text)),
        Value::Array(items) => items.iter().map(unversioned).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, item)| (key.clone(), unversioned(item)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

/// The operations a service may use. What its pre-flight looks at grants nothing.
fn operations(service: &Value) -> Value {
    let rows = service["operations"].as_object().into_iter().flatten();
    rows.map(|(name, operation)| {
        let mut row = unversioned(operation);
        if operation["target"] == domains::preflight::RPC {
            row["fixed"] = Value::Null;
        }
        if operation["input_schema"].is_object() {
            row["input_schema"] = domains::schema_shape(&operation["input_schema"], true);
        }
        (name.clone(), row)
    })
    .collect::<serde_json::Map<_, _>>()
    .into()
}

/// What the other side of a binding relies on and what the operator allowed: the
/// whole declaration except names, page hints, what it says about itself and the
/// handler behind it.
fn contract(service: &Value) -> Value {
    let mut out = service.clone();
    let Some(fields) = out.as_object_mut() else {
        return Value::Null;
    };
    for wording in ["title", "handler", "ui", "description", "slo", "examples"] {
        fields.remove(wording);
    }
    for schema in ["input_schema", "output_schema"] {
        if service[schema].is_object() {
            out[schema] = domains::schema_shape(&service[schema], true);
        }
    }
    for (at, step) in service["interactions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        out["interactions"][at]["answer_schema"] =
            domains::schema_shape(&step["answer_schema"], true);
    }
    out["operations"] = operations(service);
    for (at, dependency) in service["dependencies"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(callers) = dependency["workflows"].as_array() {
            out["dependencies"][at]["workflows"] = json!(
                callers
                    .iter()
                    .filter_map(|caller| caller.as_str().map(identity))
                    .collect::<BTreeSet<_>>()
            );
        }
    }
    out
}

/// The services of the packages that were replaced, by domain and digest. Several
/// bindings name the same archive, and opening one takes a while. `None` stands for
/// an archive that was removed since.
type Archives = BTreeMap<(String, String), Option<Vec<Value>>>;

/// One package replacement as the binding records it, `None` when this side of
/// the binding has to wait for the operator.
fn replacement(
    w: &Workspace,
    supplied: &BTreeSet<String>,
    archives: &mut Archives,
    spec: &Value,
    approved: &Value,
) -> Result<Option<Value>> {
    let Ok((digest, service)) = definition(w, spec) else {
        return Ok(None);
    };
    let Some(from) = approved.as_str() else {
        return Ok(None);
    };
    let change = json!({"from":from,"to":digest});
    if from == digest {
        return Ok(Some(change));
    }
    if !supplied.contains(&digest) {
        return Ok(None);
    }
    let packages = w.domain_packages()?;
    let domain = packages
        .project_domain(text(spec, "project_id")?)?
        .unwrap_or_default();
    let before = archives
        .entry((domain, from.to_owned()))
        .or_insert_with_key(|(domain, from)| packages.archived_services(domain, from).ok());
    // An archive that was removed since cannot show what the operator approved.
    let Some(before) = before else {
        return Ok(None);
    };
    let same = before
        .iter()
        .find(|s| s["id"] == service["id"] && s["version"] == service["version"])
        .is_some_and(|before| contract(before) == contract(&service));
    Ok(same.then_some(change))
}

/// Every service of the enabled packages' projects by the scope its bindings are
/// kept under.
fn consumers(w: &Workspace) -> Result<BTreeMap<String, Value>> {
    let packages = w.domain_packages()?;
    let mut found = BTreeMap::new();
    for (domain, _) in packages.enabled_domain_epochs()? {
        for project in packages.projects(&domain)? {
            let Ok((_, _, services)) = packages.service_catalog(&project) else {
                continue;
            };
            for service in services {
                let spec = json!({"project_id":project,"service":service["id"],
                    "version":service["version"]});
                found.insert(scope(&spec)?, spec);
            }
        }
    }
    Ok(found)
}

/// Takes the bindings along that a package supplied with this Host left behind,
/// and returns what was carried. The caller has just enabled packages.
pub(crate) fn carry_over(w: &Workspace) -> Result<Vec<Value>> {
    let supplied: BTreeSet<String> = w
        .domain_packages()?
        .builtin_status()?
        .into_iter()
        .filter(|row| row["enabled_digest"] == row["supplied_digest"])
        .filter_map(|row| row["enabled_digest"].as_str().map(str::to_owned))
        .collect();
    let ledger = std::path::Path::new(&w.global.root()).join("domain-services.sqlite3");
    if supplied.is_empty() || !ledger.exists() {
        return Ok(Vec::new());
    }
    let consumers = consumers(w)?;
    let mut ledger = Ledger::open(w)?;
    // Comparing packages is slow, so it is done before anyone has to wait for the ledger.
    let mut archives = Archives::new();
    let mut changes = Vec::new();
    for (key, before) in ledger.read().entries("binding")? {
        let Some(consumer) = before["scope"].as_str().and_then(|s| consumers.get(s)) else {
            continue;
        };
        let mut replaced = |spec: &Value, approved: &Value| {
            replacement(w, &supplied, &mut archives, spec, approved)
        };
        let (Some(own), Some(target)) = (
            replaced(consumer, &before["consumer"])?,
            replaced(&before["target"], &before["digest"])?,
        ) else {
            continue;
        };
        if own["from"] == own["to"] && target["from"] == target["to"] {
            continue;
        }
        let mut binding = before.clone();
        binding["consumer"] = own["to"].clone();
        binding["digest"] = target["to"].clone();
        let record = json!({"at":now(),"reason":"supplied_package_same_contract",
            "consumer_package":own,"provider_package":target});
        match binding["carried"].as_array_mut() {
            Some(records) => records.push(record.clone()),
            None => binding["carried"] = json!([record]),
        }
        let report = json!({"binding_id":binding["binding_id"],"consumer":consumer,
            "target":binding["target"],"record":record});
        changes.push((key, before, binding, report));
    }
    if changes.is_empty() {
        return Ok(Vec::new());
    }
    ledger.write(|tx| {
        let mut carried = Vec::new();
        for (key, before, binding, report) in changes {
            // The operator decided about it in the meantime: that stands.
            if tx.get("binding", &key)?.as_ref() == Some(&before) {
                tx.put("binding", &key, &binding)?;
                carried.push(report);
            }
        }
        Ok(carried)
    })
}

#[cfg(test)]
#[path = "carry_over/tests.rs"]
mod tests;
