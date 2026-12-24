//! Token-bound assets and RPC authority for isolated domain pages.
use super::*;
use axum::extract::{Path, Query};
use devdesk_adapters::domain_packages::{DomainPackages, safe_path};
use devdesk_domain::Result;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};

const LEASE_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_LEASES: usize = 384;

// A package can only act on its own projects. Service management stays in the
// trusted shell. File bytes and chunk uploads have separate HTTP boundaries.
const SERVICE_CALLS: &[&str] = &[
    "service.list",
    "service.query",
    "service.command",
    "service.describe",
    "service.get",
    "service.list_requests",
    "service.submit",
    "service.respond",
    "service.files",
    "service.acknowledge",
    "service.cancel",
    "service.history.purge",
    "service.upload.begin",
    "service.upload.commit",
    "service.upload.cancel",
];
const SAFE_READS: &[&str] = &[
    "query.configuration_defaults",
    "query.domain.active",
    "query.domain.l1_catalog",
    "query.domain.contribution",
    "query.domain.invoke",
    "query.project_directory",
];
const DOMAIN_CALLS: &[&str] = &[
    "domain.preflight",
    "domain.project.create",
    "query.domain.storage",
    "query.ui_bootstrap",
    "query.workspace",
    "query.configuration_index",
    "query.configuration_records",
    "role.revise",
];
// Declared catalog reads also work before the user selects a project.
const DOMAIN_CATALOG_READS: &[&str] = &[
    "permission.binding.preflight",
    "permission.profile.export",
    "query.agent_revision",
    "query.configuration_usage",
    "query.integrations",
    "query.model_providers",
    "query.permission_resources",
    "query.spec_lint",
    "query.standard",
    "query.standard_diff",
    "query.standard_usage",
    "query.workflow",
    "query.workflow_requirements",
    "query.workflow_task_preview",
];
const DISCUSSION_CALLS: &[&str] = &[
    "query.role_experience",
    "query.session",
    "query.sessions",
    "session.open",
    "session.delete",
    "conversation.send",
    "conversation.cancel",
    "conversation.delete_turn",
    "experience.delete",
    "interaction.answer",
];
const PROJECT_COMMANDS: &[&str] = &[
    "context.update",
    "document.revise",
    "integration.project.bind",
    "manager.open",
    "orchestration.input",
    "orchestration.open",
    "orchestration.resume",
    "orchestration.takeover",
    "proposal.adopt",
    "proposal.create",
    "proposal.extract",
    "proposal.reject",
    "proposal.revise",
    "repository.reconcile",
    "repository.refresh",
    "tool.call.approve",
    "tool.call.cancel",
    "tool.call.reconcile",
    "work.configuration.update",
];
const PROJECT_WORKFLOW_AUTHORING: &[&str] = &[
    "workflow.create",
    "workflow.delete",
    "workflow.draft.create",
    "workflow.draft.update",
    "workflow.publish",
];

fn blocked_method(method: &str) -> bool {
    method.starts_with("extension.external.")
        || method.starts_with("domain.trust.")
        || matches!(
            method,
            "domain.install"
                | "domain.activate"
                | "domain.deactivate"
                | "domain.uninstall"
                | "domain.review"
                | "query.domain.installed"
                | "query.domain.services"
                | "query.domain.service_stats"
                | "query.domain.sandbox"
                | "domain.sandbox.release"
        )
}

pub(super) fn client_read(method: &str) -> bool {
    use devdesk_core::rpc_contracts::{Access, contract};
    !blocked_method(method)
        && contract(method).is_some_and(|contract| contract.access == Access::Read)
}

// A reducer's workflow permission does not by itself grant the same capability
// to the page. A separate, possibly narrower, workbench binding is explicit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ServiceTarget {
    Unbound,
    Workbench,
    WorkflowOnly,
}

