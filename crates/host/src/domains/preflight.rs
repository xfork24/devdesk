//! One pre-flight before a request is accepted. It runs before any workflow exists,
//! checks everything the request will need that can be known at that moment, and
//! lists all gaps at once. It only reports: it restores nothing, prepares nothing
//! and never asks a model provider or a recognition engine whether it answers.
//!
//! A service opts in with an operation whose target is [`RPC`]. The operation's
//! `fixed` value says what this package's requests depend on:
//! - `delegation_entry`: the entry whose provider does part of the work;
//! - `page_evidence`: `{pointer, values, when}`, the submitted value that makes a
//!   browser necessary, and where it is settled when the form leaves it open;
//! - `baseline`: pointers to the digest of an installed package the request changes;
//! - `later`: `[{id, title, detail, when}]`, what the package can only know later
//!   and where it is checked then.
//!
//! What an extension group needs is the extension's own knowledge: it answers
//! `extension.preflight` for every project that takes part.
use super::*;
use devdesk_core::Engine;
use devdesk_domain::{MaterialRef, Result};
use std::collections::BTreeSet;

mod coverage;
mod entry;
mod images;
mod machine;
pub(crate) use machine::{Local, Machine};

pub(crate) const RPC: &str = "domain.preflight";
const STATE: &str = "devdesk.preflight.v1";

/// What was submitted: the service it was submitted to, under the id the request
/// keeps, with its form and its sealed files.
pub(crate) struct Request<'a> {
    pub project: &'a str,
    pub id: &'a str,
    pub command: &'a str,
    pub service: &'a Value,
    pub input: &'a Value,
    pub files: Vec<Value>,
}

pub(crate) fn row(id: &str, title: &str, status: &str, detail: impl Into<String>) -> Value {
    json!({"id":id,"title":title,"status":status,"detail":detail.into()})
}

fn missing(id: &str, title: &str, detail: impl Into<String>, fix: &str) -> Value {
    let mut value = row(id, title, "missing", detail);
    value["fix"] = json!(fix);
    value
}

fn deferred(id: &str, title: &str, detail: &str, when: &str) -> Value {
    let mut value = row(id, title, "deferred", detail);
    value["when"] = json!(when);
    value
}

/// The declaration of a service, `None` when it does not ask for a pre-flight.
pub(crate) fn declared(service: &Value) -> Option<&Value> {
    service["operations"]
        .as_object()?
        .values()
        .find(|operation| operation["target"] == RPC)
        .map(|operation| &operation["fixed"])
}

pub(super) fn dispatch(
    workspace: &Workspace,
    packages: &DomainPackages,
    params: &Value,
    epoch: u64,
) -> Result<Value> {
    let text = |key: &str| {
        params[key]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))
    };
    let project = text("project_id")?;
    // Only confirm the epoch here: the checks ask other services, and a package
    // switch must not wait for them.
    packages.with_project(project, epoch, |_| Ok(()))?;
    let (_, _, services) = packages.service_catalog(project)?;
    let service = text("service")?;
    let service = services
        .iter()
        .find(|s| s["id"] == service && s["version"] == params["version"])
        .ok_or_else(|| err("not_found", "当前领域包没有声明此服务"))?;
    run(
        workspace,
        &Local,
        &Request {
            project,
            id: text("entity_id")?,
            command: command_identity(params)?,
            service,
            input: &params["input"],
            files: params["files"].as_array().cloned().unwrap_or_default(),
        },
    )
}

/// The stored receipt of a request, `null` when none was written.
pub(crate) fn stored(engine: &Engine, id: &str) -> Result<Value> {
    Ok(engine
        .store
        .extension_state_get(STATE, id)?
        .map_or(Value::Null, |record| record.value))
}

