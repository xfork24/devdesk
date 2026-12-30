//! Where handler containers run. By default that is the `docker` of this machine, and their files
//! lie in the state directory of the account. A production node names a rootless Podman by its socket, and a
//! directory that the engine sees under the same path. The service manager may give both of them
//! different temporary directories.
//!
//! An engine that cannot apply a limit starts the container without it and says nothing. So the
//! limits are read back from inside a running worker before the node takes any work.
use super::{
    shared_files::{self, SharedFile},
    *,
};
use crate::{docker, process};
use std::{
    fs::{DirBuilder, File, Permissions},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);
const RUN: &str = "devdesk.run";
const NODE: &str = "devdesk.node";
/// Neither the engine's account nor the image's root, but one of the account's subordinate ids.
const NOBODY: &str = "65534:65534";
pub(crate) const CHECK: &[u8] = include_bytes!("../../runtime/node-check.mjs");
pub(super) const CHECK_HANDLER: &str = "node.check";

struct Node {
    url: String,
    directory: PathBuf,
    /// Files of this process. The lock tells other processes that it is alive.
    run: PathBuf,
    _lock: File,
}

static DEPLOYED: OnceLock<Node> = OnceLock::new();

fn refused(reason: String) -> Error {
    err("invalid_handler_directory", reason)
}

/// Uses the engine behind `socket` and hands it files through `directory` from now on.
pub fn deploy(socket: &Path, directory: &Path) -> Result<()> {
    let absolute = socket.is_absolute() && directory.is_absolute();
    if !absolute || socket.to_str().is_none() || directory.to_str().is_none() {
        return Err(refused(
            "容器运行时的套接字与处理器目录必须是绝对路径".into(),
        ));
    }
    private(directory)?;
    let (run, lock) = enter(directory)?;
    let node = Node {
        url: format!("unix://{}", socket.display()),
        directory: directory.to_owned(),
        run,
        _lock: lock,
    };
    DEPLOYED
        .set(node)
        .map_err(|_| err("invalid_state", "容器运行时已经配置"))
}

/// Whether nobody but this account, and the engine passing through, can reach the files.
fn private(directory: &Path) -> Result<()> {
    let shown = directory.display();
    let meta = fs::symlink_metadata(directory)
        .map_err(|error| refused(format!("处理器目录 {shown} 不可用：{error}")))?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let account = unsafe { libc::geteuid() };
    if !meta.is_dir() {
        return Err(refused(format!("处理器目录 {shown} 不是目录")));
    }
    if meta.uid() != account {
        return Err(refused(format!(
            "处理器目录 {shown} 属于用户 {}，应属于运行本进程的用户 {account}",
            meta.uid()
        )));
    }
    if meta.mode() & 0o027 != 0 {
        return Err(refused(format!(
            "处理器目录 {shown} 的权限为 {:o}，其他用户不得访问，属组不得写入",
            meta.mode() & 0o7777
        )));
    }
    Ok(())
}

/// A directory of this process. What earlier processes left behind is removed first.
fn enter(directory: &Path) -> Result<(PathBuf, File)> {
    let failed = |error: std::io::Error| {
        refused(format!(
            "处理器目录 {} 不可写：{error}",
            directory.display()
        ))
    };
    // Another process may start at the same time. It must not take our new directory for dead.
    let door = File::create(directory.join(".lock")).map_err(failed)?;
    door.lock().map_err(failed)?;
    for entry in fs::read_dir(directory).map_err(failed)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with("run-") && !alive(&entry.path()) {
            fs::remove_dir_all(entry.path()).map_err(failed)?;
        }
    }
    let run = directory.join(format!("run-{}", Uuid::new_v4().simple()));
    fs::create_dir(&run).map_err(failed)?;
    // The group is the engine's. It needs to pass, not to list.
    fs::set_permissions(&run, Permissions::from_mode(0o710)).map_err(failed)?;
    let lock = File::create(run.join("lock")).map_err(failed)?;
    lock.lock().map_err(failed)?;
    Ok((run, lock))
}

