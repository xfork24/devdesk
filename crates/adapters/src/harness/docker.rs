//! Docker resource service. Agents receive an isolated work directory, never the daemon socket.
use super::*;
use crate::process::{Output, capture, capture_split};
use crate::{docker_lease, harness::egress};
use std::{sync::Mutex, time::Duration};
use uuid::Uuid;

pub const DAEMON_UNAVAILABLE: &str = "docker_daemon_unavailable";
pub const DAEMON_UNAVAILABLE_MESSAGE: &str =
    "无法连接 Docker。请确认 Docker Desktop 或 Docker 服务已启动。";

const OPERATION_LABEL: &str = "devdesk.operation";
static CREATE_LOCKS: [Mutex<()>; 256] = [const { Mutex::new(()) }; 256];

fn domain_abbreviation(domain: &str) -> String {
    let mut words = domain
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .peekable();
    let first = words.next().unwrap_or("core");
    if words.peek().is_none() {
        return first
            .chars()
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
    }
    std::iter::once(first)
        .chain(words)
        .filter_map(|word| word.chars().next())
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn short_uuid(id: Uuid) -> String {
    id.simple().to_string()[..8].to_owned()
}

pub(crate) fn container_name(domain: &str, project: &str, role: &str, operation: Uuid) -> String {
    let domain = domain_abbreviation(domain);
    let role = role
        .match_indices("role-")
        .find(|(offset, _)| *offset == 0 || matches!(role.as_bytes()[*offset - 1], b'.' | b'-'))
        .map_or(role, |(offset, marker)| &role[offset + marker.len()..]);
    let role = if role.is_empty() {
        "role".into()
    } else {
        role.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    let suffix = short_uuid(operation);
    format!("devdesk-{domain}-{project}-{role}-{suffix}")
}

fn has_standalone_secret_prefix(lower: &str, prefix: &str) -> bool {
    lower.match_indices(prefix).any(|(idx, _)| {
        let boundary_before = idx == 0
            || !lower[..idx]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        let rest = &lower[idx + prefix.len()..];
        let token_len = rest
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
            .count();
        boundary_before && token_len >= 12
    })
}

pub(crate) fn safe_docker_stderr(stderr: &[u8]) -> Option<String> {
    let raw = String::from_utf8_lossy(stderr);
    let line = raw.lines().map(str::trim).find(|s| !s.is_empty())?;
    let lower = line.to_ascii_lowercase();
    if lower.contains("_key=")
        || lower.contains("token=")
        || lower.contains("secret")
        || lower.contains("password=")
        || lower.contains("bearer ")
        || has_standalone_secret_prefix(&lower, "sk-")
        || lower.contains("/private/")
    {
        return None;
    }
    Some(line.chars().take(300).collect())
}

fn runtime_preflight_failure(code: i32, stderr: &[u8], required_bytes: u64) -> Error {
    let (error_code, base_message) = match code {
        73 => (
            "runtime_permission_denied",
            "容器运行用户无法写入运行时挂载目录",
        ),
        74 => ("runtime_not_executable", "运行时挂载目录不允许执行依赖程序"),
        75 => ("runtime_space_insufficient", "容器运行时挂载的可用空间不足"),
        125 if is_desktop_bind_lookup(stderr) => (
            "runtime_volume_unavailable",
            "Docker Desktop 的文件共享无法解析宿主机运行目录，容器尚未启动",
        ),
        _ => (
            "runtime_volume_unavailable",
            "运行时 volume 验证失败，请检查 Docker 共享目录、用户权限及磁盘空间",
        ),
    };
    let detail = safe_docker_stderr(stderr);
    let message = match &detail {
        Some(detail) => format!("{base_message}（exit {code}: {detail}）"),
        None => format!("{base_message}（exit {code}）"),
    };
    err(error_code, message)
        .technical_not_applied()
        .with_context(
            "DockerSandbox::runtime_preflight",
            json!({
                "exit_code": code,
                "required_bytes": required_bytes,
                "diagnostic": detail.unwrap_or_default(),
            }),
        )
}

fn is_desktop_bind_lookup(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr);
    stderr.contains("invalid mount config for type \"bind\"")
        && (stderr.contains("bind source path does not exist: /host_mnt/")
            || (stderr.contains("stat /host_mnt/") && stderr.contains(": operation not permitted")))
}

/// The Host path of a `--mount type=bind,source=…,target=…` argument.
#[cfg(any(target_os = "macos", test))]
fn bind_source(argument: &str) -> Option<&Path> {
    let rest = argument.strip_prefix("type=bind,source=")?;
    Some(Path::new(&rest[..rest.find(",target=")?]))
}

#[cfg(any(target_os = "macos", test))]
fn failed_desktop_bind<'a>(
    probe: &Output,
    sources: impl Iterator<Item = &'a Path>,
) -> Option<&'a Path> {
    // `docker run` reports the daemon's refusal as 125, `docker create` as 1.
    if !matches!(probe.code, 1 | 125) || !is_desktop_bind_lookup(&probe.stderr) {
        return None;
    }
    let stderr = String::from_utf8_lossy(&probe.stderr);
    sources.filter(|source| source.exists()).find(|source| {
        let mapped = format!("/host_mnt{}", source.display());
        stderr.lines().any(|line| {
            line.trim_end()
                .ends_with(&format!("bind source path does not exist: {mapped}"))
                || line
                    .trim_end()
                    .ends_with(&format!("stat {mapped}: operation not permitted"))
        })
    })
}

fn daemon_answered(output: &Output) -> bool {
    // Formatted info can print an empty server field even when the client exits
    // successfully. Every probe here requests a required field of the server.
    output.code == 0 && !matches!(output.stdout.trim_ascii(), b"" | b"<no value>" | b"<nil>")
}

