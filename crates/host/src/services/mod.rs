//! Package-defined L2 operations. Outside callers never acquire a Host session.
use devdesk_core::ResourceCommitStore;
mod accounting;
pub(crate) mod approval;
mod business;
mod calls;
mod carry_over;
pub(crate) use carry_over::carry_over;
#[cfg(test)]
mod composition_tests;
pub(crate) mod controller;
mod credentials;
mod deadline;
mod feed;
mod feedback;
mod http;
mod idp;
#[cfg(test)]
mod idp_tests;
mod offers;
mod openapi;
mod operations;
pub(crate) mod page_data;
pub(crate) mod pilot_run;
mod problem;
mod purge;
pub(crate) use purge::purge;
mod receipts;
#[cfg(all(test, feature = "builtin-engineering"))]
pub(crate) use receipts::misfits;
mod registry;
pub(crate) mod release;
mod requests;
pub(crate) mod rest;
#[cfg(test)]
mod rest_tests;
mod routing;
mod runner;
mod stats;
pub(crate) use stats::stats;
mod store;
mod throttle;
mod watching;
#[cfg(test)]
mod webhook_tests;
pub(crate) mod webhooks;
pub(crate) mod workbench;
mod workflow;
use super::{
    App, Arc, Error, Value, Workspace, err, json, material_processor, materials, sessions,
};
pub(crate) use calls::ticket_inputs;
use devdesk_adapters::domain_packages::DomainPackages;
use devdesk_core::extension_runtime::now;
use devdesk_domain::{MaterialRef, Result, configuration_hash as hash, require};
pub(crate) use http::{
    chunk, credential, events, external_rpc, feed, file, repeat_status, request_stream,
};
pub(crate) use runner::start_scheduler;
use store::{Ledger, Tx};
use uuid::Uuid;
pub(crate) use watching::delegation_updated;
pub(crate) use workflow::delegated_service;

pub(crate) fn digest_in_use(w: &Workspace, digest: &str) -> Result<Option<String>> {
    if !std::path::Path::new(&w.global.root())
        .join("domain-services.sqlite3")
        .exists()
    {
        return Ok(None);
    }
    Ledger::open(w)?.read().digest_in_use(digest)
}

