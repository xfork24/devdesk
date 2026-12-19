//! A bounded request channel to a sandboxed native extension process.
use super::{SandboxProfile, err, storage};
use devdesk_domain::{Result, require};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 16 * 1024;
const MAX_CALLBACKS: usize = 64;

pub(super) struct ProcessBridge {
    child: Child,
    input: mpsc::SyncSender<Vec<u8>>,
    responses: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    stderr: Arc<Mutex<VecDeque<u8>>>,
    _scratch: tempfile::TempDir,
    _bundle: tempfile::TempDir,
}

impl Drop for ProcessBridge {
    fn drop(&mut self) {
        crate::process::kill_group(&mut self.child);
        let _ = self.child.wait();
    }
}

impl ProcessBridge {
    pub(super) fn spawn(
        executable_name: &std::ffi::OsStr,
        verified_executable: &[u8],
        files: &[super::BundleFile],
        profile: SandboxProfile,
        network: bool,
        workspace: Option<&Path>,
    ) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt as _;
        let staged = tempfile::tempdir().map_err(storage)?;
        let bundle = staged.path().canonicalize().map_err(storage)?;
        let executable = bundle.join(executable_name);
        fs::write(&executable, verified_executable).map_err(storage)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o500)).map_err(storage)?;
        for file in files {
            // Paths were validated as plain relative components when the bundle was verified.
            let target = bundle.join(&file.relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(storage)?;
            }
            fs::write(&target, &file.bytes).map_err(storage)?;
            fs::set_permissions(&target, fs::Permissions::from_mode(0o400)).map_err(storage)?;
        }
        let scratch = tempfile::tempdir().map_err(storage)?;
        let scratch_path = scratch.path().canonicalize().map_err(storage)?;
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "ulimit -c 0 && ulimit -n 256 && exec \"$@\"",
                "devdesk-extension",
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C")
            .env("TMPDIR", &scratch_path)
            .env("HOME", &scratch_path)
            .current_dir(&bundle)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match profile {
            SandboxProfile::Restricted => sandbox(
                &mut command,
                &bundle,
                &executable,
                &scratch_path,
                network,
                workspace,
            )?,
            SandboxProfile::Unsandboxed => {
                command.arg(executable);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|error| {
            err(
                "extension_unavailable",
                format!("无法启动外部扩展：{error}"),
            )
        })?;
        let mut stdin = child.stdin.take().expect("piped extension stdin");
        let stdout = child.stdout.take().expect("piped extension stdout");
        let mut stderr_pipe = child.stderr.take().expect("piped extension stderr");
        let (input, pending) = mpsc::sync_channel::<Vec<u8>>(1);
        std::thread::spawn(move || {
            while let Ok(bytes) = pending.recv() {
                if stdin.write_all(&bytes).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (output, responses) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match (&mut reader)
                    .take((MAX_FRAME_BYTES + 1) as u64)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) => break,
                    Ok(size) if size <= MAX_FRAME_BYTES && line.last() == Some(&b'\n') => {
                        if output.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Ok(_) => {
                        let _ = output.send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid extension frame length",
                        )));
                        break;
                    }
                    Err(error) => {
                        let _ = output.send(Err(error));
                        break;
                    }
                }
            }
        });
        let stderr = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_STDERR_BYTES)));
        let buffer = stderr.clone();
        std::thread::spawn(move || {
            let mut chunk = [0; 1024];
            while let Ok(size) = stderr_pipe.read(&mut chunk) {
                if size == 0 {
                    break;
                }
                let mut buffer = buffer.lock().unwrap_or_else(|error| error.into_inner());
                let excess = (buffer.len() + size).saturating_sub(MAX_STDERR_BYTES);
                buffer.drain(..excess);
                buffer.extend(&chunk[..size]);
            }
        });
        Ok(Self {
            child,
            input,
            responses,
            stderr,
            _scratch: scratch,
            _bundle: staged,
        })
    }

    fn send(&self, frame: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&frame).map_err(storage)?;
        require(bytes.len() < MAX_FRAME_BYTES, "外部扩展请求超过帧大小上限")?;
        bytes.push(b'\n');
        self.input
            .try_send(bytes)
            .map_err(|_| err("extension_failed", "外部扩展输入通道已关闭或阻塞"))
    }

    pub(super) fn rpc(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        mut callback: impl FnMut(&str, &Value) -> Result<Value>,
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        let id = uuid::Uuid::new_v4().to_string();
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        for calls in 0..=MAX_CALLBACKS {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| err("extension_timeout", format!("外部扩展调用 {method} 超时")))?;
            let line = self
                .responses
                .recv_timeout(remaining)
                .map_err(|error| match error {
                    mpsc::RecvTimeoutError::Timeout => {
                        err("extension_timeout", format!("外部扩展调用 {method} 超时"))
                    }
                    mpsc::RecvTimeoutError::Disconnected => {
                        let size = self
                            .stderr
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .len();
                        err(
                            "extension_failed",
                            format!("外部扩展已断开，标准错误保留 {size} 字节"),
                        )
                    }
                })?
                .map_err(|error| {
                    err("extension_failed", format!("读取外部扩展响应失败：{error}"))
                })?;
            let reply: Value = serde_json::from_slice(&line)
                .map_err(|_| err("extension_failed", "外部扩展响应不是有效 JSON-RPC"))?;
            if reply["jsonrpc"] != "2.0" {
                return Err(err("extension_failed", "外部扩展响应版本无效"));
            }
            if let Some(method) = reply["method"].as_str() {
                if calls == MAX_CALLBACKS
                    || !(reply["id"].is_string() || reply["id"].is_number())
                    || reply.get("result").is_some()
                    || reply.get("error").is_some()
                {
                    return Err(err("extension_failed", "外部扩展回调超出协议限制"));
                }
                let id = &reply["id"];
                let response = match callback(method, &reply["params"]) {
                    Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                    Err(error) => json!({"jsonrpc":"2.0","id":id,"error":{
                        "code":-32000,"message":error.message,"data":{"code":error.code}}
                    }),
                };
                self.send(response)?;
                continue;
            }
            if reply["id"] != id {
                return Err(err("extension_failed", "外部扩展响应请求 ID 不匹配"));
            }
            if let Some(error) = reply.get("error") {
                if reply.get("result").is_some()
                    || !error["code"].is_i64()
                    || !error["message"].is_string()
                {
                    return Err(err(
                        "extension_failed",
                        "外部扩展响应必须包含合法错误或结果",
                    ));
                }
                return Err(err(
                    error["data"]["code"].as_str().unwrap_or("extension_failed"),
                    error["message"].as_str().unwrap_or("外部扩展执行拒绝"),
                ));
            }
            return reply
                .get("result")
                .cloned()
                .ok_or_else(|| err("extension_failed", "外部扩展缺少 result 字段"));
        }
        Err(err("extension_failed", "外部扩展回调超出协议限制"))
    }
}