pub(crate) fn daemon_info(format: &str, timeout: Duration) -> Result<Output> {
    let unavailable = |detail: Option<String>| match detail {
        Some(d) => err(
            DAEMON_UNAVAILABLE,
            format!("{DAEMON_UNAVAILABLE_MESSAGE}（{d}）"),
        ),
        None => err(DAEMON_UNAVAILABLE, DAEMON_UNAVAILABLE_MESSAGE),
    };
    let output = capture_split(
        "docker",
        &["info".into(), "--format".into(), format.into()],
        timeout,
    )
    .map_err(|error| {
        if error.code == "needs_reconciliation" {
            unavailable(Some(error.message))
        } else {
            error
        }
    })?;
    if !daemon_answered(&output) {
        return Err(unavailable(safe_docker_stderr(&output.stderr)));
    }
    Ok(output)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerPurpose {
    Harness,
    #[default]
    Tests,
}

fn runtime_environment() -> Vec<String> {
    // A separate executable bind mount underneath /tmp is visible to native
    // tool sandboxes, which deliberately hide /state and /run/devdesk.
    let root = WORKSPACE_RUNTIME_DIRECTORY;
    let mut values = vec![
        "DEVDESK_SOURCE_DIR=/work".into(),
        format!("DEVDESK_RUNTIME_DIR={root}"),
        format!("DEVDESK_RUNTIME_CACHE={root}/shared"),
    ];
    for (name, directory) in [
        ("XDG_CACHE_HOME", "cache/xdg"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("npm_config_cache", "cache/npm"),
        ("npm_config_prefix", "node"),
        ("NODE_PATH", "node/node_modules"),
        ("PLAYWRIGHT_BROWSERS_PATH", "shared/browsers"),
        ("PIP_CACHE_DIR", "cache/pip"),
        ("PIP_TARGET", "python/site-packages"),
        ("PYTHONPATH", "python/site-packages"),
        ("UV_CACHE_DIR", "cache/uv"),
        ("UV_PROJECT_ENVIRONMENT", "python/venv"),
        ("WORKON_HOME", "virtualenvs"),
        ("POETRY_CACHE_DIR", "poetry-cache"),
        ("POETRY_VIRTUALENVS_PATH", "virtualenvs"),
        ("CARGO_HOME", "cargo"),
        ("CARGO_TARGET_DIR", "cargo-target"),
        ("GOPATH", "go"),
        ("GOMODCACHE", "cache/go-mod"),
        ("GOCACHE", "cache/go-build"),
        ("GRADLE_USER_HOME", "gradle"),
        ("BUNDLE_PATH", "ruby/bundle"),
        ("NUGET_PACKAGES", "shared/nuget"),
        ("DOTNET_CLI_HOME", "dotnet"),
        ("HF_HOME", "models"),
        ("HF_HUB_CACHE", "cache/models/hub"),
        ("HF_ASSETS_CACHE", "cache/models/assets"),
        ("TORCH_HOME", "cache/torch"),
    ] {
        values.push(format!("{name}={root}/{directory}"));
    }
    values.push(format!("MAVEN_OPTS=-Dmaven.repo.local={root}/shared/maven"));
    values.push("PIPENV_VENV_IN_PROJECT=false".into());
    values.push(format!("TMPDIR={root}/tmp"));
    values
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Pauses before asking Docker again when it does not yet see a mount source.
const MOUNT_VISIBILITY_PAUSES_MS: [u64; 5] = [500, 1_000, 2_000, 4_000, 8_000];

/// Docker refused the create only because it does not see a bind source yet.
fn mount_not_yet_visible(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr)
        .to_ascii_lowercase()
        .contains("bind source path does not exist")
}

// Docker can echo env-file contents and host paths. Persist only recognized
// causes, never raw CLI output or the create arguments.
fn create_failure(code: i32, stderr: &[u8]) -> Error {
    let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let cause = if diagnostic.contains("bind source path does not exist") {
        "挂载源路径不存在"
    } else if diagnostic.contains("mounts denied")
        || diagnostic.contains("is not shared from the host")
    {
        "Docker 未获准共享挂载目录"
    } else if diagnostic.contains("invalid mount config")
        || diagnostic.contains("duplicate mount point")
    {
        "Docker 挂载配置无效"
    } else if diagnostic.contains("no such image") || diagnostic.contains("pull access denied") {
        "固定执行镜像不可用"
    } else if diagnostic.contains("no space left on device") {
        "Docker 存储空间不足"
    } else if diagnostic.contains("range of cpus") || diagnostic.contains("memory limit") {
        "Docker 资源配额不受支持"
    } else if diagnostic.contains("permission denied")
        || diagnostic.contains("operation not permitted")
    {
        "Docker 创建权限不足"
    } else if diagnostic.contains("container name") && diagnostic.contains("already in use") {
        "Docker 容器名称已被占用"
    } else if diagnostic.contains("cannot connect") || diagnostic.contains("connection refused") {
        "Docker daemon 连接失败"
    } else {
        "Docker 拒绝创建，未识别到可公开的错误原因"
    };
    let detail = safe_docker_stderr(stderr)
        .map(|d| format!("（{d}）"))
        .unwrap_or_default();
    err(
        "provider_failure",
        format!(
            "Docker create 失败 (exit {code}): {cause}{detail}；已核对容器不存在，worker 未启动，输入未发送"
        ),
    )
    .technical_not_applied()
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ContainerSpec {
    #[serde(default, skip_serializing_if = "is_false")]
    pub host_gateway: bool,
    #[serde(default)]
    pub permissions: Option<ExecutionPermissions>,
    #[serde(default)]
    pub purpose: ContainerPurpose,
    pub project_id: Id,
    pub session_id: Id,
    /// Stable operation identity is also the container idempotency key.
    pub operation_id: Id,
    pub image_id: String,
    pub workspace_dir: PathBuf,
    pub state: PathBuf,
    pub writable: bool,
    #[serde(default)]
    pub writable_subdirectories: Vec<String>,
    #[serde(default)]
    pub read_only_subdirectories: Vec<String>,
    pub network: bool,
    pub command: Vec<String>,
    #[serde(default)]
    pub nested_sandbox: bool,
    #[serde(default)]
    pub credential_env_file: Option<PathBuf>,
    #[serde(default)]
    pub profile_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_file: Option<PathBuf>,
    #[serde(default)]
    pub runner_file: Option<PathBuf>,
    #[serde(default)]
    pub profile_target: Option<String>,
    #[serde(default)]
    pub skill_directory: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_output_directory: Option<PathBuf>,
    #[serde(default)]
    pub sensitive_output: bool,
    /// The account Claude Code signs in with. The CLI refreshes it in place, so every
    /// session of one account shares the directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_directory: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_history: Option<devdesk_core::WorkspaceHistory>,
    /// The Host's domain SDK, mounted read-only for Agent containers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_sdk: Option<crate::harness::DomainSdkMount>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ContainerReceipt {
    pub name: String,
    pub id: String,
    #[serde(default)]
    operation_id: String,
    pub image: String,
    pub running: bool,
    pub status: String,
    pub exit_code: i64,
    pub specification_digest: String,
    #[serde(default)]
    pub started_at: Option<u64>,
    #[serde(default)]
    pub finished_at: Option<u64>,
}

fn container_timestamp(value: &Value) -> Result<Option<u64>> {
    let Some(raw) = value.as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = chrono::DateTime::parse_from_rfc3339(raw).map_err(storage)?;
    // Docker uses year 0001 for containers which have not started or finished.
    Ok(u64::try_from(parsed.timestamp_millis()).ok())
}

impl ContainerReceipt {
    pub fn runtime_millis(&self, now: u64) -> Result<u64> {
        let started = self
            .started_at
            .ok_or_else(|| err("needs_reconciliation", "容器缺少实际开始时间"))?;
        let end = if self.running {
            now
        } else {
            self.finished_at
                .ok_or_else(|| err("needs_reconciliation", "容器缺少实际结束时间"))?
        };
        end.checked_sub(started)
            .ok_or_else(|| err("needs_reconciliation", "容器执行时钟顺序无效"))
    }
}

pub struct DockerSandbox {
    root: PathBuf,
    user: String,
    cache_root: Option<PathBuf>,
    prepared_root: Option<(PathBuf, String)>,
    minimum_runtime_free_bytes: u64,
    dataset_root: Option<PathBuf>,
}

pub(crate) fn require_local_daemon() -> Result<()> {
    let endpoint = if let Ok(endpoint) = std::env::var("DOCKER_HOST") {
        endpoint
    } else {
        let output = capture(
            "docker",
            &[
                "context".into(),
                "inspect".into(),
                "--format".into(),
                "{{.Endpoints.docker.Host}}".into(),
            ],
            Duration::from_secs(5),
        )?;
        require(output.code == 0, "无法核对 Docker daemon 地址")?;
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    require(
        endpoint.starts_with("unix://"),
        "宿主路由要求本地 Docker Unix socket",
    )
}

impl DockerSandbox {
    /// Extract extension-declared helper tools from the frozen image into an isolated
    /// directory without replacing the image. The extractor receives only a fresh output mount.
    pub(crate) fn prepare_scratch_tools(
        image_id: &str,
        directory: &Path,
        script: &str,
        filenames: &[&str],
    ) -> Result<()> {
        require(
            image_id.len() == 71
                && image_id.strip_prefix("sha256:").is_some_and(|digest| {
                    digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }),
            "隔离草稿工具需要固定 Docker image ID",
        )?;
        let temporary = tempfile::tempdir_in(directory).map_err(storage)?;
        let mount = format!(
            "type=bind,source={},target=/out",
            temporary.path().display()
        );
        let operation = Uuid::new_v4();
        let mut args = vec![
            "--pull=never".into(),
            "--user=0:0".into(),
            "--cap-drop=ALL".into(),
            "--security-opt=no-new-privileges".into(),
            "--mount".into(),
            mount,
            "--entrypoint=/bin/sh".into(),
        ];
        let route = egress::Route::trusted("https://deb.debian.org", false)?;
        let network = egress::Network::set_up(operation, &[route])?;
        args.extend([
            "--network".into(),
            network.name.clone(),
            "--dns=127.0.0.1".into(),
        ]);
        for host in &network.hosts {
            args.extend(["--add-host".into(), host.clone()]);
        }
        args.extend([image_id.into(), "-euc".into(), script.into()]);
        let output = docker_lease::run("scratch-tools", &args, Duration::from_secs(90))?;
        if output.code != 0 {
            return Err(err(
                "rebase_runtime_unavailable",
                format!(
                    "隔离草稿运行工具准备失败（退出码 {}）。{}",
                    output.code,
                    safe_docker_stderr(&output.stderr).unwrap_or_default()
                ),
            ));
        }
        for name in filenames {
            let source = temporary.path().join(name);
            let target = directory.join(name);
            reject_symlink(&source)?;
            reject_symlink(&target)?;
            require(source.is_file(), "隔离草稿运行工具缺失")?;
            fs::rename(source, target).map_err(storage)?;
        }
        Ok(())
    }

    fn nested_apparmor(&self) -> Result<Option<String>> {
        let output = self.call(vec![
            "info".into(),
            "--format".into(),
            "{{json .SecurityOptions}}".into(),
        ])?;
        require(output.code == 0, "无法查询 Docker 安全策略")?;
        let options: Vec<String> = serde_json::from_slice(&output.stdout).map_err(storage)?;
        if !options
            .iter()
            .any(|option| option.starts_with("name=apparmor"))
        {
            #[cfg(target_os = "linux")]
            return Err(err(
                "permission_unsupported",
                "Linux 嵌套沙箱要求宿主 Docker 启用 AppArmor 策略隔离，不能无 AppArmor 降级运行",
            ));
            #[cfg(not(target_os = "linux"))]
            return Ok(None);
        }
        // Only the coordinator's fixed, administrator-installed policy is accepted.
        // A missing/drifted policy fails closed; never use an unconfined fallback.
        let path = Path::new("/etc/apparmor.d/devdesk-harness-v2");
        let expected = crate::permissions::LINUX_APPARMOR_POLICY.as_bytes();
        let message = "Ubuntu 嵌套沙箱需要已审阅的专用 AppArmor 策略，请在 Docker 宿主运行 sudo /path/to/devdesk-host sandbox-policy --install";
        let metadata =
            fs::symlink_metadata(path).map_err(|_| err("sandbox_policy_required", message))?;
        require(
            metadata.is_file() && !metadata.file_type().is_symlink(),
            message,
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            require(
                metadata.uid() == 0 && metadata.permissions().mode() & 0o022 == 0,
                message,
            )?;
        }
        require(
            fs::read(path).map_err(storage)? == expected,
            "专用 AppArmor 策略内容漂移；不能使用不同策略继续执行",
        )?;
        Ok(Some(format!("{:x}", Sha256::digest(expected))))
    }
    fn checked_file(
        &self,
        path: &Path,
        work: &Path,
        state: &Path,
        secret: bool,
    ) -> Result<PathBuf> {
        reject_symlink(path)?;
        let path = fs::canonicalize(path).map_err(storage)?;
        require(
            path.starts_with(&self.root)
                && path.is_file()
                && !path.starts_with(work)
                && !path.starts_with(state),
            "配置与凭据文件必须位于项目协调器目录内，且不能位于 Agent 可写目录",
        )?;
        require(
            !path.to_string_lossy().contains([',', '\n', '\r']),
            "配置文件路径无效",
        )?;
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::PermissionsExt;
            require(
                fs::metadata(&path).map_err(storage)?.permissions().mode() & 0o077 == 0,
                "凭据文件必须为私有权限",
            )?;
        }
        Ok(path)
    }
    fn nested_policy(&self) -> Result<PathBuf> {
        let policy =
            include_bytes!("../../../../permissions/backends/docker/seccomp/nested-v1.json");
        let digest = format!("{:x}", Sha256::digest(policy));
        let path = self.root.join(format!(".seccomp-{digest}.json"));
        reject_symlink(&path)?;
        if !path.exists() {
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(policy).map_err(storage)?;
                    file.sync_all().map_err(storage)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(storage(error)),
            }
        }
        require(
            fs::read(&path).map_err(storage)? == policy,
            "沙箱 syscall 配置发生漂移",
        )?;
        Ok(path)
    }
    /// Root is the coordinator-owned project execution directory, not a user-selected arbitrary mount.
    pub fn new(root: &Path) -> Result<Self> {
        #[cfg(unix)]
        let user = {
            use std::os::unix::fs::MetadataExt;
            let meta = fs::metadata(root).map_err(storage)?;
            if meta.uid() == 0 {
                "1000:1000".to_string()
            } else {
                format!("{}:{}", meta.uid(), meta.gid())
            }
        };
        #[cfg(not(unix))]
        let user = "1000:1000".to_string();
        Ok(Self {
            root: fs::canonicalize(root).map_err(storage)?,
            user,
            cache_root: None,
            prepared_root: match (
                std::env::var_os("DEVDESK_PREPARED_DEPENDENCY_CACHE"),
                std::env::var("DEVDESK_PREPARED_DEPENDENCY_CACHE_SHA256").ok(),
            ) {
                (None, None) => None,
                (Some(path), Some(digest)) => Some((path.into(), digest)),
                _ => return Err(err("invalid_params", "准备缓存需要路径和独立清单摘要")),
            },
            dataset_root: None,
            minimum_runtime_free_bytes: match std::env::var("DEVDESK_RUNTIME_MIN_FREE_BYTES") {
                Ok(value) => value
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n >= 4 * 1024 * 1024 * 1024)
                    .ok_or_else(|| {
                        err(
                            "invalid_params",
                            "运行时可用空间下限必须是至少 4 GiB 的字节数",
                        )
                    })?,
                Err(std::env::VarError::NotPresent) => 4 * 1024 * 1024 * 1024,
                Err(_) => return Err(err("invalid_params", "运行时可用空间下限无效")),
            },
        })
    }
    pub fn for_dataset(root: &Path, data: &Path) -> Result<Self> {
        let mut sandbox = Self::new(root)?;
        sandbox.dataset_root = Some(fs::canonicalize(data).map_err(storage)?);
        Ok(sandbox)
    }

    #[cfg(target_os = "macos")]
    fn refresh_desktop_bind(&self, source: &Path, deadline: std::time::Instant) -> bool {
        // Domain project stores can be siblings of the Host's core store.
        let dataset = self.dataset_root.as_deref().and_then(|data| {
            [Some(data), data.parent()]
                .into_iter()
                .flatten()
                .find(|candidate| self.root.starts_with(candidate) && source.starts_with(candidate))
        });
        let project = self.root.parent().filter(|path| source.starts_with(path));
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut visited = std::collections::BTreeSet::new();
        for parent in [
            source.parent(),
            project,
            dataset,
            dataset.and_then(Path::parent),
        ]
        .into_iter()
        .flatten()
        {
            let timeout = deadline.saturating_duration_since(std::time::Instant::now());
            if timeout.is_zero() {
                break;
            }
            let Ok(relative) = source.strip_prefix(parent) else {
                continue;
            };
            if relative.as_os_str().is_empty()
                || !parent.is_dir()
                || parent.components().count() < 4
                || home.as_deref() == Some(parent)
                || !visited.insert(parent)
                || parent.to_string_lossy().contains([',', '\n', '\r'])
            {
                continue;
            }
            // Walk the exact path from a reachable ancestor in the VM. The
            // probe uses our pinned infrastructure image and receives no
            // credentials. This mount never enters the workload container.
            let args = vec![
                "--pull=never".into(),
                "--network=none".into(),
                "--cap-drop=ALL".into(),
                "--security-opt=no-new-privileges".into(),
                "--read-only".into(),
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/refresh,readonly",
                    parent.display()
                ),
                "--entrypoint=/bin/sh".into(),
                crate::domain_packages::worker::IMAGE_REFERENCE.into(),
                "-c".into(),
                "test -e \"$1\"".into(),
                "devdesk-bind-refresh".into(),
                Path::new("/refresh")
                    .join(relative)
                    .to_string_lossy()
                    .into_owned(),
            ];
            if docker_lease::run("mount-refresh", &args, timeout.min(Duration::from_secs(5)))
                .is_ok_and(|output| output.code == 0)
            {
                return true;
            }
        }
        false
    }
    pub(crate) fn dataset_containers_absent(&self) -> Result<bool> {
        let result = capture_split(
            "docker",
            &[
                "ps".into(),
                "--all".into(),
                "--filter".into(),
                format!("label=devdesk.root={}", self.root.display()),
                "--quiet".into(),
            ],
            Duration::from_secs(30),
        );
        classify_dataset_container_list(result)
    }
    pub fn with_runtime_cache(mut self, directory: PathBuf) -> Self {
        self.cache_root = Some(directory);
        self
    }

    fn runtime_cache_directory(
        &self,
        project: &str,
        purpose: ContainerPurpose,
        image: &str,
        state: &Path,
        operation: Uuid,
    ) -> PathBuf {
        if purpose == ContainerPurpose::Tests {
            return state
                .join("dependency-cache")
                .join(operation.simple().to_string());
        }
        let root = self
            .cache_root
            .clone()
            .unwrap_or_else(|| self.root.join("isolated-dependency-cache"));
        let owner = devdesk_domain::configuration_hash(&(
            self.dataset_root.as_deref().unwrap_or(&self.root),
            project,
            purpose,
        ));
        root.join(owner).join(image.trim_start_matches("sha256:"))
    }
    fn check_runtime_space(path: &Path, minimum: u64) -> Result<()> {
        let available = fs2::available_space(path).map_err(|e| {
            err(
                "runtime_volume_unavailable",
                format!("无法读取运行时目录的磁盘空间：{e}"),
            )
            .technical_not_applied()
        })?;
        if available < minimum {
            return Err(err(
                "runtime_space_insufficient",
                format!("运行时目录可用空间不足：可用 {available} 字节，至少需要 {minimum} 字节"),
            )
            .technical_not_applied()
            .with_context(
                "DockerSandbox::check_runtime_space",
                json!({"directory":path,"available_bytes":available,"required_bytes":minimum}),
            ));
        }
        Ok(())
    }
    fn runtime_directory(&self, path: &Path) -> Result<()> {
        reject_symlink(path)?;
        fs::create_dir_all(path).map_err(|e| {
            err(
                "runtime_permission_denied",
                format!("无法创建运行时目录 {}：{e}", path.display()),
            )
            .technical_not_applied()
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if self.user == "1000:1000" && fs::metadata(path).map_err(storage)?.uid() == 0 {
                std::os::unix::fs::chown(path, Some(1000), Some(1000)).map_err(storage)?;
            }
        }
        Ok(())
    }
    fn call(&self, args: Vec<String>) -> Result<Output> {
        capture("docker", &args, Duration::from_secs(30))
    }
    fn operation(operation: &str) -> Result<Uuid> {
        Uuid::parse_str(operation).map_err(|_| err("invalid_params", "容器操作 ID 必须是 UUID"))
    }
    fn checked_path(&self, path: &Path) -> Result<PathBuf> {
        let path = fs::canonicalize(path).map_err(storage)?;
        require(
            path.starts_with(&self.root) && path != self.root && path.is_dir(),
            "容器目录必须位于项目执行根目录内",
        )?;
        require(
            !path.to_string_lossy().contains([',', '\n', '\r']),
            "容器挂载路径包含不支持的字符",
        )?;
        Ok(path)
    }
    pub fn inspect(&self, operation_id: &str) -> Result<Option<ContainerReceipt>> {
        let _span = performance::Span::new("docker.inspect");
        let operation = Self::operation(operation_id)?;
        let identity = operation.to_string();
        let legacy_name = format!("devdesk-{}", operation.simple());
        let output = self.call(vec![
            "container".into(),
            "ls".into(),
            "--all".into(),
            "--no-trunc".into(),
            "--filter".into(),
            "label=devdesk.root".into(),
            "--format".into(),
            format!("{{{{.ID}}}}\t{{{{.Names}}}}\t{{{{.Label \"{OPERATION_LABEL}\"}}}}"),
        ])?;
        if output.code != 0 {
            // An unreachable daemon does not prove that a container is gone.
            daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
        }
        require(output.code == 0, "无法核对 Docker 容器列表")?;
        let listing = std::str::from_utf8(&output.stdout).map_err(storage)?;
        let mut found = None;
        for line in listing.lines() {
            let mut columns = line.split('\t');
            let (Some(id), Some(name), Some(label)) =
                (columns.next(), columns.next(), columns.next())
            else {
                return Err(err("needs_reconciliation", "无法解析 Docker 容器列表"));
            };
            if (label == identity || (label.is_empty() && name == legacy_name))
                && found.replace(id).is_some()
            {
                return Err(err("needs_reconciliation", "同一操作存在多个 Docker 容器"));
            }
        }
        let Some(id) = found else {
            return Ok(None);
        };
        let output = self.call(vec!["container".into(), "inspect".into(), id.into()])?;
        if output.code != 0 {
            daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
            return Err(err("needs_reconciliation", "容器存在但无法核对"));
        }
        let value: Value = serde_json::from_slice(&output.stdout).map_err(storage)?;
        let row = &value[0];
        let name = row["Name"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches('/');
        let labels = &row["Config"]["Labels"];
        require(
            row["Id"] == id
                && labels["devdesk.root"] == self.root.to_string_lossy().as_ref()
                && (labels[OPERATION_LABEL] == identity
                    || (labels[OPERATION_LABEL].is_null() && name == legacy_name)),
            "容器归属与当前执行操作不符",
        )?;
        let digest = labels["devdesk.spec"]
            .as_str()
            .ok_or_else(|| err("blocked", "容器缺少规格摘要"))?;
        Ok(Some(ContainerReceipt {
            name: name.into(),
            id: id.into(),
            operation_id: identity,
            image: row["Image"].as_str().unwrap_or_default().into(),
            running: row["State"]["Running"].as_bool().unwrap_or(false),
            status: row["State"]["Status"].as_str().unwrap_or("unknown").into(),
            exit_code: row["State"]["ExitCode"].as_i64().unwrap_or(-1),
            specification_digest: digest.into(),
            started_at: container_timestamp(&row["State"]["StartedAt"])?,
            finished_at: container_timestamp(&row["State"]["FinishedAt"])?,
        }))
    }
    pub fn create(&self, spec: &ContainerSpec) -> Result<ContainerReceipt> {
        let role = match spec.purpose {
            ContainerPurpose::Harness => "role",
            ContainerPurpose::Tests => "test",
        };
        self.create_for(
            spec,
            self.dataset_root.as_deref(),
            Some(&spec.project_id),
            role,
            &[],
        )
    }

    pub(crate) fn create_for(
        &self,
        spec: &ContainerSpec,
        dataset: Option<&Path>,
        project: Option<&str>,
        role: &str,
        routes: &[egress::Route],
    ) -> Result<ContainerReceipt> {
        let _span = performance::Span::new("docker.create");
        let operation = Self::operation(&spec.operation_id)?;
        if let Some(p) = &spec.permissions {
            require(
                spec.purpose == ContainerPurpose::Harness
                    || (p.sandbox.policy.network == NetworkPermission::Disabled
                        && p.isolation.credential_boundary == "credential-free"),
                "测试容器 Permission 必须无网络和模型凭据",
            )?;
            require(
                p.isolation.nested_sandbox == spec.nested_sandbox,
                "冻结沙箱策略与容器规格不一致",
            )?;
            require(
                spec.network == (p.sandbox.policy.network != NetworkPermission::Disabled),
                "冻结网络与容器规格不一致",
            )?;
            require(
                !(spec.writable
                    && (p.sandbox.policy.filesystem == FilesystemPermission::ReadOnly
                        || p.harness.policy.filesystem == FilesystemPermission::ReadOnly)),
                "只读 Permission 不能创建可写工作区目录",
            )?;
        }
        for id in [&spec.project_id, &spec.session_id] {
            require(uuid::Uuid::parse_str(id).is_ok(), "无效容器归属 ID")?;
        }
        require(
            routes.is_empty()
                || spec.network && spec.purpose == ContainerPurpose::Harness && !spec.host_gateway,
            "受控出站只用于受管 Harness，且不能挂入默认网关",
        )?;
        let work = self.checked_path(&spec.workspace_dir)?;
        let state = self.checked_path(&spec.state)?;
        if spec.purpose == ContainerPurpose::Tests {
            require(
                !spec.network
                    && spec.credential_env_file.is_none()
                    && spec.runner_file.is_none()
                    && !spec.nested_sandbox,
                "测试容器不得带模型凭据、网络或 Harness namespace 策略",
            )?;
        }
        let credential = spec
            .credential_env_file
            .as_ref()
            .map(|p| self.checked_file(p, &work, &state, true))
            .transpose()?;
        let runner = spec
            .runner_file
            .as_ref()
            .map(|p| self.checked_file(p, &work, &state, false))
            .transpose()?;
        if let Some(path) = &runner {
            require(
                spec.purpose == ContainerPurpose::Harness
                    && spec.nested_sandbox
                    && fs::read(path).map_err(storage)? == permissions::DSH_RUNNER,
                "执行包装器不符合固定沙箱策略",
            )?;
        }
        let profile = spec
            .profile_file
            .as_ref()
            .map(|p| self.checked_file(p, &work, &state, false))
            .transpose()?;
        let bridge = spec
            .bridge_file
            .as_ref()
            .map(|path| self.checked_file(path, &work, &state, false))
            .transpose()?;
        if bridge.is_some() {
            require(
                spec.purpose == ContainerPurpose::Harness
                    && spec
                        .permissions
                        .as_ref()
                        .is_some_and(|p| p.enforcement.harness_backend == "pi-extension-v1"),
                "动态工具配置仅可挂载到固定的 Pi Harness",
            )?;
        }
        require(
            !work.starts_with(&state) && !state.starts_with(&work),
            "工作目录与会话状态目录必须隔离",
        )?;
        require(
            spec.image_id.starts_with("sha256:")
                && spec.image_id.len() == 71
                && spec.image_id[7..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "必须使用固定 Docker image ID",
        )?;
        require(
            !spec.command.is_empty() && spec.command.len() <= 128,
            "容器需要明确命令",
        )?;
        let mut canonical = spec.clone();
        canonical.workspace_dir = work.clone();
        canonical.state = state.clone();
        canonical.credential_env_file = credential.clone();
        canonical.profile_file = profile.clone();
        canonical.bridge_file = bridge.clone();
        canonical.runner_file = runner.clone();
        let apparmor = if spec.nested_sandbox {
            self.nested_apparmor()?
        } else {
            None
        };
        let mut identity = json!({"spec":canonical,"profile_digest":profile.as_ref().map(|p|fs::read(p).map(|data|format!("{:x}",Sha256::digest(data)))).transpose().map_err(storage)?,"nested_policy":if spec.nested_sandbox {Some(format!("{:x}",Sha256::digest(include_bytes!("../../../../permissions/backends/docker/seccomp/nested-v1.json"))))} else {None}});
        if let Some(path) = &bridge {
            identity["bridge_digest"] = json!(format!(
                "{:x}",
                Sha256::digest(fs::read(path).map_err(storage)?)
            ));
        }
        if let Some(digest) = &apparmor {
            identity["apparmor_policy"] = json!({"name":"devdesk-harness-v2","sha256":digest});
        }
        let environment = runtime_environment();
        identity["runtime_environment"] = json!(environment);
        let test_modules = if spec.purpose == ContainerPurpose::Tests {
            crate::harness::toolchain::test_modules(&work)?
        } else {
            Vec::new()
        };
        if !test_modules.is_empty() {
            identity["sdk_test_modules"] = json!(test_modules);
        }
        let runtime_cache = self.runtime_cache_directory(
            &spec.project_id,
            spec.purpose,
            &spec.image_id,
            &state,
            operation,
        );
        let prepared = self
            .prepared_root
            .as_ref()
            .map(|(path, digest)| {
                crate::storage_maintenance::prepared_dependencies(
                    path,
                    self.dataset_root.as_deref().unwrap_or(&self.root),
                    digest,
                )
            })
            .transpose()?;
        if let Some(path) = &prepared {
            identity["prepared_cache"] = json!(path);
        }
        identity["minimum_runtime_free_bytes"] = json!(self.minimum_runtime_free_bytes);
        identity["runtime_cache"] = json!(runtime_cache);
        if !routes.is_empty() {
            identity["egress"] = json!(routes);
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&identity).map_err(storage)?)
        );
        // A retry must reuse the same operation even if its display metadata differs.
        let _creation = CREATE_LOCKS[usize::from(operation.as_bytes()[0])]
            .lock()
            .map_err(storage)?;
        if let Some(receipt) = self.inspect(&spec.operation_id)? {
            require(
                receipt.specification_digest == digest,
                "操作 ID 被不同容器规格复用",
            )?;
            return Ok(receipt);
        }
        let domain = dataset.zip(project).and_then(|(root, id)| {
            crate::domain_packages::project_domain_id(root, id)
                .ok()
                .flatten()
        });
        let project = match project {
            Some(GLOBAL_DISCUSSION_NAMESPACE) | None => "global".into(),
            Some(id) => short_uuid(Self::operation(id)?),
        };
        let name = container_name(
            domain.as_deref().unwrap_or("core"),
            &project,
            role,
            operation,
        );
        let policy_files = if let Some(p) = &spec.permissions {
            let body = serde_json::to_vec(p).map_err(storage)?;
            let digest = format!("{:x}", Sha256::digest(&body));
            let policy = self.root.join(format!(".permission-{digest}.json"));
            reject_symlink(&policy)?;
            if !policy.exists() {
                fs::write(&policy, &body).map_err(storage)?;
            }
            require(
                fs::read(&policy).map_err(storage)? == body,
                "冻结权限文件发生漂移",
            )?;
            let (tool, suffix, target) = if p.enforcement.harness_backend == "pi-extension-v1" {
                (
                    permissions::PI_TOOL_POLICY,
                    "js",
                    "/run/devdesk/tool-policy.js",
                )
            } else if p.enforcement.harness_backend == "zcode-hooks-v1" {
                (
                    permissions::ZCODE_POLICY,
                    "mjs",
                    "/run/devdesk/tool-policy.mjs",
                )
            } else if matches!(
                p.enforcement.harness_backend.as_str(),
                "opencode-plugin-v1" | "mcode-hooks-v1" | "claude-code-hooks-v1"
            ) {
                (
                    permissions::ACP_TOOL_POLICY,
                    "mjs",
                    "/run/devdesk/tool-policy.mjs",
                )
            } else {
                (
                    permissions::DSH_TOOL_POLICY,
                    "mjs",
                    "/run/devdesk/tool-policy.mjs",
                )
            };
            let tool_path = self
                .root
                .join(format!(".tool-policy-{:x}.{suffix}", Sha256::digest(tool)));
            reject_symlink(&tool_path)?;
            if !tool_path.exists() {
                fs::write(&tool_path, tool).map_err(storage)?;
            }
            require(
                fs::read(&tool_path).map_err(storage)? == tool,
                "工具后端发生漂移",
            )?;
            Some((policy, tool_path, target))
        } else {
            None
        };
        if spec.host_gateway {
            require(
                spec.purpose == ContainerPurpose::Harness && spec.network,
                "宿主模型地址映射仅用于联网 Harness worker",
            )?;
            require_local_daemon()?;
        }
        let mut args: Vec<String> = vec![
            "create",
            "--interactive",
            "--name",
            &name,
            "--read-only",
            "--user",
            &self.user,
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=256",
            "--memory=1g",
            "--cpus=2",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,size=128m",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        if let Some(p) = &spec.permissions {
            require(
                p.limits.memory_mb > 0
                    && p.limits.cpus > 0
                    && p.limits.pids > 0
                    && p.limits.tmp_mb > 0,
                "资源配额必须大于零",
            )?;
            for arg in &mut args {
                if arg.starts_with("--memory=") {
                    *arg = format!("--memory={}m", p.limits.memory_mb);
                } else if arg.starts_with("--cpus=") {
                    *arg = format!("--cpus={}", p.limits.cpus);
                } else if arg.starts_with("--pids-limit=") {
                    *arg = format!("--pids-limit={}", p.limits.pids);
                } else if arg.starts_with("/tmp:rw,") {
                    *arg = arg.replace("size=128m", &format!("size={}m", p.limits.tmp_mb));
                }
            }
            if !p.isolation.read_only_root
                && p.sandbox.policy.filesystem != FilesystemPermission::ReadOnly
            {
                args.retain(|a| a != "--read-only");
            }
            if p.isolation.executable_tmp {
                for a in &mut args {
                    if a.starts_with("/tmp:rw,noexec,") {
                        *a = a.replace("noexec", "exec");
                    }
                }
            }
        }
        if let Some((policy, tool, target)) = policy_files {
            for (path, target) in [(policy, "/run/devdesk/permission"), (tool, target)] {
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target={target},readonly",
                        path.display()
                    ),
                ]);
            }
        }
        if let Some(path) = bridge {
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/run/devdesk/dynamic-tools.json,readonly",
                    path.display()
                ),
            ]);
        }
        if spec.nested_sandbox {
            args.extend([
                "--security-opt".into(),
                format!("seccomp={}", self.nested_policy()?.display()),
            ]);
            if apparmor.is_some() {
                args.extend([
                    "--security-opt".into(),
                    "apparmor=devdesk-harness-v2".into(),
                ]);
            }
        }
        #[cfg(target_os = "linux")]
        if spec.host_gateway {
            args.extend([
                "--add-host".into(),
                "host.docker.internal:host-gateway".into(),
            ]);
        }
        if let Some(file) = credential {
            args.extend(["--env-file".into(), file.to_string_lossy().into_owned()]);
        }
        let profile_target = spec
            .profile_target
            .as_deref()
            .unwrap_or("/run/devdesk/profile");
        require(
            ["/run/devdesk/profile", "/run/devdesk/test-reporter.mjs"].contains(&profile_target)
                || (profile_target == "/state/mcode/hooks.json"
                    && spec
                        .permissions
                        .as_ref()
                        .is_some_and(|p| p.enforcement.harness_backend == "mcode-hooks-v1")),
            "配置挂载目标无效",
        )?;
        if let Some(file) = runner {
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/run/devdesk/runner,readonly",
                    file.display()
                ),
            ]);
        }
        if let Some(file) = profile {
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target={profile_target},readonly",
                    file.display()
                ),
            ]);
        }
        if spec.purpose == ContainerPurpose::Harness {
            let home = state.join("home");
            reject_symlink(&home)?;
            fs::create_dir_all(home).map_err(storage)?;
            args.extend(["--env".into(), "HOME=/state/home".into()]);
        } else {
            args.extend(["--env".into(), "HOME=/tmp".into()]);
        }
        let runtime = state.join("runtime");
        self.runtime_directory(&runtime)?;
        let temporary = runtime.join("tmp");
        self.runtime_directory(&temporary)?;
        require(runtime_cache.is_absolute(), "运行时缓存必须使用绝对路径")?;
        for directory in runtime_cache.ancestors() {
            // Canonical roots may include a platform-managed path alias (e.g. /tmp).
            if directory == self.dataset_root.as_deref().unwrap_or(&self.root) || directory == state
            {
                break;
            }
            reject_symlink(directory)?;
        }
        self.runtime_directory(&runtime_cache)?;
        let cache = fs::canonicalize(&runtime_cache).map_err(storage)?;
        let marker = cache.join(".last-used");
        reject_symlink(&marker)?;
        fs::write(marker, b"").map_err(storage)?;
        require(
            !cache.starts_with(&work)
                && !work.starts_with(&cache)
                && (spec.purpose == ContainerPurpose::Tests || !cache.starts_with(&state)),
            "可写缓存不能覆盖工作区或 Harness 私有状态",
        )?;
        let downloads = cache.join("downloads");
        let installed = cache.join("installed");
        let cargo = runtime.join("cargo");
        self.runtime_directory(&cargo)?;
        // Cache mounts are siblings under an unmounted owner directory. A
        // previous worker cannot replace a host bind ancestor from inside downloads.
        let cargo_registry = cache.join("cargo-registry");
        let cargo_git = cache.join("cargo-git");
        for directory in [
            &downloads,
            &installed,
            &runtime.join("cache"),
            &runtime.join("shared"),
            &cargo_registry,
            &cargo_git,
            &cargo.join("registry"),
            &cargo.join("git"),
        ] {
            self.runtime_directory(directory)?;
        }
        let runtime_mounts = [
            (&runtime, WORKSPACE_RUNTIME_DIRECTORY.to_owned()),
            (&downloads, format!("{WORKSPACE_RUNTIME_DIRECTORY}/cache")),
            (&installed, format!("{WORKSPACE_RUNTIME_DIRECTORY}/shared")),
            (
                &cargo_registry,
                format!("{WORKSPACE_RUNTIME_DIRECTORY}/cargo/registry"),
            ),
            (
                &cargo_git,
                format!("{WORKSPACE_RUNTIME_DIRECTORY}/cargo/git"),
            ),
        ];
        let mut probe_args = vec![
            "--pull=never".into(),
            "--network=none".into(),
            "--cap-drop=ALL".into(),
            "--security-opt=no-new-privileges".into(),
            "--read-only".into(),
            "--user".into(),
            self.user.clone(),
        ];
        for (source, target) in &runtime_mounts {
            Self::check_runtime_space(source, self.minimum_runtime_free_bytes)?;
            let mount = format!("type=bind,source={},target={target}", source.display());
            probe_args.extend(["--mount".into(), mount.clone()]);
            args.extend(["--mount".into(), mount]);
        }
        if let Some(source) = &prepared {
            let target = format!("{WORKSPACE_RUNTIME_DIRECTORY}/prepared");
            let mount = format!(
                "type=bind,source={},target={target},readonly",
                source.display()
            );
            self.runtime_directory(&runtime.join("prepared"))?;
            probe_args.extend(["--mount".into(), mount.clone()]);
            args.extend([
                "--mount".into(),
                mount,
                "--env".into(),
                format!("DEVDESK_PREPARED_CACHE_DIR={target}"),
            ]);
            // The locked wheels of `prepare-cargo-cache.py --wheels`, an addition to the index
            // of a sandbox with a network and the only source of one without.
            if source.join("pip").is_dir() {
                args.extend(["--env".into(), format!("PIP_FIND_LINKS={target}/pip")]);
                if !spec.network {
                    args.extend(["--env".into(), "PIP_NO_INDEX=1".into()]);
                }
            }
        }

        // Test the real Docker mount and actual UID before starting any agent,
        // test, or provider. Host stat/permission bits alone are insufficient
        // for Docker Desktop shares, rootless daemons and mount quotas.
        const PROBE: &str = r#"set -eu
