//! What a launcher hands to this Host on the command line before it serves:
//! the built-in packages it brings, and the page check of service trials.
use crate::{services, workspace::Workspace};
use devdesk_domain::{Error, Result, err};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// The two settings of the trial page check. Child processes read them from the
/// environment, so an option is only another way to set the variable.
const TRIAL: [(&str, &str); 2] = [
    ("--trial-web-root", "DEVDESK_TRIAL_WEB_ROOT"),
    ("--trial-browser", "DEVDESK_TRIAL_BROWSER_BIN"),
];

struct Builtin {
    directory: PathBuf,
    enable: bool,
}

static BUILTIN: OnceLock<Builtin> = OnceLock::new();

fn option<'a>(args: &'a [String], name: &str) -> Result<Option<&'a str>> {
    let Some(at) = args.iter().position(|arg| arg == name) else {
        return Ok(None);
    };
    args.get(at + 1)
        .map(String::as_str)
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .map(Some)
        .ok_or_else(|| err("invalid_params", format!("{name} 需要路径")))
}

fn builtin(args: &[String]) -> Result<Option<Builtin>> {
    let enable = args.iter().any(|arg| arg == "--enable-builtin-packages");
    match option(args, "--builtin-packages")? {
        Some(directory) => Ok(Some(Builtin {
            directory: directory.into(),
            enable,
        })),
        None if enable => Err(err(
            "invalid_params",
            "--enable-builtin-packages 需要同时用 --builtin-packages 指定内置包目录",
        )),
        None => Ok(None),
    }
}

/// Remembers `--builtin-packages DIR` and `--enable-builtin-packages`. Every data
/// set this process opens is compared with them, also one chosen on the setup page.
pub(crate) fn configure(args: &[String]) -> Result<()> {
    if let Some(settings) = builtin(args)? {
        let _ = BUILTIN.set(settings);
    }
    Ok(())
}

/// The variables the trial options ask for, or `None` when no option was given or
/// the environment already says the same.
fn trial_environment(
    args: &[String],
    current: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<Vec<(&'static str, PathBuf)>>> {
    let mut given = Vec::new();
    for (name, variable) in TRIAL {
        if let Some(path) = option(args, name)? {
            let path = std::fs::canonicalize(path).map_err(|e| {
                err(
                    "invalid_params",
                    format!("{name} 指定的 {path} 不可用：{e}"),
                )
            })?;
            given.push((variable, path));
        }
    }
    if given.is_empty() {
        return Ok(None);
    }
    if given.len() != TRIAL.len() {
        return Err(err(
            "invalid_params",
            "--trial-web-root 和 --trial-browser 需要一起指定",
        ));
    }
    let same = given
        .iter()
        .all(|(variable, path)| current(variable).is_some_and(|value| value == *path));
    Ok((!same).then_some(given))
}

/// Applies the trial options. Changing the environment of a running process is not
/// safe in Rust, so the Host replaces itself once with the variables set. That
/// happens before a data set is opened or a port is bound, and keeps the process id.
pub(crate) fn apply_trial_options(args: &[String]) -> Result<()> {
    let Some(variables) = trial_environment(args, |name| std::env::var_os(name))? else {
        return Ok(());
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let failed = |e: std::io::Error| err("internal", format!("无法应用试装网页选项：{e}"));
        let error = std::process::Command::new(std::env::current_exe().map_err(failed)?)
            .args(std::env::args_os().skip(1))
            .envs(variables)
            .exec();
        Err(failed(error))
    }
    #[cfg(not(unix))]
    {
        let _ = variables;
        Err(err(
            "unsupported",
            "此平台请改用环境变量 DEVDESK_TRIAL_WEB_ROOT 和 DEVDESK_TRIAL_BROWSER_BIN",
        ))
    }
}

/// Compares the opened data set with the supplied packages, enables the newer ones
/// when the launcher asked for it, and prints one line for the operator. The caller
/// already holds the data set's exclusive lock.
pub(crate) fn packages(workspace: &Arc<Workspace>) -> Result<()> {
    if let Some(builtin) = BUILTIN.get() {
        let report = apply(workspace, &builtin.directory, builtin.enable)?;
        eprintln!("{report}");
    }
    Ok(())
}

pub(crate) fn apply(workspace: &Arc<Workspace>, directory: &Path, enable: bool) -> Result<Value> {
    let packages = workspace.domain_packages()?;
    packages.supply_builtin(directory)?;
    let rows = if enable {
        packages.enable_supplied(|projects| workspace.reopen_available_domain_projects(projects))?
    } else {
        packages.builtin_status()?
    };
    for row in rows.iter().filter(|row| row["state"] == "enabled") {
        workspace.discover_domain_projects(row["id"].as_str(), packages.epoch()?)?;
    }
    let carried = services::carry_over(workspace)?;
    Ok(
        json!({"type":"builtin_packages","packages":rows,"carried":carried,
        "renewals":renewals(workspace)?}),
    )
}

/// What an operator has to authorize again because a package changed. A binding
/// between services whose contract stayed the same is carried over before this is
/// read; for everything else callers of such a service are refused and requests
/// that need such a binding wait until it is renewed.
fn renewals(workspace: &Workspace) -> Result<Vec<Value>> {
    let packages = workspace.domain_packages()?;
    let mut rows = Vec::new();
    for (domain, _) in packages.enabled_domain_epochs()? {
        for project in packages.projects(&domain)? {
            if workspace.global.project_removed(&project)? {
                continue;
            }
            let found = project_renewals(workspace, &project).unwrap_or_else(|error: Error| {
                vec![json!({"kind":"unreadable","code":error.code,"reason":error.message})]
            });
            rows.extend(found.into_iter().map(|mut item| {
                item["project_id"] = json!(project);
                item["domain"] = json!(domain);
                item
            }));
        }
    }
    Ok(rows)
}

fn project_renewals(workspace: &Workspace, project: &str) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    let services = services::release::snapshot(workspace, project)?;
    for item in services.as_array().into_iter().flatten() {
        let service = item["service"].as_str().unwrap_or_default();
        let version = item["version"].as_u64().unwrap_or_default();
        if item["published"].is_string() && item["visible"] != true {
            rows.push(
                json!({"kind":"publication","service":service,"version":version,
                "grants":item["grant_count"],
                "fix":"领域包已换版。核对新契约后重新发布该服务（service.publish），原有令牌随之恢复可用"}),
            );
        }
        for binding in services::binding_status(workspace, project, service, version)? {
            if binding["status"] == "stale" {
                rows.push(json!({"kind":"binding","service":service,"version":version,
                    "target_service":binding["service"],"target_version":binding["version"],
                    "target_project_id":binding["target_project_id"],
                    "binding_id":binding["binding_id"],
                    "fix":format!("领域包已换版。核对后以 expected_binding_id={} 重新授权（service.bind）",
                        binding["binding_id"].as_str().unwrap_or_default())}));
            }
        }
    }
    Ok(rows)
}

/// The program file names the build: the same file started again is no update.
pub(super) fn name_build() {
    let file = std::env::current_exe().and_then(std::fs::metadata);
    let named = file.and_then(|file| Ok((file.len(), file.modified()?)));
    match named {
        Ok((size, at)) => {
            let at = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            devdesk_core::set_host_build(format!("{size}-{}", at.as_nanos()));
        }
        Err(error) => eprintln!("cannot name the Host build: {error}"),
    }
}

#[cfg(test)]
#[path = "startup_tests.rs"]
mod tests;