#[cfg(target_os = "macos")]
fn sandbox(
    command: &mut Command,
    bundle: &Path,
    executable: &Path,
    scratch: &Path,
    network: bool,
    workspace: Option<&Path>,
) -> Result<()> {
    let path = |value: &Path| {
        serde_json::to_string(
            &value
                .to_str()
                .ok_or_else(|| err("invalid_params", "沙箱目录必须使用 UTF-8"))?,
        )
        .map_err(storage)
    };
    let mut profile = format!(
        "(version 1)\n(deny default)\n(allow process-exec process-fork sysctl-read)\n\
         (allow file-read-metadata)\n\
         (allow file-read* (subpath {}) (subpath {}) (literal \"/\") (subpath \"/System/Library\")\n\
          (subpath \"/usr/bin\") (subpath \"/usr/lib\") (subpath \"/bin\")\n\
          (subpath \"/private/etc\") (literal \"/dev/null\") (literal \"/dev/urandom\"))\n\
         (allow file-write* (subpath {}) (literal \"/dev/null\"))\n",
        path(bundle)?,
        path(scratch)?,
        path(scratch)?,
    );
    if let Some(workspace) = workspace {
        let workspace = path(workspace)?;
        profile.push_str(&format!(
            "(allow file-read* file-write* (subpath {workspace}))\n"
        ));
    }
    if network {
        profile.push_str("(allow network-outbound)\n");
    }
    command
        .arg("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(profile)
        .arg(executable);
    Ok(())
}

#[cfg(target_os = "linux")]
fn sandbox(
    command: &mut Command,
    bundle: &Path,
    executable: &Path,
    scratch: &Path,
    network: bool,
    workspace: Option<&Path>,
) -> Result<()> {
    let binary = [Path::new("/usr/bin/bwrap"), Path::new("/bin/bwrap")]
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| err("extension_unavailable", "restricted 模式需要 Bubblewrap"))?;
    command.arg(binary).args([
        "--die-with-parent",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--new-session",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
    ]);
    if !network {
        command.arg("--unshare-net");
    }
    for system in ["/usr", "/bin", "/lib", "/lib64"] {
        if Path::new(system).exists() {
            command.args(["--ro-bind", system, system]);
        }
    }
    if network {
        for path in ["/etc/resolv.conf", "/etc/hosts", "/etc/ssl/certs"] {
            if Path::new(path).exists() {
                command.args(["--ro-bind", path, path]);
            }
        }
    }
    if let Some(workspace) = workspace {
        command.arg("--bind").arg(workspace).arg(workspace);
    }
    command
        .arg("--ro-bind")
        .arg(bundle)
        .arg(bundle)
        .arg("--bind")
        .arg(scratch)
        .arg("/tmp/devdesk-extension")
        .args([
            "--setenv",
            "HOME",
            "/tmp/devdesk-extension",
            "--setenv",
            "TMPDIR",
            "/tmp/devdesk-extension",
        ])
        .arg("--chdir")
        .arg(bundle)
        .arg("--")
        .arg(executable);
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn sandbox(
    _command: &mut Command,
    _bundle: &Path,
    _executable: &Path,
    _scratch: &Path,
    _network: bool,
    _workspace: Option<&Path>,
) -> Result<()> {
    Err(err(
        "extension_unavailable",
        "本平台未提供 restricted 扩展沙箱",
    ))
}