fn alive(run: &Path) -> bool {
    File::open(run.join("lock"))
        .is_ok_and(|lock| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

/// Removes the files of this process at an orderly end.
pub(super) fn leave() {
    if let Some(node) = DEPLOYED.get()
        && let Err(error) = fs::remove_dir_all(&node.run)
    {
        eprintln!("handler files: {error}");
    }
}

/// Where containers find the files they mount. The engine reads them under the same path.
fn shelf() -> Result<PathBuf> {
    if let Some(node) = DEPLOYED.get() {
        return Ok(node.run.clone());
    }
    let directory = std::env::home_dir()
        .ok_or_else(|| err("storage_error", "无法确定处理器文件目录"))?
        .join(".local/state/devdesk/handlers");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .map_err(storage)?;
    Ok(directory)
}

/// A file for the sandbox, shared by everybody who mounts the same content.
pub(crate) fn file(body: &[u8]) -> Result<SharedFile> {
    shared_files::share(&shelf()?, body)
}

/// A directory for the notes of one run. A deployed node clears them with its other files.
pub(crate) fn scratch() -> std::io::Result<tempfile::TempDir> {
    match DEPLOYED.get() {
        Some(node) => tempfile::tempdir_in(&node.run),
        None => tempfile::tempdir(),
    }
}

fn client(node: Option<&Node>) -> Command {
    let mut command = Command::new(if node.is_some() { "podman" } else { "docker" });
    if let Some(node) = node {
        // The service manager talks to this process, not to its containers.
        command
            .env_remove("NOTIFY_SOCKET")
            .args(["--url", &node.url]);
    }
    command
}

/// Whether a production node named its engine. Such a node runs no egress networks.
pub(crate) fn deployed() -> bool {
    DEPLOYED.get().is_some()
}

pub(crate) fn engine() -> Command {
    client(DEPLOYED.get())
}

/// What Podman does differently from Docker unless it is told otherwise.
pub(crate) fn options() -> Vec<String> {
    DEPLOYED.get().map(podman_options).unwrap_or_default()
}

fn podman_options(node: &Node) -> Vec<String> {
    let run = node.run.file_name().unwrap_or_default().to_string_lossy();
    vec![
        // A read-only root would still have writable /tmp, /run and /var/tmp.
        "--read-only-tmpfs=false".into(),
        // The answers of a handler are business data and would go to the journal.
        "--log-driver=none".into(),
        format!("--user={NOBODY}"),
        format!("--label={RUN}={run}"),
        format!("--label={NODE}={}", node.directory.display()),
    ]
}

pub(crate) fn ask(args: &[&str]) -> Result<process::Output> {
    let mut command = engine();
    command.args(args);
    process::capture_command_split(command, LIMIT, None)
}

/// Containers of this process that a busy engine did not remove when asked.
static LEFT: Mutex<Vec<String>> = Mutex::new(vec![]);

pub(crate) fn remove(container: &str) {
    if !removed(container) {
        LEFT.lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(container.into());
    }
}

fn removed(container: &str) -> bool {
    match DEPLOYED.get() {
        // Without a time Podman first waits ten seconds for a process that ignores SIGTERM.
        Some(_) => ask(&["rm", "--force", "--time=0", "--ignore", container]),
        None => ask(&["rm", "-f", container]),
    }
    .is_ok_and(|output| {
        output.code == 0 || String::from_utf8_lossy(&output.stderr).contains("No such container")
    })
}

/// Whether the engine answers. A deployed one must not run as root.
pub(crate) fn answering() -> Result<()> {
    let Some(node) = DEPLOYED.get() else {
        return match docker::daemon_info("{{.ServerVersion}}", LIMIT) {
            Err(error) if error.code == "provider_unavailable" => Err(err(
                docker::DAEMON_UNAVAILABLE,
                format!(
                    "本节点没有容器运行时，不能执行 ESM 处理器（{}）",
                    error.message
                ),
            )),
            answer => answer.map(drop),
        };
    };
    let unavailable = |detail: String| {
        err(
            docker::DAEMON_UNAVAILABLE,
            format!("无法连接容器运行时 {}（{detail}）", node.url),
        )
    };
    let info = ask(&["info", "--format", "{{.Host.Security.Rootless}}"])
        .map_err(|error| unavailable(error.message))?;
    if info.code != 0 {
        // Podman first gives general advice. The reason is its last line.
        let reason = info.stderr.trim_ascii().rsplit(|b| *b == b'\n').next();
        return Err(unavailable(
            docker::safe_docker_stderr(reason.unwrap_or_default()).unwrap_or_default(),
        ));
    }
    if info.stdout.trim_ascii() != b"true" {
        return Err(err(
            "container_engine_privileged",
            format!(
                "容器运行时 {} 以 root 运行，应使用专用账户的 rootless 运行时",
                node.url
            ),
        ));
    }
    Ok(())
}

pub(super) fn image(reference: &str) -> Result<()> {
    let found = ask(&["image", "inspect", "--format", "{{.Id}}", reference])?;
    if found.code == 0 {
        return Ok(());
    }
    // The daemon may have gone away since the last probe. A failed inspect
    // alone cannot distinguish a missing image from a disconnected node.
    if DEPLOYED.get().is_none() && docker::disconnected(&found.stderr) {
        return Err(err(
            docker::DAEMON_UNAVAILABLE,
            docker::DAEMON_UNAVAILABLE_MESSAGE,
        ));
    }
    answering()?;
    let pull = DEPLOYED.get().map_or_else(
        || format!("docker pull {reference}"),
        |node| {
            format!(
                "podman --url {} pull docker.io/library/{reference}",
                node.url
            )
        },
    );
    Err(err(
        "worker_image_missing",
        format!("缺少领域处理器镜像，请在本节点执行 {pull}"),
    ))
}

/// Ends containers of processes that are gone, and those that could not be removed before. A handler
/// in an endless loop outlives its host.
pub(crate) fn sweep() {
    if let Ok(shelf) = shelf() {
        shared_files::forget(&shelf, shared_files::UNUSED);
    }
    for container in std::mem::take(&mut *LEFT.lock().unwrap_or_else(|p| p.into_inner())) {
        remove(&container);
    }
    let Some(node) = DEPLOYED.get() else {
        return crate::docker_lease::sweep();
    };
    let ours = format!("--filter=label={NODE}={}", node.directory.display());
    let format = format!("--format={{{{.ID}}}} {{{{index .Labels \"{RUN}\"}}}}");
    let Ok(listed) = ask(&["ps", "--all", "--no-trunc", &ours, &format]) else {
        return;
    };
    // Listed before the directories are looked at: a new process makes its directory first.
    for row in String::from_utf8_lossy(&listed.stdout).lines() {
        if let Some((container, run)) = row.split_once(' ')
            && !alive(&node.directory.join(run))
        {
            eprintln!("handler container of an ended process removed: {container}");
            remove(container);
        }
    }
}

/// Compares what the worker found inside its sandbox with what the engine was asked for.
pub(crate) fn confined(found: &Value, memory: u64, cpus: u64, pids: u64) -> Result<()> {
    let number = |key: &str| found[key].as_str().and_then(|v| v.parse::<u64>().ok());
    let mut missing = vec![];
    let mut need = |held: bool, name: &str, shown: &Value| {
        if !held {
            missing.push(format!("{name}（实际为 {shown}）"));
        }
    };
    need(
        number("memory").is_some_and(|n| n <= memory),
        "内存上限",
        &found["memory"],
    );
    let share = found["cpu"].as_str().and_then(|v| {
        let (quota, period) = v.split_once(' ')?;
        Some((quota.parse::<u64>().ok()?, period.parse::<u64>().ok()?))
    });
    need(
        share.is_some_and(|(quota, period)| quota <= cpus * period),
        "CPU 上限",
        &found["cpu"],
    );
    need(
        number("pids").is_some_and(|n| n <= pids),
        "进程数上限",
        &found["pids"],
    );
    need(
        found["capabilities"] == "0000000000000000",
        "移除能力",
        &found["capabilities"],
    );
    need(
        found["no_new_privileges"] == "1",
        "禁止提权",
        &found["no_new_privileges"],
    );
    need(
        found["interfaces"] == json!(["lo"]),
        "断开网络",
        &found["interfaces"],
    );
    need(
        found["writable"] == json!([]),
        "只读文件系统",
        &found["writable"],
    );
    if missing.is_empty() {
        return Ok(());
    }
    Err(err(
        "sandbox_unconfined",
        format!(
            "容器运行时没有落实隔离要求：{}{}",
            missing.join("、"),
            if missing.iter().any(|m| m.contains("上限")) {
                "。请检查 cgroup v2 是否把 memory、cpu、pids 委派给了容器运行时的账户"
            } else {
                ""
            }
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Value {
        json!({"memory":"134217728","cpu":"100000 100000","pids":"48","capabilities":"0000000000000000",
            "no_new_privileges":"1","interfaces":["lo"],"writable":[]})
    }

    #[test]
    fn a_sandbox_without_one_of_its_limits_is_refused_by_name() {
        let judge = |found: &Value| confined(found, 134_217_728, 1, 48);
        judge(&found()).unwrap();
        for (key, value, name) in [
            // What a rootless engine without a delegated cgroup really reports.
            ("memory", json!("max"), "内存上限"),
            ("cpu", json!("max 100000"), "CPU 上限"),
            ("pids", json!("4598"), "进程数上限"),
            // cgroup v1 has no such file.
            ("memory", Value::Null, "内存上限"),
            ("capabilities", json!("00000000a80425fb"), "移除能力"),
            ("no_new_privileges", json!("0"), "禁止提权"),
            ("interfaces", json!(["lo", "eth0"]), "断开网络"),
            ("writable", json!(["/tmp"]), "只读文件系统"),
        ] {
            let mut changed = found();
            changed[key] = value;
            let error = judge(&changed).unwrap_err();
            assert_eq!(error.code, "sandbox_unconfined");
            assert!(error.message.contains(name), "{}", error.message);
        }
    }

    #[test]
    fn only_a_private_directory_of_this_account_holds_handler_files() {
        let root = tempfile::tempdir().unwrap();
        let place = root.path().join("handlers");
        assert!(private(&place).unwrap_err().message.contains("不可用"));
        fs::create_dir(&place).unwrap();
        for (mode, allowed) in [(0o755, false), (0o770, false), (0o710, true), (0o700, true)] {
            fs::set_permissions(&place, Permissions::from_mode(mode)).unwrap();
            assert_eq!(private(&place).is_ok(), allowed, "{mode:o}");
        }
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&place, &link).unwrap();
        assert!(private(&link).unwrap_err().message.contains("不是目录"));
        assert!(private(Path::new("/")).is_err());
    }

    #[test]
    fn a_new_process_clears_what_dead_ones_left_and_nothing_of_the_living() {
        let root = tempfile::tempdir().unwrap();
        let (crashed, lock) = enter(root.path()).unwrap();
        fs::write(crashed.join("entry"), b"module").unwrap();
        let (living, _held) = enter(root.path()).unwrap();
        assert!(crashed.exists() && alive(&crashed));
        drop(lock);
        let (next, _lock) = enter(root.path()).unwrap();
        assert!(!crashed.exists());
        assert!(living.exists() && next.exists() && living != next);
        assert_eq!(fs::metadata(&next).unwrap().mode() & 0o777, 0o710);
    }
}