fn uid() -> String {
    Uuid::new_v4().to_string()
}
fn denied() -> Error {
    err("permission_denied", "服务或请求不可访问")
}
fn unauthenticated() -> Error {
    err("unauthenticated", "缺少有效的服务令牌")
}
fn grant_expired() -> Error {
    err(
        "grant_expired",
        "服务令牌已过期或已撤销，请向操作员重新申请",
    )
}
fn invalid() -> Error {
    err("invalid_params", "服务参数无效")
}
fn text<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p[k].as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(invalid)
}
fn terminal_status(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}
fn terminal(r: &Value) -> bool {
    r["status"].as_str().is_some_and(terminal_status)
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
    organization: Option<String>,
    subject: String,
    owner: String,
    role: String,
    scope: String,
    source: String,
    local: bool,
}
/// Whether a grant admits the scope `key`: its own scope, or one of the scopes of a
/// business-wide grant (`service.grant` with `services`).
fn covers(grant: &Value, key: &str) -> bool {
    grant["scope"] == key
        || grant["scopes"]
            .as_array()
            .is_some_and(|scopes| scopes.iter().any(|s| s == key))
}
impl Access {
    /// The live grant a bearer token names. A missing token row is `unauthenticated`; a
    /// revoked (null) row or an expired one, including a token rotated out after its
    /// overlap, is `grant_expired`. Every failure counts toward the failure throttle.
    fn grant(tx: &Tx<'_>, secret: &str) -> Result<Value> {
        let throttle = throttle::global();
        if throttle.blocked(secret, now()) {
            return Err(err("rate_limited", "令牌认证失败次数过多，请稍后重试"));
        }
        let live = match tx.get("grant", secret)? {
            Some(v) if !v.is_null() => v,
            _ if throttle.saturated(now()) => {
                return Err(err("rate_limited", "认证失败次数过多，请稍后重试"));
            }
            row => {
                throttle.fail(secret, now());
                return Err(if row.is_some() {
                    grant_expired()
                } else {
                    unauthenticated()
                });
            }
        };
        if live["expires_at"].as_u64().unwrap_or(0) <= now() {
            throttle.fail(secret, now());
            return Err(grant_expired());
        }
        Ok(live)
    }
    fn authorize(tx: &Tx<'_>, auth: &Credential, p: &Value) -> Result<Self> {
        let key = scope(p)?;
        let mut organization = None;
        let (subject, source, role, local) = match auth {
            Credential::Local(subject, _) => (
                subject.clone(),
                "host".to_owned(),
                "operator".to_owned(),
                true,
            ),
            Credential::Bearer(secret) => {
                let v = Self::grant(tx, secret)?;
                // A role removed from issuance must not keep reading via old grants.
                if requests::signer(text(&v, "role")?) || !covers(&v, &key) {
                    throttle::global().fail(secret, now());
                    return Err(denied());
                }
                organization = v["organization"].as_str().map(str::to_owned);
                (
                    text(&v, "subject")?.to_owned(),
                    text(&v, "source")?.to_owned(),
                    text(&v, "role")?.to_owned(),
                    false,
                )
            }
        };
        Ok(Self {
            owner: if organization.is_some() {
                hash(&(&key, &source, &subject, &organization))
            } else {
                hash(&(&key, &source, &subject))
            },
            organization,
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
        if r["scope"] != self.scope
            || !visible
            || (!self.local
                && (r["organization"].as_str() != self.organization.as_deref()
                    || r["parent_request_id"].is_string()))
        {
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
/// A token proves who the operator minted it for, not that a person is present. Signing
/// H1/H2/H3 is for a person on a Host session, so no token may carry a signing role.
fn grantable_role(role: &str) -> Result<()> {
    require(
        !requests::signer(role),
        "签署角色不能签发给服务令牌：H1/H2/H3 须由人在 Host 中签署（用 service.interaction_link 取得入口）",
    )?;
    require(matches!(role, "requester" | "reviewer"), "角色无效")
}
/// Operator bindings of a consumer service's dependencies and whether each one
/// is still valid for the installed packages. See `registry::status`.
pub(crate) fn binding_status(
    w: &Workspace,
    project_id: &str,
    service: &str,
    version: u64,
) -> Result<Vec<Value>> {
    let consumer = json!({"project_id":project_id,"service":service,"version":version});
    registry::status(&Ledger::open(w)?.read(), w, &consumer)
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
/// The projects' published services, by the digest of the package they were published from.
pub(crate) fn published(w: &Workspace) -> Result<std::collections::BTreeMap<String, Value>> {
    Ok(Ledger::open(w)?
        .read()
        .entries("published")?
        .into_iter()
        .collect())
}
/// Whether outside callers of this project may use the service as package `digest` has it.
pub(crate) fn is_published(
    published: &std::collections::BTreeMap<String, Value>,
    project: &str,
    service: &Value,
    digest: &Value,
) -> Result<bool> {
    let spec = json!({"project_id":project,"service":service["id"],"version":service["version"]});
    Ok(published.get(&scope(&spec)?) == Some(digest))
}
pub(crate) fn public_contract(mut def: Value) -> Value {
    for field in [
        "handler",
        "materials",
        "ocr",
        "operations",
        "dependencies",
        "internal",
        "delegation_entry",
        "catalog",
    ] {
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
/// Parameters only the Host sets. A bearer caller that sends any of them is refused.
pub(super) const BEARER_FORBIDDEN: &[&str] = &[
    "actor",
    "subject",
    "role",
    "grant",
    "source",
    "operator",
    "signer",
    "subject_id",
    "workflow_ref",
    "organization",
    "parent_request_id",
    "root_request_id",
    "owner",
    "scope",
    "payer",
    "provider",
    "delegation_id",
    "binding_id",
    "workflow_id",
    "deadline",
    "budget",
    "call_revision",
    "target_project_id",
    "call_id",
    "method",
];
/// Resolve a reply lost after submission, without attempting a second write.
pub(crate) fn submission_receipt(app: &App, subject: &str, p: &Value) -> Result<Option<Value>> {
    let w = app.workspace()?;
    let db = Ledger::open(&w)?;
    let tx = db.read();
    let access = Access::authorize(&tx, &Credential::Local(subject.into(), false), p)?;
    let key = hash(&(&access.owner, text(p, "request_key")?));
    Ok(tx
        .get("submission", &key)?
        .map(|row| row["receipt"].clone()))
}
/// Only the original operator may delegate a reviewed submission. Decisions remain on the service page.
pub(crate) fn assistant(app: &App, subject: &str, method: &str, p: &Value) -> Result<Value> {
    require(
        matches!(
            method,
            "service.submit" | "service.get" | "service.describe"
        ),
        "未授权此服务操作",
    )?;
    dispatch(
        app,
        &Credential::Local(subject.to_owned(), false),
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
    let result = perform(app, auth, method, p, chunk)?;
    // New or resumed work does not wait for the next scheduler tick.
    if matches!(
        method,
        "service.submit"
            | "service.respond"
            | "service.cancel"
            | "service.resolve"
            | "service.transaction.local"
    ) {
        app.service_wake.notify_one();
    }
    Ok(result)
}

fn perform(
    app: &App,
    auth: &Credential,
    method: &str,
    p: &Value,
    chunk: Option<&[u8]>,
) -> Result<Value> {
    if !method.starts_with("service.") {
        return Err(denied());
    }
    if matches!(auth, Credential::Bearer(_)) && BEARER_FORBIDDEN.iter().any(|k| p.get(*k).is_some())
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
                    || (s["internal"] != true
                        && (release::pilot(&db.read(), &w, &access, &spec, &digest)?
                            || db
                                .read()
                                .get("published", &access.scope)?
                                .is_some_and(|v| v == digest))))
            {
                release::discover(&db.read(), &access, &digest)?;
                items.push(public_contract(s))
            }
        }
        return Ok(json!({"items":items}));
    }
    let a = Access::authorize(&db.read(), auth, p)?;
    if let Credential::Bearer(secret) = auth {
        credentials::touch(&mut db, secret)?;
    }
    match method {
        "service.transaction.local" => {
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            db.write(|tx| operations::atomic::dispatch(&w, tx, &a, p))
        }
        "service.resolve" if !matches!(auth, Credential::Local(_, true)) => Err(denied()),
        "service.history.purge" => purge::service_history(&w, p, &a),
        "service.bind" | "service.target" | "service.trace" => {
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            if method == "service.trace" {
                return db.snapshot(|tx| {
                    let r = tx.load(text(p, "request_id")?)?;
                    a.check(&r)?;
                    accounting::trace(tx, &w, &r)
                });
            }
            db.write(|tx| registry::admin(tx, &w, &a, method, p))
        }
        "service.feedback_list" => {
            // The operator triages the reports on a project's requests.
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            let limit = p["limit"].as_i64().unwrap_or(50);
            let items = feedback::list(&db.read(), text(p, "project_id")?, limit)?;
            Ok(json!({"items":items}))
        }
        "service.grants" | "service.webhooks" => {
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            if method == "service.webhooks" {
                return webhooks::list(&db.read(), &a.scope);
            }
            let items = db.read().live_grants(&a.scope)?;
            Ok(json!({"items":items}))
        }
        "service.publish"
        | "service.grant"
        | "service.revoke"
        | "service.rotate"
        | "service.webhook_create"
        | "service.webhook_revoke"
        | "service.idp_register" => {
            if !matches!(auth, Credential::Local(_, true)) {
                return Err(denied());
            }
            match method {
                "service.webhook_create" => {
                    return db.write(|tx| webhooks::create(tx, &a.scope, p));
                }
                "service.webhook_revoke" => {
                    return db.write(|tx| webhooks::revoke(tx, &a.scope, p));
                }
                "service.idp_register" => {
                    return db.write(|tx| idp::register(tx, &a.scope, p));
                }
                _ => {}
            }
            if method == "service.revoke" {
                let key = text(p, "grant_id")?;
                return db.write(|tx| {
                    if tx.get("grant", key)?.is_none_or(|v| !covers(&v, &a.scope)) {
                        return Err(denied());
                    }
                    tx.put("grant", key, &Value::Null)?;
                    Ok(json!({"revoked":true}))
                });
            }
            if method == "service.rotate" {
                return db.write(|tx| credentials::rotate(tx, &a.scope, p));
            }
            let (digest, def) = definition(&w, p)?;
            if def["internal"] == true && !(method == "service.publish" && p["enabled"] == false) {
                return Err(denied());
            }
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
            grantable_role(role)?;
            let expires =
                now() + p["ttl_seconds"].as_u64().unwrap_or(86400).clamp(1, 2592000) * 1000;
            let organization = p
                .get("organization")
                .map(|_| text(p, "organization"))
                .transpose()?;
            let mut grant = json!({"scope":a.scope,"subject":text(p,"subject")?,"source":text(p,"source")?,"role":role,"expires_at":expires,"organization":organization,"created_at":now()});
            let mut out = json!({"grant_id":key,"token":token,"expires_at":expires});
            db.write(|tx| {
                if let Some(list) = p.get("services") {
                    let (scopes, services) = business::scopes(tx, &w, p, &digest, list)?;
                    grant["scopes"] = json!(scopes);
                    out["services"] = json!(services);
                }
                tx.put("grant", &key, &grant)
            })?;
            Ok(out)
        }
        "service.describe"
        | "service.query"
        | "service.command"
        | "service.submit"
        | "service.upload.begin"
        | "service.upload.commit"
        | "service.upload.cancel" => {
            let (digest, def) = definition(&w, p)?;
            if def["internal"] == true && (!a.local || method != "service.describe") {
                return Err(denied());
            }
            let pilot = !a.local && release::pilot(&db.read(), &w, &a, p, &digest)?;
            if !a.local
                && !pilot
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
                .require_project_admission(project, a.local || pilot)?;
            if method == "service.query" && p["operation"] == "targets" && def["catalog"] == true {
                return registry::targets(&db.read(), &w, &a, p);
            }
            if method == "service.query" {
                return db.snapshot(|tx| {
                    let a = Access::authorize(tx, auth, p)?;
                    a.requester()?;
                    requests::resource(tx, &a, method, p, &def)
                });
            }
            if method == "service.command" {
                return db.write(|tx| requests::resource(tx, &a, method, p, &def));
            }
            if method == "service.submit" {
                return db.write(|tx| {
                    let a = Access::authorize(tx, auth, p)?;
                    let pilot = !a.local && release::pilot(tx, &w, &a, p, &digest)?;
                    w.domain_packages()?
                        .require_project_admission(project, a.local || pilot)?;
                    if !a.local
                        && !pilot
                        && tx.get("published", &a.scope)?.as_ref() != Some(&json!(digest))
                    {
                        return Err(denied());
                    }
                    if definition(&w, p)?.0 != digest {
                        return Err(denied());
                    }
                    if let Some(pin) = p.get("assistant_pin") {
                        require(
                            a.local
                                && pin["package"] == digest
                                && pin["bindings"] == json!(registry::status(tx, &w, p)?),
                            "服务或依赖已变化，请重新核对",
                        )?;
                    }
                    registry::validate_target(tx, &w, &a, p, &def)?;
                    requests::submit(tx, &w, &a, p, &digest, &def)
                });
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
        _ => request_operation(&mut db, &w, auth, method, p),
    }
}

fn request_operation(
    db: &mut Ledger,
    w: &Workspace,
    auth: &Credential,
    method: &str,
    p: &Value,
) -> Result<Value> {
    let run = |tx: &Tx<'_>| requests::dispatch(tx, w, &Access::authorize(tx, auth, p)?, method, p);
    match method {
        "service.get" => {
            let result =
                db.snapshot(|tx| requests::poll(tx, &Access::authorize(tx, auth, p)?, p))?;
            match result {
                Some(view) => Ok(view),
                None => db.write(run),
            }
        }
        // Keep the grant and list on one WAL snapshot.
        "service.list_requests" | "service.files" | "service.interaction_link" => db.snapshot(run),
        "service.feedback" => {
            db.write(|tx| feedback::submit(tx, &Access::authorize(tx, auth, p)?, p))
        }
        _ => db.write(run),
    }
}