fn service_target(services: &[Value], method: &str) -> ServiceTarget {
    let mut access = ServiceTarget::Unbound;
    for op in services
        .iter()
        .filter_map(|s| s["operations"].as_object())
        .flat_map(|ops| ops.values())
        .filter(|op| op["target"] == method)
    {
        if op["effect"].is_null() {
            return ServiceTarget::Workbench;
        }
        if op["effect"] == "workflow" {
            access = ServiceTarget::WorkflowOnly;
        }
    }
    access
}

fn method_allowed(method: &str, requested: &[String]) -> bool {
    use devdesk_core::rpc_contracts::{Access, contract};
    if blocked_method(method) {
        return false;
    }
    if SAFE_READS.contains(&method) {
        return true;
    }
    if !requested.iter().any(|rpc| rpc == method) {
        return false;
    }
    contract(method).is_some_and(|contract| match contract.access {
        Access::Read => {
            contract.scope == "explicit"
                || DOMAIN_CALLS.contains(&method)
                || DOMAIN_CATALOG_READS.contains(&method)
        }
        Access::Mutation => {
            contract.scope == "explicit"
                && (DISCUSSION_CALLS.contains(&method)
                    || DOMAIN_CALLS.contains(&method)
                    || PROJECT_COMMANDS.contains(&method)
                    || method.starts_with("domain.entity.")
                    || method.starts_with("domain.workflow.")
                    || method.starts_with("workflow.")
                    || method.starts_with("session.")
                    || matches!(
                        method,
                        "material.begin"
                            | "material.commit"
                            | "material.cancel"
                            | "material.process"
                            | "material.received"
                    )
                    || method == "domain.project.remove"
                    || method == "project.configuration.update")
        }
        Access::PlatformRead | Access::PlatformMutation => false,
    })
}

#[derive(Deserialize)]
struct SharedAssets {
    files: BTreeSet<String>,
    styles: Vec<String>,
}

#[derive(Clone)]
pub(super) struct Claims {
    domain: String,
    epoch: u64,
    digest: String,
    contribution: String,
}

#[derive(Clone)]
struct Lease {
    claims: Claims,
    bridge_token: String,
    expiry: tokio::sync::watch::Sender<Instant>,
    shared: Arc<SharedAssets>,
}

#[derive(Default)]
pub(super) struct DomainSandbox {
    leases: Mutex<HashMap<String, Lease>>,
}

impl DomainSandbox {
    fn leases(&self) -> std::sync::MutexGuard<'_, HashMap<String, Lease>> {
        self.leases.lock().unwrap_or_else(|interrupted| {
            // Membership is published in one replacement. An interrupted edit leaves
            // the previous complete leases, including their expiry receivers, in place.
            let leases = interrupted.into_inner();
            self.leases.clear_poison();
            leases
        })
    }

    fn edit_leases<T>(&self, edit: impl FnOnce(&mut HashMap<String, Lease>) -> T) -> T {
        let mut leases = self.leases();
        let mut next = leases.clone();
        let result = edit(&mut next);
        *leases = next;
        result
    }
}

fn permission() -> Error {
    err("permission_denied", "领域页面的能力已过期或超出授权范围")
}

fn read_shared(root: &std::path::Path) -> Result<SharedAssets> {
    let path = root.join("sandbox-assets.json");
    let data = std::fs::read(path).map_err(|_| err("not_found", "Web Core 缺少沙箱资源清单"))?;
    serde_json::from_slice(&data).map_err(|_| err("storage", "Web Core 沙箱资源清单无效"))
}