/// Runs the checks and stores the receipt with the request. The same command
/// returns the receipt it wrote; another command checks again.
pub(crate) fn run(
    workspace: &Workspace,
    machine: &dyn Machine,
    request: &Request<'_>,
) -> Result<Value> {
    let declaration = declared(request.service)
        .ok_or_else(|| err("invalid_params", "此服务没有声明受理前检查"))?;
    let engine = workspace.project_engine(Some(request.project))?;
    let submitted = devdesk_domain::configuration_hash(&(request.input, &request.files));
    let previous = engine.store.extension_state_get(STATE, request.id)?;
    if let Some(saved) = &previous
        && saved.value["command_id"] == request.command
    {
        devdesk_domain::require(
            saved.value["submitted_sha256"] == submitted,
            "同一命令编号对应另一份申请内容",
        )?;
        return Ok(saved.value.clone());
    }
    let items = check(workspace, machine, request, &engine, declaration)?;
    let gaps: Vec<&Value> = items.iter().filter(|i| i["status"] == "missing").collect();
    let receipt = json!({
        "schema_version":1,
        "id":request.id,
        "command_id":request.command,
        "project_id":request.project,
        "service":request.service["id"],
        "service_version":request.service["version"],
        "submitted_sha256":submitted,
        "checked_at":std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        "passed":gaps.is_empty(),
        "message":message(&gaps),
        "items":items,
    });
    engine.store.extension_state_put(
        STATE,
        request.id,
        previous.map(|saved| saved.revision),
        &receipt,
    )?;
    Ok(receipt)
}

/// One text that names every gap and what to do about it.
fn message(gaps: &[&Value]) -> String {
    if gaps.is_empty() {
        return String::new();
    }
    let lines = gaps.iter().enumerate().map(|(at, gap)| {
        format!(
            "\n{}. {}：{}。处理办法：{}。",
            at + 1,
            gap["title"].as_str().unwrap_or_default(),
            gap["detail"].as_str().unwrap_or_default(),
            gap["fix"].as_str().unwrap_or_default()
        )
    });
    format!(
        "受理前检查发现 {} 项缺失，本次申请没有启动。补齐后请重新提交：{}",
        gaps.len(),
        lines.collect::<String>()
    )
}

/// Refuses a start whose pre-flight has gaps. A request that reaches its start
/// without a receipt is checked here, so no route can leave the check out.
pub(crate) fn admit(
    workspace: &Workspace,
    machine: &dyn Machine,
    request: &Request<'_>,
) -> Result<()> {
    if declared(request.service).is_none() {
        return Ok(());
    }
    let engine = workspace.project_engine(Some(request.project))?;
    let mut receipt = stored(&engine, request.id)?;
    if receipt.is_null() {
        receipt = run(workspace, machine, request)?;
    }
    if receipt["passed"] == true {
        return Ok(());
    }
    Err(err(
        "domain_service_rejected",
        receipt["message"].as_str().unwrap_or_default(),
    ))
}