required="$1"; nonce="$2"; shift 2
for directory do
  df -Pk "$directory" | { read -r header; read -r filesystem blocks used available rest; test "$available" -ge "$required"; } || { printf 'insufficient_space:%s\n' "$directory" >&2; exit 75; }
  probe="$directory/.devdesk-preflight-$nonce"
  (umask 077; mkdir "$probe") || { printf 'not_writable:%s\n' "$directory" >&2; exit 73; }
  trap 'rm -f "$probe/execute"; rmdir "$probe"' EXIT HUP INT TERM
  printf '#!/bin/sh\nexit 0\n' > "$probe/execute"
  chmod 700 "$probe/execute"
  "$probe/execute" || { printf 'not_executable:%s\n' "$directory" >&2; exit 74; }
  rm "$probe/execute"; rmdir "$probe"; trap - EXIT HUP INT TERM
done"#;
        probe_args.extend([
            "--entrypoint=/bin/sh".into(),
            spec.image_id.clone(),
            "-c".into(),
            PROBE.into(),
            "devdesk-runtime-preflight".into(),
            self.minimum_runtime_free_bytes.div_ceil(1024).to_string(),
            uuid::Uuid::new_v4().to_string(),
        ]);
        probe_args.extend(runtime_mounts.iter().map(|(_, target)| target.clone()));
        // Runtime downloads belong outside the source workspace directory and evidence.
        for value in environment {
            args.extend(["--env".into(), value]);
        }
        if spec.purpose == ContainerPurpose::Tests {
            for name in [
                "OPENAI_API_KEY",
                "DEEPSEEK_API_KEY",
                "ZAI_CODING_CN_API_KEY",
                "MINIMAX_CN_API_KEY",
                "ZAI_API_KEY",
                "MINIMAX_API_KEY",
                "OLLAMA_API_KEY",
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
            ]
            .into_iter()
            .chain(devdesk_core::registered_scrubbed_env_vars())
            {
                args.extend(["--env".into(), format!("{name}=")]);
            }
        }
        let mut network_index = None;
        args.extend([
            "--label".into(),
            format!("devdesk.root={}", self.root.display()),
            "--label=devdesk.managed-by=devdesk".into(),
            format!("--label=devdesk.run={operation}"),
            match spec.purpose {
                ContainerPurpose::Harness => "--label=devdesk.purpose=harness".into(),
                ContainerPurpose::Tests => "--label=devdesk.purpose=tests".into(),
            },
            "--label".into(),
            format!("devdesk.spec={digest}"),
            "--label".into(),
            format!("{OPERATION_LABEL}={operation}"),
            "--label".into(),
            format!("devdesk.project={}", spec.project_id),
            "--label".into(),
            format!("devdesk.session={}", spec.session_id),
            "--mount".into(),
            format!(
                "type=bind,source={},target=/work{}",
                work.display(),
                if spec.writable { "" } else { ",readonly" }
            ),
            "--mount".into(),
            format!("type=bind,source={},target=/state", state.display()),
            "--workdir=/work".into(),
        ]);
        if routes.is_empty() {
            let bridge = spec.network
                && !spec
                    .permissions
                    .as_ref()
                    .is_some_and(|p| p.isolation.credential_boundary == "confined-tools");
            args.extend([
                "--network".into(),
                if bridge { "bridge" } else { "none" }.into(),
            ]);
        } else {
            // Docker's embedded DNS must not relay arbitrary worker queries.
            args.extend(["--dns=127.0.0.1".into(), "--network".into(), String::new()]);
            network_index = Some(args.len() - 1);
        }
        require(
            !spec.writable || spec.writable_subdirectories.is_empty(),
            "完整写权限不应叠加子目录授权",
        )?;
        for relative in &spec.writable_subdirectories {
            require(
                spec.purpose == ContainerPurpose::Harness
                    && !relative.starts_with(['/', '-'])
                    && !relative.contains(['\\', '\n', '\r', '\0', ','])
                    && relative
                        .split('/')
                        .all(|v| !v.is_empty() && v != "." && v != ".."),
                "局部写路径不合法",
            )?;
            let source = work.join(relative);
            reject_symlink(&source)?;
            let source = fs::canonicalize(&source).map_err(storage)?;
            require(
                source.starts_with(&work) && source.is_dir(),
                "局部写路径不在所属工作区目录内",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/work/{relative}",
                    source.display()
                ),
            ]);
        }
        for relative in &spec.read_only_subdirectories {
            if relative == "." {
                require(
                    !spec.writable && spec.writable_subdirectories.is_empty(),
                    "根目录只读与写入授权冲突",
                )?;
                continue;
            }
            require(
                spec.purpose == ContainerPurpose::Harness
                    && !relative.starts_with(['/', '-'])
                    && !relative.contains(['\\', '\n', '\r', '\0', ','])
                    && relative
                        .split('/')
                        .all(|p| !p.is_empty() && p != "." && p != ".."),
                "只读覆盖路径不合法",
            )?;
            let path = work.join(relative);
            reject_symlink(&path)?;
            let path = fs::canonicalize(&path).map_err(storage)?;
            require(
                path.starts_with(&work) && path.is_dir(),
                "只读目录不在所属工作区目录",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/work/{relative},readonly",
                    path.display()
                ),
            ]);
        }
        if spec.sensitive_output {
            args.extend(["--log-driver".into(), "none".into()]);
        }
        if let Some(path) = &spec.command_output_directory {
            reject_symlink(path)?;
            let path = fs::canonicalize(path).map_err(storage)?;
            require(
                path.starts_with(&self.root) && path.is_dir(),
                "命令输出必须属于当前执行根",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/run/devdesk/command-output,readonly",
                    path.display()
                ),
            ]);
        }
        if !test_modules.is_empty() {
            for module in test_modules {
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target={},readonly",
                        module.source.display(),
                        module.target
                    ),
                ]);
            }
            args.extend([
                "--env".into(),
                format!(
                    "DEVDESK_SDK_TESTING=file://{}/testing.mjs",
                    crate::harness::toolchain::TEST_SDK
                ),
            ]);
        }
        if let Some(sdk) = &spec.domain_sdk {
            require(
                spec.purpose == ContainerPurpose::Harness,
                "领域 SDK 只挂载到 Agent 容器",
            )?;
            for (source, target) in &sdk.mounts {
                let source = fs::canonicalize(source).map_err(storage)?;
                require(
                    source.is_dir()
                        && target.starts_with(crate::harness::toolchain::TOOLCHAIN_ROOT),
                    "领域 SDK 挂载无效",
                )?;
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target={target},readonly",
                        source.display()
                    ),
                ]);
            }
            reject_symlink(&sdk.launcher)?;
            let launcher = fs::canonicalize(&sdk.launcher).map_err(storage)?;
            require(
                launcher.starts_with(&self.root) && launcher.is_file(),
                "领域 SDK 启动脚本必须属于当前执行根",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target={},readonly",
                    launcher.display(),
                    crate::harness::toolchain::LAUNCHER
                ),
                "--env".into(),
                format!("DEVDESK_SDK={}", sdk.sdk_target),
                // Direct node --test invocations should resolve the same
                // read-only entry as devdesk-domain ci in offline Harnesses.
                "--env".into(),
                format!("DEVDESK_SDK_TESTING=file://{}/testing.mjs", sdk.sdk_target),
                "--env".into(),
                "DEVDESK_PYTHON=python3".into(),
            ]);
        }
        if let Some(path) = &spec.skill_directory {
            reject_symlink(path)?;
            let path = fs::canonicalize(path).map_err(storage)?;
            require(
                path.starts_with(&self.root)
                    && path.is_dir()
                    && path.file_name().is_some_and(|n| n == "selected-skills"),
                "Skill 材料必须属于当前执行根",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target=/skills,readonly",
                    path.display()
                ),
            ]);
            if spec
                .permissions
                .as_ref()
                .is_some_and(|p| p.enforcement.harness_backend == "mcode-hooks-v1")
            {
                // MiniMax Code's native Read tool permits its managed skill directory.
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target={},readonly",
                        path.display(),
                        permissions::MCODE_SKILL_ROOT
                    ),
                ]);
            }
        }
        if let Some(path) = &spec.credential_directory {
            let backend = spec
                .permissions
                .as_ref()
                .map(|p| p.enforcement.harness_backend.as_str());
            let accounts = self
                .dataset_root
                .as_deref()
                .unwrap_or(&self.root)
                .join(crate::claude_auth::ACCOUNTS);
            reject_symlink(path)?;
            let path = fs::canonicalize(path).map_err(storage)?;
            require(
                spec.purpose == ContainerPurpose::Harness
                    && backend == Some("claude-code-hooks-v1")
                    && path.is_dir()
                    && path.parent()
                        == Some(fs::canonicalize(accounts).map_err(storage)?.as_path()),
                "登录凭据目录仅可挂载到固定的 Claude Code Harness",
            )?;
            args.extend([
                "--mount".into(),
                format!(
                    "type=bind,source={},target={}",
                    path.display(),
                    crate::claude_auth::MOUNT
                ),
            ]);
        }
        // Extension-protected and repository-local runtime config never enter the managed agent view.
        // Existing targets also let the inner sandbox mount its protected paths under a read-only work root.
        let default_protected =
            devdesk_core::protected_workspace_paths(&[".codex", ".agents"], None);
        let allowed_protected = crate::harness::workspace::allowed_protected_paths();
        let protected = spec
            .permissions
            .as_ref()
            .map(|p| p.isolation.protected_metadata.clone())
            .unwrap_or(default_protected);
        for leaf in protected.iter().map(String::as_str) {
            require(
                allowed_protected.iter().any(|allowed| allowed == leaf),
                "受保护元数据路径不合法",
            )?;
            let target = work.join(leaf);
            reject_symlink(&target)?;
            if target.exists() {
                let hidden = state.join(format!("hidden-{}", leaf.trim_start_matches('.')));
                reject_symlink(&hidden)?;
                if target.is_dir() {
                    fs::create_dir_all(&hidden).map_err(storage)?;
                } else {
                    let history = spec.workspace_history.as_ref().filter(|h| h.leaf == leaf);
                    if let Some(history) = history {
                        reject_symlink(&history.directory)?;
                        let directory = fs::canonicalize(&history.directory).map_err(storage)?;
                        require(
                            directory.starts_with(&self.root) && directory.is_dir(),
                            "工作区历史必须属于当前执行根",
                        )?;
                        args.extend([
                            "--mount".into(),
                            format!(
                                "type=bind,source={},target={},readonly",
                                directory.display(),
                                devdesk_core::WORKSPACE_HISTORY_MOUNT
                            ),
                        ]);
                    }
                    fs::write(
                        &hidden,
                        match history {
                            Some(history) => history.pointer.as_str(),
                            None if matches!(leaf, ".mcp.json" | "zcode.json") => "{}",
                            None => "",
                        },
                    )
                    .map_err(storage)?;
                }
                args.extend([
                    "--mount".into(),
                    format!(
                        "type=bind,source={},target=/work/{leaf},readonly",
                        hidden.display()
                    ),
                ]);
            }
        }
        args.extend([
            "--entrypoint".into(),
            spec.command[0].clone(),
            spec.image_id.clone(),
        ]);
        args.extend(spec.command[1..].iter().cloned());
        let preflight = || {
            docker_lease::run("mount-preflight", &probe_args, Duration::from_secs(60))
                .map_err(|e| e.technical_not_applied())
        };
        let mut probe = preflight()?;
        #[cfg(target_os = "macos")]
        if probe.code == 125
            && is_desktop_bind_lookup(&probe.stderr)
            && require_local_daemon().is_ok()
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            let mut refreshed = std::collections::BTreeSet::new();
            while let Some(source) = failed_desktop_bind(
                &probe,
                runtime_mounts.iter().map(|(path, _)| path.as_path()),
            ) {
                if !refreshed.insert(source) || !self.refresh_desktop_bind(source, deadline) {
                    break;
                }
                probe = preflight()?;
            }
        }
        // Keep the short retry for normal daemon visibility delays.
        for delay_ms in [250u64, 750u64] {
            let transient_bind_miss = probe.code == 125
                && String::from_utf8_lossy(&probe.stderr)
                    .to_ascii_lowercase()
                    .contains("bind source path does not exist")
                && runtime_mounts.iter().all(|(source, _)| source.is_dir());
            if !transient_bind_miss {
                break;
            }
            std::thread::sleep(Duration::from_millis(delay_ms));
            probe = preflight()?;
        }
        if probe.code != 0 {
            return Err(runtime_preflight_failure(
                probe.code,
                &probe.stderr,
                self.minimum_runtime_free_bytes,
            ));
        }
        let network = if let Some(index) = network_index {
            let network = egress::Network::set_up(operation, routes)?;
            args[index].clone_from(&network.name);
            for host in &network.hosts {
                args.insert(1, format!("--add-host={host}"));
            }
            Some(network)
        } else {
            None
        };
        // Docker Desktop can briefly not see a directory the Host has just
        // created (its file sharing catches up within seconds). A refused create
        // left no container, so asking again is safe; anything else fails at once.
        let mut pauses = MOUNT_VISIBILITY_PAUSES_MS.iter();
        let receipt = loop {
            let output = capture_split("docker", &args, Duration::from_secs(30))?;
            // Even a create error may be an ambiguous receipt; inspect the stable operation.
            if let Some(receipt) = self.inspect(&spec.operation_id)? {
                break receipt;
            }
            match pauses.next() {
                Some(pause) if mount_not_yet_visible(&output.stderr) => {
                    // The probe above covers only the runtime mounts. A file written since, such
                    // as the frozen permissions, can stay unseen until someone walks to it.
                    #[cfg(target_os = "macos")]
                    if let Some(source) =
                        failed_desktop_bind(&output, args.iter().filter_map(|arg| bind_source(arg)))
                        && require_local_daemon().is_ok()
                    {
                        let deadline = std::time::Instant::now() + Duration::from_secs(15);
                        self.refresh_desktop_bind(source, deadline);
                    }
                    std::thread::sleep(Duration::from_millis(*pause));
                }
                _ => return Err(create_failure(output.code, &output.stderr)),
            }
        };
        require(receipt.specification_digest == digest, "容器规格核对失败")?;
        if let Some(network) = network {
            network.commit();
        }
        Ok(receipt)
    }
    pub(crate) fn attach_command(&self, operation: &str) -> Result<std::process::Command> {
        let _span = performance::Span::new("docker.attach");
        let receipt = self
            .inspect(operation)?
            .ok_or_else(|| err("not_found", "容器不存在"))?;
        require(!receipt.running, "不能对运行中的 worker 创建第二个协议连接")?;
        let mut command = std::process::Command::new("docker");
        command.args(["start", "--attach", "--interactive", &receipt.id]);
        Ok(command)
    }
    pub fn logs(&self, operation: &str) -> Result<String> {
        Ok(self.logs_split(operation)?.0)
    }
    pub fn logs_split(&self, operation: &str) -> Result<(String, String)> {
        let receipt = self
            .inspect(operation)?
            .ok_or_else(|| err("needs_reconciliation", "测试容器已丢失"))?;
        self.logs_for_stopped(operation, &receipt)
    }
    pub fn logs_for_stopped(
        &self,
        operation: &str,
        receipt: &ContainerReceipt,
    ) -> Result<(String, String)> {
        require(
            receipt.operation_id == Self::operation(operation)?.to_string(),
            "日志容器归属不符",
        )?;
        require(!receipt.running, "日志仅在执行静止后导出")?;
        let output = crate::process::capture_split(
            "docker",
            // Use the exact inspected container, including if its name is later reused.
            &["logs".into(), receipt.id.clone()],
            Duration::from_secs(30),
        )?;
        require(output.code == 0, "容器日志不可完整导出")?;
        Ok((
            String::from_utf8(output.stdout).map_err(storage)?,
            String::from_utf8(output.stderr).map_err(storage)?,
        ))
    }
    pub fn start(&self, operation_id: &str) -> Result<ContainerReceipt> {
        let receipt = self
            .inspect(operation_id)?
            .ok_or_else(|| err("not_found", "容器不存在"))?;
        if !receipt.running {
            let result = self.call(vec!["start".into(), receipt.id])?;
            require(result.code == 0, "容器启动失败，需核对原资源")?;
        }
        self.inspect(operation_id)?
            .ok_or_else(|| err("needs_reconciliation", "容器启动回执缺失"))
    }
    pub fn stop(&self, operation_id: &str) -> Result<()> {
        if let Some(receipt) = self.inspect(operation_id)?
            && receipt.running
        {
            let result = self.call(vec!["stop".into(), "--time".into(), "5".into(), receipt.id])?;
            if result.code != 0 {
                daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
            }
            require(result.code == 0, "容器停止失败")?;
        }
        let remaining = self.inspect(operation_id)?;
        require(
            remaining
                .as_ref()
                .is_none_or(|container| !container.running),
            "容器仍可能写入，不能释放写许可",
        )?;
        egress::cleanup(Self::operation(operation_id)?, remaining.is_none())
    }
    /// The caller must commit/export artifacts before requesting removal. Shared images are never removed.
    pub fn remove(&self, operation_id: &str) -> Result<()> {
        if let Some(receipt) = self.inspect(operation_id)? {
            require(!receipt.running, "必须先证明容器停止，再清理资源")?;
            let result = self.call(vec!["rm".into(), receipt.id])?;
            require(
                result.code == 0 && self.inspect(operation_id)?.is_none(),
                "容器清理尚未确认",
            )?;
        }
        egress::cleanup(Self::operation(operation_id)?, true)
    }
}