pub(super) fn issue(app: &App, packages: &DomainPackages, params: &Value) -> Result<Value> {
    let read = |key: &str| {
        params[key]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少领域页面定位信息"))
    };
    let domain = read("domain_id")?;
    let digest = read("digest")?;
    let contribution = read("contribution")?;
    let epoch = params["epoch"]
        .as_u64()
        .ok_or_else(|| err("invalid_params", "缺少领域页面代次"))?;
    let binding = packages.sandbox_binding(domain, epoch, digest, contribution)?;
    let mut methods = binding
        .rpc
        .iter()
        .filter(|method| {
            method_allowed(method, &binding.rpc)
                && service_target(&binding.services, method) != ServiceTarget::WorkflowOnly
        })
        .cloned()
        .collect::<BTreeSet<_>>();
    methods.extend(SAFE_READS.iter().map(|method| (*method).to_owned()));
    if !binding.services.is_empty() {
        methods.extend(SERVICE_CALLS.iter().map(|s| (*s).to_owned()));
    }
    let web_root = app
        .web_root
        .as_ref()
        .ok_or_else(|| err("not_found", "Web Core 不可用"))?;
    let shared = Arc::new(read_shared(web_root)?);
    let asset_token = uuid::Uuid::new_v4().simple().to_string();
    let bridge_token = format!("{asset_token}.{}", uuid::Uuid::new_v4().simple());
    app.sandboxes.edit_leases(|leases| {
        let now = Instant::now();
        leases.retain(|_, lease| *lease.expiry.borrow() > now);
        if leases.len() >= MAX_LEASES {
            return Err(err("busy", "活动领域页面数量达到沙箱上限"));
        }
        leases.insert(
            asset_token.clone(),
            Lease {
                claims: Claims {
                    domain: domain.into(),
                    epoch,
                    digest: digest.into(),
                    contribution: contribution.into(),
                },
                bridge_token: bridge_token.clone(),
                expiry: tokio::sync::watch::channel(now + LEASE_TTL).0,
                shared,
            },
        );
        Ok(())
    })?;
    Ok(json!({
        "src":format!("/domain-sandbox/{domain}/{epoch}/{digest}/{contribution}?asset_token={asset_token}"),
        "asset_token":asset_token,
        "bridge_token":bridge_token,
        "methods":methods,
        "services":binding.services
    }))
}

fn bridge_claims(app: &App, token: &str) -> Result<ActiveBridge> {
    let (asset, _) = token.split_once('.').ok_or_else(permission)?;
    let leases = app.sandboxes.leases();
    let now = Instant::now();
    let lease = leases
        .get(asset)
        .filter(|lease| lease.bridge_token == token && *lease.expiry.borrow() > now)
        .ok_or_else(permission)?;
    lease.expiry.send_replace(now + LEASE_TTL);
    Ok(ActiveBridge {
        claims: lease.claims.clone(),
        expiry: lease.expiry.subscribe(),
    })
}

pub(super) struct ActiveBridge {
    claims: Claims,
    expiry: tokio::sync::watch::Receiver<Instant>,
}

pub(super) fn release(app: &App, token: &str) -> Result<Value> {
    let (asset, _) = token.split_once('.').ok_or_else(permission)?;
    let released = app.sandboxes.edit_leases(|leases| {
        let released = leases
            .get(asset)
            .is_some_and(|lease| lease.bridge_token == token);
        if released {
            leases.remove(asset);
        }
        released
    });
    Ok(json!({"released": released}))
}

fn validate_projects(
    params: &Value,
    mut belongs_to_domain: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    let mut pending = vec![params];
    let mut checked = BTreeSet::new();
    let mut check = |project: &str| {
        if checked.insert(project.to_owned()) && !belongs_to_domain(project)? {
            return Err(permission());
        }
        Ok(())
    };
    while let Some(value) = pending.pop() {
        if let Some(object) = value.as_object() {
            for (key, value) in object.iter().filter(|(_, value)| !value.is_null()) {
                if key == "project_id" || key.ends_with("_project_id") {
                    check(value.as_str().ok_or_else(permission)?)?;
                } else if key == "project_ids" || key.ends_with("_project_ids") {
                    for project in value.as_array().ok_or_else(permission)? {
                        check(project.as_str().ok_or_else(permission)?)?;
                    }
                } else if key == "scope"
                    && let Some(project) = value
                        .as_str()
                        .and_then(|scope| scope.strip_prefix("project:"))
                {
                    check(project)?;
                }
            }
            pending.extend(object.values());
        } else if let Some(items) = value.as_array() {
            pending.extend(items);
        }
    }
    Ok(())
}