fn check(
    workspace: &Workspace,
    machine: &dyn Machine,
    request: &Request<'_>,
    engine: &Engine,
    declaration: &Value,
) -> Result<Vec<Value>> {
    let mut items = materials(engine, request);
    if let Err(reason) =
        crate::services::approval::check_mode(request.input, machine.approval_rehearsal())
    {
        items.push(missing(
            "approval.mode",
            "审批方式",
            reason.message,
            "选择交互审批并由独立授权人签署",
        ));
    }
    items.extend(baseline(workspace, request, declaration)?);
    let (delegates, found) = delegates(workspace, request, declaration)?;
    items.extend(found);
    let projects: BTreeSet<String> = std::iter::once(request.project.to_owned())
        .chain(delegates)
        .collect();
    items.push(versions(workspace, &projects)?);

    let docker = machine.docker();
    items.push(match &docker {
        Ok(detail) => row("docker", "Docker", "passed", detail),
        Err(reason) => missing(
            "docker",
            "Docker",
            reason,
            "启动本机 Docker，并选中可用的本机上下文",
        ),
    });
    let mut pinned = images::Pinned::default();
    for project in &projects {
        let selected = images::Selected::read(workspace, project)?;
        items.push(coverage::check(&selected));
        pinned.add(workspace, &selected)?;
        let title = &selected.title;
        let answer = machine.extension(
            workspace,
            project,
            json!({"extensions":selected.extensions,
                "request":(project == request.project).then_some(request.input),
                "delivers":(project != request.project).then_some(request.input)}),
        )?;
        for item in answer["items"].as_array().into_iter().flatten() {
            let mut item = item.clone();
            item["project"] = json!(title);
            items.push(item);
        }
        pinned.name(answer["images"].as_array().into_iter().flatten(), title);
    }
    items.extend(pinned.check(machine, docker.is_ok()));
    if declaration["delegation_entry"].is_string() {
        items.push(match machine.sdk() {
            Ok(detail) => row("sdk", "离线 SDK", "passed", detail),
            Err(reason) => missing(
                "sdk",
                "离线 SDK",
                reason,
                "使用完整的发行版，或用 DEVDESK_SDK 指定受管领域 SDK 目录",
            ),
        });
        items.push(match machine.signing_key(workspace) {
            Ok(detail) => row("signing.key", "发布签名", "passed", detail),
            // A trial runs without a trusted signature; only the release needs it.
            Err(reason) if attended(request) => deferred(
                "signing.key",
                "发布签名",
                &reason,
                "没有受信签名时可以试装，正式发布前由操作员配置签名私钥并登记公钥",
            ),
            Err(reason) => missing(
                "signing.key",
                "发布签名",
                reason,
                "用 DEVDESK_DOMAIN_SIGN_KEY 指定 Ed25519 签名私钥后重启 Host，并在发布者信任中登记它的公钥（domain.trust.add）",
            ),
        });
    }
    items.extend(page_evidence(machine, request, declaration));
    items.extend(
        declaration["later"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|later| {
                let mut item = later.clone();
                item["status"] = json!("deferred");
                item
            }),
    );
    Ok(items)
}

fn materials(engine: &Engine, request: &Request<'_>) -> Vec<Value> {
    let (id, title) = ("materials", "已授权材料");
    if request.files.is_empty() {
        return vec![deferred(
            id,
            title,
            "申请没有附材料",
            "需求分析时确认是否需要样例，需要时由提交人补交",
        )];
    }
    let unusable: Vec<Value> = request
        .files
        .iter()
        .filter_map(|file| {
            let reason = serde_json::from_value::<MaterialRef>(file.clone())
                .map_err(|_| err("invalid_params", "材料引用不完整"))
                .and_then(|reference| engine.validate_material(&reference))
                .err()?;
            let name = file["name"].as_str().unwrap_or("未命名文件");
            Some(missing(
                id,
                title,
                format!("{name} 不可用（{}）", reason.message),
                "重新上传这份文件后提交",
            ))
        })
        .collect();
    if unusable.is_empty() {
        let count = request.files.len();
        return vec![row(id, title, "passed", format!("{count} 份已封存"))];
    }
    unusable
}

fn baseline(
    workspace: &Workspace,
    request: &Request<'_>,
    declaration: &Value,
) -> Result<Option<Value>> {
    let Some(digest) = declaration["baseline"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pointer| request.input.pointer(pointer.as_str()?)?.as_str())
        .next()
    else {
        return Ok(None);
    };
    let (id, title) = ("package.baseline", "原包基线");
    let packages = workspace.domain_packages()?;
    let domain = packages
        .project_domain(request.project)?
        .unwrap_or_default();
    Ok(Some(
        match packages.extension_targets(&domain, Some(digest)) {
            Ok(target) if target["active"] == true => row(
                id,
                title,
                "passed",
                target["id"].as_str().unwrap_or_default(),
            ),
            _ => missing(
                id,
                title,
                "选择的领域包已停用或已换版",
                "重新读取已启用的领域包并选择当前基线",
            ),
        },
    ))
}

/// The person who authorizes the delegation also grants its bindings and opens the
/// entry in that step; a silent request has nobody there to do it.
fn attended(request: &Request<'_>) -> bool {
    !crate::services::approval::silent(request.input)
}