/// The memory limit in MiB, if the container ended because it reached it. The client of a container
/// can see the end before the daemon has written it down.
pub(super) fn killed_for_memory(container: &str) -> Option<u64> {
    for _ in 0..5 {
        let output = capture(
            "docker",
            &[
                "container".into(),
                "inspect".into(),
                "--format".into(),
                "{{.State.Running}} {{.State.OOMKilled}} {{.HostConfig.Memory}}".into(),
                container.into(),
            ],
            Duration::from_secs(10),
        )
        .ok()
        .filter(|output| output.code == 0)?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let state: Vec<_> = text.split_whitespace().collect();
        match state[..] {
            ["true", ..] => std::thread::sleep(Duration::from_millis(200)),
            [_, "true", limit] => return limit.parse::<u64>().ok().map(|bytes| bytes >> 20),
            _ => return None,
        }
    }
    None
}

/// Removes stopped containers whose data set was deleted. No Host will ever ask for them again.
pub(crate) fn sweep() {
    // Another engine may hold the containers of another machine, whose directories we cannot see.
    if require_local_daemon().is_err() {
        return;
    }
    let args = [
        "ps",
        "--all",
        "--no-trunc",
        "--filter=label=devdesk.managed-by=devdesk",
        "--filter=label=devdesk.root",
        "--filter=status=created",
        "--filter=status=exited",
        "--filter=status=dead",
        r#"--format={{.ID}} {{.Label "devdesk.root"}}"#,
    ]
    .map(String::from);
    let timeout = Duration::from_secs(15);
    let Ok(listed) = capture_split("docker", &args, timeout) else {
        return;
    };
    for id in homeless(&String::from_utf8_lossy(&listed.stdout)) {
        // Without force: one that was started in the meantime stays.
        let removed = capture_split("docker", &["rm".into(), id.into()], timeout);
        if removed.is_ok_and(|output| output.code == 0) {
            eprintln!("container of a deleted data set removed: {id}");
        }
    }
}

fn homeless(listed: &str) -> Vec<&str> {
    listed
        .lines()
        .filter_map(|row| row.split_once(' '))
        .filter(|(_, root)| {
            Path::new(root).is_absolute()
                && fs::symlink_metadata(root)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        })
        .map(|(id, _)| id)
        .collect()
}

pub(crate) fn disconnected(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    stderr.contains("cannot connect to the docker daemon")
        || ((stderr.contains("failed to connect to the docker api")
            || stderr.contains("error during connect"))
            && (stderr.contains("no such file or directory")
                || stderr.contains("connection refused")))
}

fn classify_dataset_container_list(result: Result<Output>) -> Result<bool> {
    let output = match result {
        Ok(output) => output,
        Err(error) if error.code == "provider_unavailable" => return Ok(false),
        Err(error) => return Err(error),
    };
    if output.code == 0 {
        return Ok(output.stdout.trim_ascii().is_empty());
    }
    if disconnected(&output.stderr) {
        return Ok(false);
    }
    Err(err(
        "docker_inventory_failed",
        format!(
            "无法核对数据集容器：Docker 列表查询失败（退出码 {}）",
            output.code
        ),
    ))
}

#[cfg(test)]
#[path = "docker_tests.rs"]
mod tests;