pub(crate) fn service_catalog(app: &App, token: &Value) -> Result<Vec<Value>> {
    let claims = bridge_claims(app, token.as_str().ok_or_else(permission)?)?.claims;
    Ok(app
        .workspace()?
        .domain_packages()?
        .sandbox_binding(
            &claims.domain,
            claims.epoch,
            &claims.digest,
            &claims.contribution,
        )?
        .services)
}

pub(super) fn authorize_rpc(
    app: &App,
    token: &Value,
    method: &str,
    params: &mut Value,
    via_service: bool,
) -> Result<Claims> {
    let claims = bridge_claims(app, token.as_str().ok_or_else(permission)?)?.claims;
    let workspace = app.workspace()?;
    let packages = workspace.domain_packages()?;
    let binding = packages.sandbox_binding(
        &claims.domain,
        claims.epoch,
        &claims.digest,
        &claims.contribution,
    )?;
    if SERVICE_CALLS.contains(&method) {
        if binding.services.is_empty()
            || (method != "service.list"
                && !binding.services.iter().any(|service| {
                    service["id"] == params["service"] && service["version"] == params["version"]
                }))
        {
            return Err(permission());
        }
    } else if !method_allowed(method, &binding.rpc)
        || match service_target(&binding.services, method) {
            ServiceTarget::Workbench => !via_service,
            ServiceTarget::WorkflowOnly => true,
            ServiceTarget::Unbound => false,
        }
    {
        // Migrated business calls must resolve through a declared operation.
        return Err(permission());
    }
    let project = params["project_id"]
        .as_str()
        .or_else(|| params["payload"]["project_id"].as_str())
        .map(str::to_owned);
    let global_discussion =
        project.is_none() && params["scope"] == "global" && DISCUSSION_CALLS.contains(&method);
    let global_material = project.as_deref() == Some(devdesk_domain::GLOBAL_DISCUSSION_NAMESPACE)
        && matches!(
            method,
            "material.begin"
                | "material.commit"
                | "material.cancel"
                | "material.describe"
                | "material.received"
        );
    if global_material {
        // A detached discussion never grants authority over the whole global
        // namespace. Revalidate the owning session against the package role.
        if !method_allowed("query.session", &binding.rpc) {
            return Err(permission());
        }
        workspace.authorize_domain_discussion(
            &claims.domain,
            claims.epoch,
            "query.session",
            &mut json!({"id":params["discussion_id"]}),
        )?;
    }
    if params["scope"] == "global"
        && (method == "query.history"
            || (DISCUSSION_CALLS.contains(&method) && !global_discussion)
            || PROJECT_COMMANDS.contains(&method))
    {
        return Err(permission());
    }
    if project.as_deref().is_none_or(str::is_empty)
        && !(global_discussion
            || SAFE_READS.contains(&method)
            || DOMAIN_CALLS.contains(&method)
            || DOMAIN_CATALOG_READS.contains(&method))
    {
        return Err(permission());
    }
    validate_projects(params, |project| {
        if (global_discussion || global_material)
            && project == devdesk_domain::GLOBAL_DISCUSSION_NAMESPACE
        {
            Ok(true)
        } else {
            packages.sandbox_project_matches(&claims.domain, project)
        }
    })?;
    if global_discussion {
        workspace.authorize_domain_discussion(&claims.domain, claims.epoch, method, params)?;
    }
    if method == "role.revise" {
        let (identity, _) = devdesk_domain::parse_source_reference(
            params["target"].as_str().ok_or_else(permission)?,
        )?;
        let owned = packages
            .domain_sources_at(Some(&claims.domain), claims.epoch)?
            .iter()
            .any(|source| source.r#type == "role" && source.definition_id == identity);
        if !owned {
            return Err(permission());
        }
    }
    let fields = params.as_object_mut().ok_or_else(permission)?;
    if let Some(project) = project {
        fields.insert("project_id".into(), json!(project));
    }
    if PROJECT_WORKFLOW_AUTHORING.contains(&method) || method == "work.configuration.update" {
        // The project engine checks the target and destination scopes again.
        fields.insert("local".into(), json!(true));
    }
    fields.insert("domain_id".into(), json!(&claims.domain));
    fields.insert("domain_epoch".into(), json!(claims.epoch));
    if method.starts_with("domain.") || method.starts_with("query.domain.") {
        fields.insert("epoch".into(), json!(claims.epoch));
    }
    Ok(claims)
}

impl Claims {
    pub(super) fn domain_id(&self) -> &str {
        &self.domain
    }

    pub(super) fn scope_response(&self, method: &str, value: &mut Value) {
        if method == "query.domain.active" {
            if let Some(rows) = value["domains"].as_array_mut() {
                rows.retain(|row| row["id"] == self.domain);
            }
            value["epoch"] = json!(self.epoch);
        }
        if let Some(fields) = value.as_object_mut() {
            fields.remove("global_database");
            fields.remove("project_database");
            fields.remove("data_root");
            fields.remove("project_data_root");
        }
    }
}

pub(super) fn authorize_events(
    app: &App,
    token: &str,
    project: Option<&str>,
    epoch: Option<u64>,
) -> Result<ActiveBridge> {
    let bridge = bridge_claims(app, token)?;
    let claims = &bridge.claims;
    let workspace = app.workspace()?;
    let packages = workspace.domain_packages()?;
    packages.sandbox_binding(
        &claims.domain,
        claims.epoch,
        &claims.digest,
        &claims.contribution,
    )?;
    let project = project.ok_or_else(permission)?;
    if epoch != Some(claims.epoch) || !packages.sandbox_project_matches(&claims.domain, project)? {
        return Err(permission());
    }
    Ok(bridge)
}

pub(super) async fn until_bridge_closes(app: Arc<App>, mut bridge: ActiveBridge) {
    let expires = async move {
        loop {
            let deadline = *bridge.expiry.borrow_and_update();
            tokio::select! {
                changed = bridge.expiry.changed() => {
                    if changed.is_err() { return; }
                }
                _ = tokio::time::sleep_until(deadline.into()) => return,
            }
        }
    };
    tokio::select! {
        _ = until_binding_changes(app, bridge.claims) => {},
        _ = expires => {},
    }
}

async fn until_binding_changes(app: Arc<App>, claims: Claims) {
    let mut updates = app.domain_epoch.subscribe();
    loop {
        let app = app.clone();
        let claims = claims.clone();
        let active = tokio::task::spawn_blocking(move || {
            app.workspace()
                .and_then(|workspace| {
                    workspace.domain_packages()?.sandbox_binding(
                        &claims.domain,
                        claims.epoch,
                        &claims.digest,
                        &claims.contribution,
                    )
                })
                .is_ok()
        })
        .await
        .unwrap_or(false);
        if !active || updates.changed().await.is_err() {
            return;
        }
    }
}

#[derive(Deserialize)]
pub(super) struct FrameQuery {
    asset_token: String,
}

type FramePath = (String, u64, String, String);

pub(super) async fn frame(
    State(app): State<Arc<App>>,
    Path((domain, epoch, digest, contribution)): Path<FramePath>,
    Query(query): Query<FrameQuery>,
) -> Response {
    let token = &query.asset_token;
    let shared = {
        let leases = app.sandboxes.leases();
        let Some(lease) = leases.get(token).filter(|lease| {
            *lease.expiry.borrow() > Instant::now()
                && lease.claims.domain == domain
                && lease.claims.epoch == epoch
                && lease.claims.digest == digest
                && lease.claims.contribution == contribution
        }) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        lease.shared.clone()
    };
    let Ok(binding) = app.workspace().and_then(|workspace| {
        workspace
            .domain_packages()?
            .sandbox_binding(&domain, epoch, &digest, &contribution)
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let base = format!("/sandbox-assets/{token}");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let imports = json!({"imports":{
        "/assets/devdesk-ui.mjs":format!("{base}/shared/devdesk-ui.mjs"),
        "/assets/devdesk-kit.mjs":format!("{base}/shared/devdesk-kit.mjs")
    }});
    let boot = json!({"token":token,"entry":format!("{base}/domain/{}", binding.entry),"exportName":binding.export});
    let styles = shared
        .styles
        .iter()
        .map(|path| format!("{base}/shared/{path}"))
        .chain(
            binding
                .styles
                .iter()
                .map(|path| format!("{base}/domain/{path}")),
        )
        .map(|path| {
            format!(
                "<link rel=\"stylesheet\" href=\"{}\">",
                html_attribute(&path)
            )
        })
        .collect::<String>();
    let html = format!(
        "<!doctype html><html lang=\"zh-CN\" data-domain-sandbox><head><meta charset=\"utf-8\">\
        <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
        <title>领域页面</title>{styles}<script type=\"importmap\" nonce=\"{nonce}\">{imports}</script></head>\
        <body><div id=\"root\"></div><script type=\"application/json\" id=\"domain-sandbox-data\">{}</script>\
        <script type=\"module\" src=\"{base}/shared/domain-sandbox.mjs\"></script></body></html>",
        boot.to_string().replace('<', "\\u003c"),
    );
    let origin = &app.origin;
    let csp = format!(
        "sandbox allow-scripts allow-forms allow-modals; default-src 'none'; \
         script-src 'nonce-{nonce}' {origin}{base}/; style-src 'unsafe-inline' {origin}{base}/; \
         img-src {origin}{base}/ data: blob:; font-src {origin}{base}/ data:; \
         connect-src 'none'; form-action 'none'; base-uri 'none'; frame-ancestors 'self'"
    );
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, &csp),
        ],
        html,
    )
        .into_response()
}

