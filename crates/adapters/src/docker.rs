//! Docker resource service. Agents receive an isolated work directory, never the daemon socket.
use super::*;
use crate::process::{Output, capture, capture_split};
use std::time::Duration;

pub const DAEMON_UNAVAILABLE: &str = "docker_daemon_unavailable";
pub const DAEMON_UNAVAILABLE_MESSAGE: &str =
    "无法连接 Docker。请确认 Docker Desktop 或 Docker 服务已启动。";

const PRIVATE_REBASE_GIT: &str = r#"
if command -v git >/dev/null 2>&1; then
    install -m 755 "$(command -v git)" /out/git.bin
else
    cd "$(mktemp -d)"
    apt-get -qq -o Acquire::Retries=0 -o Acquire::http::Timeout=20 \
        -o APT::Sandbox::User=root -o Acquire::AllowInsecureRepositories=false update
    apt-get -qq -o Acquire::Retries=0 -o Acquire::http::Timeout=20 \
        -o APT::Sandbox::User=root -o Acquire::AllowInsecureRepositories=false download git
    dpkg-deb --extract ./git_*.deb unpacked
    install -m 755 unpacked/usr/bin/git /out/git.bin
fi
/out/git.bin --version
cat >/out/git <<'GIT'
#!/bin/sh
set -eu
directory="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export PATH="$directory:$PATH"
export GIT_EXEC_PATH="$directory"
export GIT_ALLOW_PROTOCOL=file
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1
exec "$directory/git.bin" "$@"
GIT
chmod 755 /out/git
"#;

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
    if output.code != 0 {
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
    pub worktree: PathBuf,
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
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ContainerReceipt {
    pub name: String,
    pub id: String,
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
    runtime_cache: Option<PathBuf>,
    minimum_runtime_free_bytes: u64,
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
        require(
            output.code == 0 && !output.truncated,
            "无法核对 Docker daemon 地址",
        )?;
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    require(
        endpoint.starts_with("unix://"),
        "宿主路由要求本地 Docker Unix socket",
    )
}

impl DockerSandbox {
    /// Prepare Git for an authorized private rebase without replacing its frozen
    /// Harness image. The package process receives only a fresh output mount.
    pub(crate) fn prepare_private_rebase_git(image_id: &str, directory: &Path) -> Result<()> {
        require(
            image_id.len() == 71
                && image_id.strip_prefix("sha256:").is_some_and(|digest| {
                    digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }),
            "隔离 rebase 需要固定 Docker image ID",
        )?;
        let temporary = tempfile::tempdir_in(directory).map_err(storage)?;
        let mount = format!(
            "type=bind,source={},target=/out",
            temporary.path().display()
        );
        let output = capture_split(
            "docker",
            &[
                "run".into(),
                "--rm".into(),
                "--pull=never".into(),
                "--user=0:0".into(),
                "--cap-drop=ALL".into(),
                "--security-opt=no-new-privileges".into(),
                "--mount".into(),
                mount,
                "--entrypoint=/bin/sh".into(),
                image_id.into(),
                "-euc".into(),
                PRIVATE_REBASE_GIT.into(),
            ],
            Duration::from_secs(90),
        )?;
        if output.code != 0 || output.truncated {
            return Err(err(
                "rebase_runtime_unavailable",
                format!(
                    "隔离 rebase 的 Git 准备失败（退出码 {}）。{}",
                    output.code,
                    safe_docker_stderr(&output.stderr).unwrap_or_default()
                ),
            ));
        }
        for name in ["git.bin", "git"] {
            let source = temporary.path().join(name);
            let target = directory.join(name);
            reject_symlink(&source)?;
            reject_symlink(&target)?;
            require(source.is_file(), "隔离 rebase 的 Git 工具缺失")?;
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
        require(
            output.code == 0 && !output.truncated,
            "无法查询 Docker 安全策略",
        )?;
        let options: Vec<String> = serde_json::from_slice(&output.stdout).map_err(storage)?;
        if !options
            .iter()
            .any(|option| option.starts_with("name=apparmor"))
        {
            return Ok(None);
        }
        // Only the coordinator's fixed, administrator-installed policy is accepted.
        // A missing/drifted policy fails closed; never use an unconfined fallback.
        let path = Path::new("/etc/apparmor.d/devdesk-harness-v1");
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
        let policy = include_bytes!("../../../permissions/backends/docker/seccomp/nested-v1.json");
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
            // Cross-project sharing is an explicit opt-in, independent of the
            // Host's installation/image cache configuration.
            runtime_cache: std::env::var_os("DEVDESK_SHARED_DEPENDENCY_CACHE").map(PathBuf::from),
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
        if sandbox.runtime_cache.is_none() {
            sandbox.runtime_cache = Some(crate::storage_maintenance::shared_runtime(data)?);
        }
        Ok(sandbox)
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
        self.runtime_cache = Some(directory);
        self
    }
    fn runtime_cache_directory(&self, project: &str) -> PathBuf {
        self.runtime_cache
            .clone()
            .unwrap_or_else(|| self.root.join("runtime-cache").join(project))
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
    fn name(operation: &str) -> Result<String> {
        let id = uuid::Uuid::parse_str(operation)
            .map_err(|_| err("invalid_params", "容器操作 ID 必须是 UUID"))?;
        Ok(format!("devdesk-{}", id.simple()))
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
    fn inspect_owned(&self, name: &str) -> Result<Option<(ContainerReceipt, Value)>> {
        let inspect = || self.call(vec!["container".into(), "inspect".into(), name.into()]);
        let mut output = inspect()?;
        if output.code != 0 {
            // Differentiate an absent object from an unreachable daemon. Never infer deletion from a transport failure.
            daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
            let ls = self.call(vec![
                "container".into(),
                "ls".into(),
                "--all".into(),
                "--filter".into(),
                format!("name=^/{name}$"),
                "--format".into(),
                "{{.ID}}".into(),
            ])?;
            if ls.code != 0 {
                daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
            }
            require(ls.code == 0 && !ls.truncated, "无法核对 Docker 容器列表")?;
            if ls.stdout.trim_ascii().is_empty() {
                return Ok(None);
            }
            // A reconnect or an in-flight create can make the exact name
            // visible between inspect and list.
            output = inspect()?;
            if output.code != 0 {
                daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
                return Err(err("needs_reconciliation", "容器存在但无法核对"));
            }
        }
        require(!output.truncated, "容器元数据超出限制")?;
        let value: Value = serde_json::from_slice(&output.stdout).map_err(storage)?;
        let row = &value[0];
        require(
            row["Config"]["Labels"]["devdesk.root"] == self.root.to_string_lossy().as_ref(),
            "容器不属于当前项目执行根目录",
        )?;
        let digest = row["Config"]["Labels"]["devdesk.spec"]
            .as_str()
            .ok_or_else(|| err("blocked", "容器缺少规格摘要"))?;
        Ok(Some((
            ContainerReceipt {
                name: name.into(),
                id: row["Id"].as_str().unwrap_or_default().into(),
                image: row["Image"].as_str().unwrap_or_default().into(),
                running: row["State"]["Running"].as_bool().unwrap_or(false),
                status: row["State"]["Status"].as_str().unwrap_or("unknown").into(),
                exit_code: row["State"]["ExitCode"].as_i64().unwrap_or(-1),
                specification_digest: digest.into(),
                started_at: container_timestamp(&row["State"]["StartedAt"])?,
                finished_at: container_timestamp(&row["State"]["FinishedAt"])?,
            },
            row.clone(),
        )))
    }
    pub fn inspect(&self, operation_id: &str) -> Result<Option<ContainerReceipt>> {
        let _span = performance::Span::new("docker.inspect");
        Ok(self
            .inspect_owned(&Self::name(operation_id)?)?
            .map(|(r, _)| r))
    }
    /// Deterministic names allow reconciliation if creation succeeded before its receipt was persisted.
    pub fn create(&self, spec: &ContainerSpec) -> Result<ContainerReceipt> {
        let _span = performance::Span::new("docker.create");
        let name = Self::name(&spec.operation_id)?;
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
                spec.network == (p.sandbox.policy.network == NetworkPermission::Enabled),
                "冻结网络与容器规格不一致",
            )?;
            require(
                !(spec.writable
                    && (p.sandbox.policy.filesystem == FilesystemPermission::ReadOnly
                        || p.harness.policy.filesystem == FilesystemPermission::ReadOnly)),
                "只读 Permission 不能创建可写 worktree",
            )?;
        }
        for id in [&spec.project_id, &spec.session_id] {
            require(uuid::Uuid::parse_str(id).is_ok(), "无效容器归属 ID")?;
        }
        let work = self.checked_path(&spec.worktree)?;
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
                    && fs::read(path).map_err(storage)?
                        == include_bytes!("../../../permissions/backends/dsh/bwrap-runner.sh"),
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
        canonical.worktree = work.clone();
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
        let mut identity = json!({"spec":canonical,"profile_digest":profile.as_ref().map(|p|fs::read(p).map(|data|format!("{:x}",Sha256::digest(data)))).transpose().map_err(storage)?,"nested_policy":if spec.nested_sandbox {Some(format!("{:x}",Sha256::digest(include_bytes!("../../../permissions/backends/docker/seccomp/nested-v1.json"))))} else {None}});
        if let Some(path) = &bridge {
            identity["bridge_digest"] = json!(format!(
                "{:x}",
                Sha256::digest(fs::read(path).map_err(storage)?)
            ));
        }
        if let Some(digest) = &apparmor {
            identity["apparmor_policy"] = json!({"name":"devdesk-harness-v1","sha256":digest});
        }
        let legacy_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&identity).map_err(storage)?)
        );
        let environment = runtime_environment();
        identity["runtime_environment"] = json!(environment);
        let runtime_cache = self.runtime_cache_directory(&spec.project_id);
        identity["minimum_runtime_free_bytes"] = json!(self.minimum_runtime_free_bytes);
        identity["runtime_cache"] = json!(self.root.join("runtime-cache").join(&spec.project_id));
        let project_cache_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&identity).map_err(storage)?)
        );
        identity["runtime_cache"] = json!(runtime_cache);
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&identity).map_err(storage)?)
        );
        if let Some((receipt, _)) = self.inspect_owned(&name)? {
            require(
                receipt.specification_digest == digest
                    || receipt.specification_digest == project_cache_digest
                    || receipt.specification_digest == legacy_digest,
                "操作 ID 被不同容器规格复用",
            )?;
            return Ok(receipt);
        }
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
                "opencode-plugin-v1" | "mcode-hooks-v1"
            ) {
                (
                    permissions::ACP_TOOL_POLICY,
                    "mjs",
                    "/run/devdesk/tool-policy.mjs",
                )
            } else {
                (
                    include_bytes!("../../../permissions/backends/dsh/tool-policy.mjs").as_slice(),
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
                    "apparmor=devdesk-harness-v1".into(),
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
        reject_symlink(&runtime_cache)?;
        self.runtime_directory(&runtime_cache)?;
        let cache = fs::canonicalize(&runtime_cache).map_err(storage)?;
        require(
            !cache.starts_with(&work) && !work.starts_with(&cache) && !cache.starts_with(&state),
            "运行时缓存必须位于源码和会话私有目录之外",
        )?;
        let downloads = cache.join("downloads");
        let images = cache.join("images");
        let installed = images.join(spec.image_id.trim_start_matches("sha256:"));
        let cargo = runtime.join("cargo");
        self.runtime_directory(&cargo)?;
        let cargo_registry = downloads.join("cargo/registry");
        let cargo_git = downloads.join("cargo/git");
        for directory in [
            &downloads,
            &images,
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
            "run".into(),
            "--rm".into(),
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
        // Runtime downloads belong outside the source worktree and evidence.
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
                "GH_TOKEN",
                "GITHUB_TOKEN",
            ] {
                args.extend(["--env".into(), format!("{name}=")]);
            }
        }
        args.extend([
            "--label".into(),
            format!("devdesk.root={}", self.root.display()),
            "--label".into(),
            format!("devdesk.spec={digest}"),
            "--label".into(),
            format!("devdesk.project={}", spec.project_id),
            "--label".into(),
            format!("devdesk.session={}", spec.session_id),
            "--network".into(),
            if spec.network { "bridge" } else { "none" }.into(),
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
                "局部写路径不在所属 worktree 内",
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
                "只读目录不在所属 worktree",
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
        // Extension-protected and repository-local runtime config never enter the managed agent view.
        // Existing targets also let the inner sandbox mount its protected paths under a read-only work root.
        let default_protected =
            devdesk_core::protected_workspace_paths(&[".codex", ".agents"], None);
        let allowed_protected = devdesk_core::protected_workspace_paths(
            &[
                ".codex",
                ".agents",
                ".minimax",
                ".mcp.json",
                ".zcode",
                "zcode.json",
            ],
            None,
        );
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
            if !target.exists() && spec.purpose == ContainerPurpose::Harness {
                if matches!(leaf, ".mcp.json" | "zcode.json") {
                    continue;
                }
                fs::create_dir(&target).map_err(storage)?;
            }
            if target.exists() {
                let hidden = state.join(format!("hidden-{}", leaf.trim_start_matches('.')));
                reject_symlink(&hidden)?;
                if target.is_dir() {
                    fs::create_dir_all(&hidden).map_err(storage)?;
                } else {
                    fs::write(
                        &hidden,
                        if matches!(leaf, ".mcp.json" | "zcode.json") {
                            "{}"
                        } else {
                            ""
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
        let mut probe = capture_split("docker", &probe_args, Duration::from_secs(60))
            .map_err(|e| e.technical_not_applied())?;
        // macOS Docker Desktop VirtioFS can transiently return exit 125 with
        // "bind source path does not exist" right after a host directory tree
        // is recreated; retry briefly when every mount source exists on host.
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
            probe = capture_split("docker", &probe_args, Duration::from_secs(60))
                .map_err(|e| e.technical_not_applied())?;
        }
        if probe.code != 0 {
            return Err(runtime_preflight_failure(
                probe.code,
                &probe.stderr,
                self.minimum_runtime_free_bytes,
            ));
        }
        let output = capture_split("docker", &args, Duration::from_secs(30))?;
        // Even a create error may be an ambiguous receipt; inspect the deterministic identity.
        let receipt = self
            .inspect(&spec.operation_id)?
            .ok_or_else(|| create_failure(output.code, &output.stderr))?;
        require(receipt.specification_digest == digest, "容器规格核对失败")?;
        Ok(receipt)
    }
    pub(crate) fn attach_command(&self, operation: &str) -> Result<std::process::Command> {
        let _span = performance::Span::new("docker.attach");
        let receipt = self
            .inspect(operation)?
            .ok_or_else(|| err("not_found", "容器不存在"))?;
        require(!receipt.running, "不能对运行中的 worker 创建第二个协议连接")?;
        let mut command = std::process::Command::new("docker");
        command.args(["start", "--attach", "--interactive", &receipt.name]);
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
        require(receipt.name == Self::name(operation)?, "日志容器归属不符")?;
        require(!receipt.running, "日志仅在执行静止后导出")?;
        let output = crate::process::capture_split(
            "docker",
            // Use the exact inspected container, including if its name is later reused.
            &["logs".into(), receipt.id.clone()],
            Duration::from_secs(30),
        )?;
        require(
            output.code == 0 && !output.truncated,
            "容器日志不可完整导出",
        )?;
        Ok((
            String::from_utf8(output.stdout).map_err(storage)?,
            String::from_utf8(output.stderr).map_err(storage)?,
        ))
    }
    pub fn start(&self, operation_id: &str) -> Result<ContainerReceipt> {
        let name = Self::name(operation_id)?;
        let receipt = self
            .inspect(operation_id)?
            .ok_or_else(|| err("not_found", "容器不存在"))?;
        if !receipt.running {
            let result = self.call(vec!["start".into(), name])?;
            require(result.code == 0, "容器启动失败，需核对原资源")?;
        }
        self.inspect(operation_id)?
            .ok_or_else(|| err("needs_reconciliation", "容器启动回执缺失"))
    }
    pub fn stop(&self, operation_id: &str) -> Result<()> {
        let Some(receipt) = self.inspect(operation_id)? else {
            return Ok(());
        };
        if receipt.running {
            let result = self.call(vec![
                "stop".into(),
                "--time".into(),
                "5".into(),
                receipt.name,
            ])?;
            if result.code != 0 {
                daemon_info("{{.ServerVersion}}", Duration::from_secs(5))?;
            }
            require(result.code == 0, "容器停止失败")?;
        }
        require(
            self.inspect(operation_id)?.is_none_or(|r| !r.running),
            "容器仍可能写入，不能释放写许可",
        )
    }
    /// The caller must commit/export artifacts before requesting removal. Shared images are never removed.
    pub fn remove(&self, operation_id: &str) -> Result<()> {
        let Some(receipt) = self.inspect(operation_id)? else {
            return Ok(());
        };
        require(!receipt.running, "必须先证明容器停止，再清理资源")?;
        let result = self.call(vec!["rm".into(), receipt.name])?;
        require(
            result.code == 0 && self.inspect(operation_id)?.is_none(),
            "容器清理尚未确认",
        )
    }
}

fn classify_dataset_container_list(result: Result<Output>) -> Result<bool> {
    let output = match result {
        Ok(output) => output,
        Err(error) if error.code == "provider_unavailable" => return Ok(false),
        Err(error) => return Err(error),
    };
    if output.code == 0 {
        return Ok(!output.truncated && output.stdout.trim_ascii().is_empty());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    let disconnected = stderr.contains("cannot connect to the docker daemon")
        || ((stderr.contains("failed to connect to the docker api")
            || stderr.contains("error during connect"))
            && (stderr.contains("no such file or directory")
                || stderr.contains("connection refused")));
    if disconnected {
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
mod tests {
    use super::*;

    #[test]
    fn storage_maintenance_requires_an_authoritative_empty_container_list() {
        let list = |code, stdout: &str, stderr: &str, truncated| {
            classify_dataset_container_list(Ok(Output {
                code,
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
                truncated,
            }))
        };
        assert!(list(0, "", "", false).unwrap());
        assert!(!list(0, "c0701d1161b2\n", "", false).unwrap());
        assert!(!list(0, "", "", true).unwrap());
        assert!(!list(1, "", "Cannot connect to the Docker daemon", false).unwrap());
        assert!(!list(
            1,
            "",
            "failed to connect to the docker API at unix:///test/docker.sock: connect: no such file or directory",
            false,
        ).unwrap());
        assert!(
            !classify_dataset_container_list(Err(err("provider_unavailable", "fixture"))).unwrap()
        );
        assert_eq!(
            list(
                1,
                "",
                "failed to connect to the docker API: permission denied",
                false
            )
            .unwrap_err()
            .code,
            "docker_inventory_failed"
        );
    }

    #[test]
    fn runtime_space_is_checked_and_project_caches_are_separate_by_default() {
        let root = tempfile::tempdir().unwrap();
        let mut sandbox = DockerSandbox::new(root.path()).unwrap();
        sandbox.runtime_cache = None;
        assert_ne!(
            sandbox.runtime_cache_directory("first"),
            sandbox.runtime_cache_directory("second")
        );
        assert!(
            sandbox
                .runtime_cache_directory("first")
                .starts_with(fs::canonicalize(root.path()).unwrap())
        );
        let error = DockerSandbox::check_runtime_space(root.path(), u64::MAX).unwrap_err();
        assert_eq!(error.code, "runtime_space_insufficient");
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
        DockerSandbox::check_runtime_space(root.path(), 0).unwrap();
    }

    #[test]
    fn runtime_downloads_builds_and_temporary_files_are_outside_source_and_private_state() {
        let environment = runtime_environment();
        for value in &environment {
            let (name, path) = value.split_once('=').unwrap();
            if name == "DEVDESK_SOURCE_DIR" || name == "PIPENV_VENV_IN_PROJECT" {
                continue;
            }
            assert!(
                path.contains("/tmp/devdesk-runtime/") || path == "/tmp/devdesk-runtime",
                "{value}"
            );
            assert!(!path.contains("/work"), "{value}");
            assert!(
                !path.contains("/state"),
                "native tools cannot access private harness state: {value}"
            );
        }
        for name in [
            "npm_config_cache=",
            "PIP_TARGET=",
            "CARGO_TARGET_DIR=",
            "GOMODCACHE=",
            "GRADLE_USER_HOME=",
            "NUGET_PACKAGES=",
            "HF_HOME=",
            "TMPDIR=",
        ] {
            assert!(
                environment.iter().any(|value| value.starts_with(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn rejected_create_reports_only_safe_causes_and_no_applied_input() {
        for (diagnostic, expected) in [
            (
                "invalid mount config: bind source path does not exist: /private/secret",
                "挂载源路径不存在",
            ),
            (
                "Mounts denied: /private/secret",
                "Docker 未获准共享挂载目录",
            ),
            ("no such image: private/secret", "固定执行镜像不可用"),
            (
                "no space left on device /private/secret",
                "Docker 存储空间不足",
            ),
            (
                "Range of CPUs is from 0.01 to 12.00",
                "Docker 资源配额不受支持",
            ),
            (
                "unexpected env-file content API_KEY=secret",
                "未识别到可公开的错误原因",
            ),
        ] {
            let failure = create_failure(1, diagnostic.as_bytes());
            assert!(failure.message.contains(expected), "{}", failure.message);
            assert!(!failure.message.contains("secret"));
            assert_eq!(
                failure.execution_failure.unwrap().effect,
                ExecutionFailureEffect::NotApplied
            );
        }
    }

    #[test]
    fn runtime_preflight_failure_preserves_safe_downstream_stderr_and_redacts_secrets() {
        let bind_error = runtime_preflight_failure(
            125,
            b"docker: Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist: /host_mnt/Users/dev/data/state/runtime\n",
            4 * 1024 * 1024 * 1024,
        );
        assert_eq!(bind_error.code, "runtime_volume_unavailable");
        assert!(
            bind_error.message.contains("exit 125"),
            "{}",
            bind_error.message
        );
        assert!(
            bind_error
                .message
                .contains("bind source path does not exist"),
            "{}",
            bind_error.message
        );
        assert_eq!(
            bind_error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );

        let perm_error = runtime_preflight_failure(
            73,
            b"not_writable:/tmp/devdesk-runtime\n",
            4 * 1024 * 1024 * 1024,
        );
        assert_eq!(perm_error.code, "runtime_permission_denied");
        assert!(
            perm_error
                .message
                .contains("not_writable:/tmp/devdesk-runtime"),
            "{}",
            perm_error.message
        );

        let secret_error = runtime_preflight_failure(
            125,
            b"API_KEY=super-secret-value failed\n",
            4 * 1024 * 1024 * 1024,
        );
        assert_eq!(secret_error.code, "runtime_volume_unavailable");
        assert!(!secret_error.message.contains("super-secret-value"));
        assert!(secret_error.message.contains("exit 125"));
    }

    #[test]
    fn delayed_observation_keeps_actual_runtime_and_exposes_real_overruns() {
        let mut receipt = ContainerReceipt {
            name: "fixture".into(),
            id: "fixture".into(),
            image: "fixture".into(),
            running: false,
            status: "exited".into(),
            exit_code: 0,
            specification_digest: "fixture".into(),
            started_at: Some(1_000),
            finished_at: Some(1_212),
        };
        assert_eq!(receipt.runtime_millis(120_000).unwrap(), 212);
        receipt.finished_at = Some(62_000);
        assert!(receipt.runtime_millis(120_000).unwrap() > 60_000);
        receipt.running = true;
        assert_eq!(receipt.runtime_millis(61_001).unwrap(), 60_001);
        receipt.started_at = None;
        assert!(receipt.runtime_millis(120_000).is_err());
        receipt.running = false;
        receipt.started_at = Some(2_000);
        receipt.finished_at = Some(1_000);
        assert!(receipt.runtime_millis(120_000).is_err());
    }

    #[test]
    fn docker_nanosecond_clocks_preserve_execution_time_and_unset_values() {
        let start = container_timestamp(&json!("2026-11-11T00:02:02.615626166Z"))
            .unwrap()
            .unwrap();
        let end = container_timestamp(&json!("2026-11-11T00:02:02.827730541Z"))
            .unwrap()
            .unwrap();
        assert_eq!(end - start, 212);
        assert_eq!(
            container_timestamp(&json!("0001-01-01T00:00:00Z")).unwrap(),
            None
        );
        assert_eq!(container_timestamp(&Value::Null).unwrap(), None);
        assert!(container_timestamp(&json!("not a timestamp")).is_err());
    }
}