/// What an authorization page has to send to close the gap of these bindings.
fn bind_action(
    source: &str,
    service: &str,
    version: u64,
    bindings: &[Value],
    projects: &[Value],
) -> Value {
    let needed: Vec<Value> = bindings
        .iter()
        .filter(|binding| binding["status"] != "bound")
        .map(|binding| {
            json!({"target_service":binding["service"],"target_version":binding["version"],
                "status":binding["status"],"target_project_id":binding["target_project_id"],
                "expected_binding_id":binding["binding_id"]})
        })
        .collect();
    json!({"kind":"service.bind","project_id":source,"service":service,"version":version,
        "bindings":needed,"projects":projects})
}

/// The projects that do delegated parts of the work, and what is wrong with the
/// authorization to call them.
fn delegates(
    workspace: &Workspace,
    request: &Request<'_>,
    declaration: &Value,
) -> Result<(BTreeSet<String>, Vec<Value>)> {
    let packages = workspace.domain_packages()?;
    let (_, _, services) = packages.service_catalog(request.project)?;
    let mut projects = BTreeSet::new();
    // The projects the operator already bound the development services to.
    let mut developers = BTreeSet::new();
    let candidates = match declaration["delegation_entry"].as_str() {
        Some(entry) => entry::projects(workspace, request, entry)?,
        None => Vec::new(),
    };
    let mut items = Vec::new();
    for service in services
        .iter()
        .filter(|service| service["dependencies"].is_array())
    {
        let id = service["id"].as_str().unwrap_or_default();
        let version = service["version"].as_u64().unwrap_or_default();
        let bindings = crate::services::binding_status(workspace, request.project, id, version)?;
        let with = |status: &str| {
            bindings
                .iter()
                .filter(|binding| binding["status"] == status)
                .filter_map(|binding| binding["service"].as_str())
                .collect::<Vec<_>>()
                .join("、")
        };
        projects.extend(
            bindings
                .iter()
                .filter_map(|binding| binding["target_project_id"].as_str())
                .map(str::to_owned),
        );
        developers.extend(
            bindings
                .iter()
                .filter(|binding| {
                    binding["entry"].is_string()
                        && binding["entry"] == declaration["delegation_entry"]
                })
                .filter_map(|binding| binding["target_project_id"].as_str())
                .map(str::to_owned),
        );
        if service["id"] != request.service["id"]
            || service["version"] != request.service["version"]
        {
            continue;
        }
        let (absent, stale) = (with("missing"), with("stale"));
        let mut gaps = Vec::new();
        if !absent.is_empty() {
            gaps.push(format!("没有授权 {absent}"));
        }
        if !stale.is_empty() {
            gaps.push(format!("领域包换版后需要重新授权 {stale}"));
        }
        let (item, title) = ("service.bindings", "内部服务授权");
        let granted_later = declaration["delegation_entry"].is_string() && attended(request);
        if gaps.is_empty() {
            let detail = format!("{} 项有效", bindings.len());
            items.push(row(item, title, "passed", detail));
            continue;
        }
        let mut gap = if granted_later {
            deferred(
                item,
                title,
                &gaps.join("；"),
                "提交前可以在申请页一次授权；没有办的，研发授权时由人选定承接项目并一并授权。分析阶段要做技术探索时，没有授权会停下等待",
            )
        } else {
            missing(
                item,
                title,
                gaps.join("；"),
                "在申请页选定研发项目并一次授权，或由操作员绑定承接项目（service.bind），换版后带上原绑定编号",
            )
        };
        gap["action"] = bind_action(request.project, id, version, &bindings, &candidates);
        items.push(gap);
    }
    let Some(entry) = declaration["delegation_entry"].as_str() else {
        return Ok((projects, items));
    };
    items.extend(entry::check(
        workspace,
        request,
        entry,
        &developers,
        &candidates,
    )?);
    if !projects.is_empty() {
        return Ok((projects, items));
    }
    let (id, title) = ("delegate.project", "承接研发的项目");
    let Some(provider) = packages.delegation_provider(entry)? else {
        items.push(missing(
            id,
            title,
            "没有启用能承接研发委托的领域包",
            "安装并启用提供该受托入口的领域包",
        ));
        return Ok((projects, items));
    };
    let mut candidates = Vec::new();
    for project in packages.projects(&provider.domain_id)? {
        if !workspace.global.project_removed(&project)? {
            candidates.push(project);
        }
    }
    match candidates.len() {
        0 => items.push(missing(
            id,
            title,
            format!("{} 下还没有项目", provider.domain_id),
            "先创建承接研发的项目，并保存它的配置",
        )),
        1 => projects.extend(candidates),
        count => items.push(deferred(
            id,
            title,
            &format!("有 {count} 个项目可以承接，申请没有指定"),
            "工程岗发出研发委托时选定，届时按该项目的配置核对",
        )),
    }
    Ok((projects, items))
}