fn html_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

pub(super) async fn asset(
    State(app): State<Arc<App>>,
    Path((token, path)): Path<(String, String)>,
) -> Response {
    let (claims, shared) = {
        let leases = app.sandboxes.leases();
        let Some(lease) = leases
            .get(&token)
            .filter(|lease| *lease.expiry.borrow() > Instant::now())
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        (lease.claims.clone(), lease.shared.clone())
    };
    let Some((kind, path)) = path.split_once('/') else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !safe_path(path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let allowed = app.workspace().and_then(|workspace| {
        workspace.domain_packages()?.sandbox_binding(
            &claims.domain,
            claims.epoch,
            &claims.digest,
            &claims.contribution,
        )
    });
    if allowed.is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let bytes = match kind {
        "shared" if shared.files.contains(path) => match &app.web_root {
            Some(root) => tokio::fs::read(root.join("assets").join(path)).await.ok(),
            None => None,
        },
        "domain" => app
            .workspace()
            .and_then(|workspace| {
                Ok(workspace.domain_packages()?.asset(
                    &claims.domain,
                    claims.epoch,
                    &claims.digest,
                    path,
                ))
            })
            .ok()
            .flatten(),
        _ => None,
    };
    let Some(bytes) = bytes else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (
                header::CONTENT_TYPE,
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .essence_str(),
            ),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "null"),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'",
            ),
        ],
        bytes,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_operations_are_not_workbench_permissions() {
        let services = [json!({"operations":{
            "run":{"target":"domain.workflow.start","effect":"workflow"},
            "create":{"target":"domain.entity.put","effect":"workflow"},
            "preferences":{"target":"domain.entity.put","fixed":{"type_ref":"settings:1"}}
        }})];
        assert_eq!(
            service_target(&services, "domain.workflow.start"),
            ServiceTarget::WorkflowOnly
        );
        assert_eq!(
            service_target(&services, "domain.entity.put"),
            ServiceTarget::Workbench
        );
        assert_eq!(
            service_target(&services, "query.workspace"),
            ServiceTarget::Unbound
        );
        assert_eq!(
            service_target(&[], "domain.entity.put"),
            ServiceTarget::Unbound
        );
    }

    #[test]
    fn interrupted_lease_edit_keeps_only_published_claims_and_live_receivers() {
        let sandbox = DomainSandbox::default();
        let expires_at = Instant::now() + LEASE_TTL;
        let (expiry, receiver) = tokio::sync::watch::channel(expires_at);
        let lease = Lease {
            claims: Claims {
                domain: "isolated".into(),
                epoch: 3,
                digest: "pinned".into(),
                contribution: "home".into(),
            },
            bridge_token: "issued.bridge".into(),
            expiry,
            shared: Arc::new(SharedAssets {
                files: Default::default(),
                styles: vec![],
            }),
        };
        sandbox.edit_leases(|leases| leases.insert("issued".into(), lease.clone()));
        let interruption = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sandbox.edit_leases(|leases| {
                leases.remove("issued");
                let mut unpublished = lease;
                unpublished.claims.epoch = 4;
                leases.insert("unpublished".into(), unpublished);
                panic!("interrupted before publishing lease membership");
            });
        }));
        assert!(interruption.is_err());
        let leases = sandbox.leases();
        assert!(!leases.contains_key("unpublished"));
        assert_eq!(leases["issued"].claims.epoch, 3);
        assert_eq!(leases["issued"].bridge_token, "issued.bridge");
        assert_eq!(*receiver.borrow(), expires_at);
        assert!(!receiver.has_changed().unwrap());
        drop(leases);
        sandbox.edit_leases(|leases| leases.remove("issued"));
        assert!(receiver.has_changed().is_err());
    }

    #[test]
    fn sandbox_capabilities_require_a_declaration_for_project_operations() {
        let declared = ["query.domain.entities", "domain.entity.put"].map(str::to_owned);
        assert!(method_allowed("query.project_directory", &[]));
        assert!(method_allowed("query.domain.entities", &declared));
        assert!(method_allowed("domain.entity.put", &declared));
        assert!(!method_allowed("domain.entity.put", &[]));
        for method in [
            "workflow.improvement.configure",
            "workflow.improvement.decide",
            "workflow.improvement.experience",
            "workflow.improvement.rollback",
        ] {
            assert!(!method_allowed(method, &[]));
            assert!(method_allowed(method, &[method.to_owned()]));
        }
        assert!(!method_allowed("query.domain.installed", &[]));
        assert!(!method_allowed("query.domain.services", &[]));
        assert!(!method_allowed("query.domain.service_stats", &[]));
        let administration = ["domain.trust.add", "extension.external.register"];
        let declared = administration.map(str::to_owned);
        for method in administration {
            assert!(!method_allowed(method, &declared));
        }
    }

    #[test]
    fn sandbox_catalog_reads_require_a_declared_read_contract() {
        let catalog = DOMAIN_CATALOG_READS
            .iter()
            .map(|method| (*method).to_owned())
            .collect::<Vec<_>>();
        for method in DOMAIN_CATALOG_READS {
            assert!(method_allowed(method, &catalog), "{method}");
            assert!(!method_allowed(method, &[]), "{method}");
        }
        for method in ["settings.update", "runtime.preparation_status"] {
            assert!(!method_allowed(method, &[method.to_owned()]), "{method}");
        }
    }

    #[test]
    fn project_selectors_are_checked_against_the_same_domain_directory() {
        let belongs = |project: &str| Ok(project == "store-a");
        let selection = json!({"project_id":"store-a", "scope":"project:store-a", "payload":{"project_ids":["store-a"]}});
        assert!(validate_projects(&selection, belongs).is_ok());
        let other_scope = json!({"project_id":"store-a", "scope":"project:store-b"});
        assert_eq!(
            validate_projects(&other_scope, belongs).unwrap_err().code,
            "permission_denied"
        );
    }
}
