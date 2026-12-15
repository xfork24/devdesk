//! Package-defined L2 operations. Outside callers never acquire a Host session.
use devdesk_core::ResourceCommitStore;
mod http;
mod requests;
mod runner;
mod store;
pub(crate) mod workbench;
mod workflow;
use super::{
    App, Arc, Error, Value, Workspace, err, json, material_processor, materials, sessions,
};
use devdesk_adapters::domain_packages::DomainPackages;
use devdesk_core::extension_runtime::now;
use devdesk_domain::{MaterialRef, Result, configuration_hash as hash, require};
pub(crate) use http::{chunk, credential, events, external_rpc, file};
pub(crate) use runner::schedule;
use store::{Ledger, Tx};
use uuid::Uuid;

fn uid() -> String {
    Uuid::new_v4().to_string()
}
fn denied() -> Error {
    err("permission_denied", "服务或请求不可访问")
}
fn invalid() -> Error {
    err("invalid_params", "服务参数无效")
}
fn text<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p[k].as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(invalid)
}
fn terminal(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}
fn scope(p: &Value) -> Result<String> {
    Ok(hash(&(
        text(p, "project_id")?,
        text(p, "service")?,
        p["version"].as_u64().ok_or_else(invalid)?,
    )))
}
#[derive(Clone)]
pub(super) enum Credential {
    Local(String, bool),
    Bearer(String),
}
struct Access {
    subject: String,
    owner: String,
    role: String,
    scope: String,
    source: String,
    local: bool,
}
impl Access {
    fn authorize(tx: &Tx<'_>, auth: &Credential, p: &Value) -> Result<Self> {
        let key = scope(p)?;
        let (subject, source, role, local) = match auth {
            Credential::Local(subject, _) => (
                subject.clone(),
                "host".to_owned(),
                "operator".to_owned(),
                true,
            ),
            Credential::Bearer(secret) => {
                let v = tx.get("grant", secret)?.ok_or_else(denied)?;
                if v["scope"] != key || v["expires_at"].as_u64().unwrap_or(0) <= now() {
                    return Err(denied());
                }
                (
                    text(&v, "subject")?.to_owned(),
                    text(&v, "source")?.to_owned(),
                    text(&v, "role")?.to_owned(),
                    false,
                )
            }
        };
        Ok(Self {
            owner: hash(&(&key, &source, &subject)),
            subject,
            role,
            source,
            scope: key,
            local,
        })
    }
    fn check(&self, r: &Value) -> Result<()> {
        let participated = r["decisions"].as_array().is_some_and(|decisions| {
            decisions
                .iter()
                .any(|d| d["subject"] == self.subject && d["role"] == self.role)
        });
        let assigned =
            self.role != "requester" && (r["interaction"]["role"] == self.role || participated);
        let visible =
            self.local || (r["source"] == self.source && (r["owner"] == self.owner || assigned));
        if r["scope"] != self.scope || !visible {
            return Err(denied());
        }
        Ok(())
    }
    fn requester(&self) -> Result<()> {
        if self.local || self.role == "requester" {
            Ok(())
        } else {
            Err(denied())
        }
    }
}
fn definition(w: &Workspace, p: &Value) -> Result<(String, Value)> {
    let (digest, _, services) = w
        .domain_packages()?
        .service_catalog(text(p, "project_id")?)?;
    let def = services
        .into_iter()
        .find(|s| s["id"] == p["service"] && s["version"] == p["version"])
        .ok_or_else(denied)?;
    Ok((digest, def))
}
fn public_contract(mut def: Value) -> Value {
    for field in ["handler", "materials", "operations"] {
        def.as_object_mut().unwrap().remove(field);
    }
    def
}
pub(crate) fn local(
    app: &App,
    principal: &sessions::Principal,
    frame: bool,
    method: &str,
    p: &Value,
) -> Result<Value> {
    if !principal.operator {
        return Err(denied());
    }
    dispatch(
        app,
        &Credential::Local(principal.subject.clone(), !frame),
        method,
        p,
        None,
    )
}
fn dispatch(
    app: &App,
    auth: &Credential,
    method: &str,
    p: &Value,
    chunk: Option<&[u8]>,
) -> Result<Value> {
    if !method.starts_with("service.") {
        return Err(denied());
    }
    if matches!(auth, Credential::Bearer(_))
        && [
            "actor",
            "subject",
            "role",
            "grant",
            "source",
            "operator",
            "signer",
            "subject_id",
            "workflow_ref",
            "method",
        ]
        .iter()
        .any(|k| p.get(*k).is_some())
    {
        return Err(denied());
    }
    let w = app.workspace()?;
    let project = text(p, "project_id")?;
    let mut db = Ledger::open(&w)?;
    if method == "service.list" {
        let (digest, _, services) = w.domain_packages()?.service_catalog(project)?;
        let mut items = Vec::new();
        for s in services {
            let spec = json!({"project_id":project,"service":s["id"],"version":s["version"]});
            if let Ok(access) = Access::authorize(&db.read(), auth, &spec)
                && (access.local
                    || db
                        .read()
                        .get("published", &access.scope)?
                        .is_some_and(|v| v == digest))
            {
                items.push(public_contract(s))
            }
        }
        return Ok(json!({"items":items}));
    }
    let a = Access::authorize(&db.read(), auth, p)?;
    match method {
        "service.publish" | "service.grant" | "service.revoke" => {
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            if method == "service.revoke" {
                let key = text(p, "grant_id")?;
                return db.write(|tx| {
                    if tx.get("grant", key)?.is_none_or(|v| v["scope"] != a.scope) {
                        return Err(denied());
                    }
                    tx.put("grant", key, &Value::Null)?;
                    Ok(json!({"revoked":true}))
                });
            }
            let (digest, def) = definition(&w, p)?;
            if method == "service.publish" {
                let enabled = p["enabled"] != false;
                if enabled {
                    w.domain_packages()?
                        .require_project_admission(project, false)?;
                    require(def["handler"].is_string(), "该服务没有外部请求处理器")?;
                }
                return db.write(|tx| {
                    tx.put(
                        "published",
                        &a.scope,
                        &if enabled { json!(digest) } else { Value::Null },
                    )?;
                    Ok(json!({"enabled":enabled,"digest":digest}))
                });
            }
            let token = format!("ds_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let key = hash(&token);
            let role = text(p, "role")?;
            require(
                matches!(role, "requester" | "reviewer" | "approver"),
                "角色无效",
            )?;
            let expires =
                now() + p["ttl_seconds"].as_u64().unwrap_or(86400).clamp(1, 2592000) * 1000;
            let grant = json!({"scope":a.scope,"subject":text(p,"subject")?,"source":text(p,"source")?,"role":role,"expires_at":expires});
            db.write(|tx| tx.put("grant", &key, &grant))?;
            Ok(json!({"grant_id":key,"token":token,"expires_at":expires}))
        }
        "service.describe"
        | "service.query"
        | "service.command"
        | "service.submit"
        | "service.upload.begin"
        | "service.upload.commit"
        | "service.upload.cancel" => {
            let (digest, def) = definition(&w, p)?;
            if !a.local
                && db
                    .read()
                    .get("published", &a.scope)?
                    .is_none_or(|d| d != digest)
            {
                return Err(denied());
            }
            if method == "service.describe" {
                return Ok(public_contract(def));
            }
            a.requester()?;
            w.domain_packages()?
                .require_project_admission(project, a.local)?;
            if matches!(method, "service.query" | "service.command") {
                return db.write(|tx| requests::resource(tx, &a, method, p, &def));
            }
            if method == "service.submit" {
                return db.write(|tx| requests::submit(tx, &w, &a, p, &digest, &def));
            }
            require(
                def["max_files"].as_u64().unwrap_or_default() > 0 && p["parent"].is_null(),
                "服务不接受上传或替换",
            )?;
            let e = w.project_engine(Some(project))?;
            if let Some(bytes) = chunk {
                return materials::append(&e, &a.owner, project, p, bytes);
            }
            match method {
                "service.upload.begin" => {
                    let mut args = p.clone();
                    args["purpose"] = json!("input");
                    materials::begin(&e, project, &a.owner, &args)
                }
                "service.upload.cancel" => materials::finish(&e, project, &a.owner, p, true),
                _ => {
                    let reference = materials::finish(&e, project, &a.owner, p, false)?;
                    let file = requests::file(reference, "input")?;
                    db.write(|tx| tx.put("upload", &hash(&(&a.owner, &file["file_id"])), &file))?;
                    Ok(requests::metadata(&file))
                }
            }
        }
        _ => db.write(|tx| requests::dispatch(tx, &a, method, p)),
    }
}