/// Enabled packages of the projects that take part, against the ones this Host brings.
fn versions(workspace: &Workspace, projects: &BTreeSet<String>) -> Result<Value> {
    let (id, title) = ("packages", "领域包版本");
    let packages = workspace.domain_packages()?;
    let mut domains = BTreeSet::new();
    for project in projects {
        domains.extend(packages.project_domain(project)?);
    }
    let rows: Vec<Value> = packages
        .builtin_status()?
        .into_iter()
        .filter(|row| row["id"].as_str().is_some_and(|d| domains.contains(d)))
        .collect();
    let version = |row: &Value, key: &str| row[key].as_str().unwrap_or("未启用").to_owned();
    let behind: Vec<String> = rows
        .iter()
        .filter(|row| matches!(row["state"].as_str(), Some("outdated" | "incomparable")))
        .map(|row| {
            format!(
                "{} 启用的是 {}，随本版本提供的是 {}",
                row["id"].as_str().unwrap_or_default(),
                version(row, "enabled_version"),
                version(row, "supplied_version")
            )
        })
        .collect();
    if !behind.is_empty() {
        return Ok(missing(
            id,
            title,
            behind.join("；"),
            "以 --enable-builtin-packages 重启 Host，或在领域管理中安装并启用新版",
        ));
    }
    if rows.is_empty() {
        return Ok(row(
            id,
            title,
            "not_applicable",
            "启动时没有提供内置包目录，无法比对",
        ));
    }
    let list = rows
        .iter()
        .map(|row| {
            let note = match row["state"].as_str() {
                Some("rebuilt") => "（内容与随版本提供的不同）",
                Some("ahead") => "（比随版本提供的新）",
                _ => "",
            };
            format!(
                "{} {}{note}",
                row["id"].as_str().unwrap_or_default(),
                version(row, "enabled_version")
            )
        })
        .collect::<Vec<_>>();
    Ok(row(id, title, "passed", list.join("、")))
}

fn page_evidence(
    machine: &dyn Machine,
    request: &Request<'_>,
    declaration: &Value,
) -> Option<Value> {
    let rule = declaration.get("page_evidence")?;
    let (id, title) = ("browser", "页面核对");
    let Some(chosen) = request.input.pointer(rule["pointer"].as_str()?) else {
        return Some(deferred(
            id,
            title,
            "申请没有说明页面形态",
            rule["when"].as_str().unwrap_or_default(),
        ));
    };
    if !rule["values"].as_array()?.contains(chosen) {
        return Some(row(id, title, "not_applicable", "所选形态不需要平台页面"));
    }
    Some(match machine.browser() {
        Ok(detail) => row(id, title, "passed", detail),
        Err(reason) => missing(
            id,
            title,
            reason,
            "启动 Host 时用 --trial-web-root 和 --trial-browser 指定网页源码与浏览器",
        ),
    })
}

// The site under test enables the software package, which needs the engineering extension.
#[cfg(all(test, feature = "builtin-engineering"))]
#[path = "preflight/tests.rs"]
mod tests;
