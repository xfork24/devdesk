//! Claude Code's own browser login, run by the official CLI inside the execution image. The CLI
//! writes and refreshes the credential file; DevDesk places the file and never reads it.
use super::*;
use crate::docker_lease::Lease;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub(crate) const ACCOUNTS: &str = "credentials/claude-code-accounts";
pub(crate) const MOUNT: &str = "/credentials/claude";
const LOGINS: &str = "credentials/claude-code-login";
const ACTIVE: &str = "active.json";
const CREDENTIAL: &str = ".credentials.json";
const REFERENCE: &str = "claude-code:";
const STATUS: &str = "devdesk.claude.login.v1";
/// An authorization code outlives this only if nobody uses it. The container ends itself.
const LOGIN_LIFETIME: Duration = Duration::from_secs(15 * 60);
const REPLY: Duration = Duration::from_secs(60);
const PROBE: &str = "exec claude -p --input-format stream-json --output-format stream-json --verbose --setting-sources \"\" --strict-mcp-config --disable-slash-commands";

fn identity(reference: &str) -> Result<&str> {
    reference
        .strip_prefix(REFERENCE)
        .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| err("blocked", "Claude Code 凭据引用无效"))
}

/// The directory a frozen session mounts. A later login of another account leaves it alone.
pub(crate) fn account_directory(root: &Path, reference: &str) -> Result<PathBuf> {
    let accounts = root.join(ACCOUNTS);
    let directory = accounts.join(identity(reference)?);
    let credential = directory.join(CREDENTIAL);
    for path in [&accounts, &directory, &credential] {
        reject_symlink(path)?;
    }
    if !credential.is_file() {
        return Err(err(
            "credentials_required",
            "此会话使用的 Claude Code 账户已不可用，请重新登录该账户",
        ));
    }
    Ok(directory)
}

fn private_directory(path: &Path) -> Result<()> {
    reject_symlink(path)?;
    fs::create_dir_all(path).map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(storage)?;
    }
    Ok(())
}

/// What the CLI says about the signed-in account; none of it is a credential.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Account {
    identity: String,
    email: Option<String>,
    organization: Option<String>,
    subscription_type: Option<String>,
}

impl Account {
    fn read(status: &Value) -> Result<Self> {
        require(
            status["loggedIn"] == true,
            "官方登录已结束，但没有得到可用的登录状态",
        )?;
        let text = |key: &str| {
            status[key]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let (email, organization) = (text("email"), text("orgId"));
        require(
            email.is_some() || organization.is_some(),
            "官方登录状态缺少账户身份",
        )?;
        Ok(Self {
            identity: configuration_digest(&json!([organization, email]))?,
            organization: text("orgName"),
            subscription_type: text("subscriptionType"),
            email,
        })
    }
}

/// One running `claude auth login`. Dropping it stops the container.
struct Login {
    id: Id,
    url: String,
    child: Child,
    input: Option<ChildStdin>,
    output: mpsc::Receiver<(bool, String)>,
    status: String,
    said: String,
    staging: tempfile::TempDir,
    _lease: Option<Lease>,
}

impl Drop for Login {
    fn drop(&mut self) {
        crate::process::kill_group(&mut self.child);
        let _ = self.child.wait();
    }
}

fn lines(source: impl Read + Send + 'static, error: bool, sender: mpsc::Sender<(bool, String)>) {
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines().map_while(|line| line.ok()) {
            if sender.send((error, line)).is_err() {
                break;
            }
        }
    });
}

/// The CLI prints the address on a line of its own.
fn authorization_url(line: &str) -> Option<String> {
    let url = url::Url::parse(line.trim()).ok()?;
    (url.scheme() == "https"
        && matches!(url.host_str(), Some("claude.ai" | "claude.com"))
        && url.port().is_none()
        && url.path().ends_with("/oauth/authorize"))
    .then(|| url.into())
}

impl Login {
    fn begin(
        mut command: Command,
        staging: tempfile::TempDir,
        lease: Option<Lease>,
        wait: Duration,
    ) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| err("provider_unavailable", format!("无法启动登录程序: {e}")))?;
        let (sender, output) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            lines(stdout, false, sender.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            lines(stderr, true, sender);
        }
        let mut login = Self {
            id: id(),
            url: String::new(),
            input: child.stdin.take(),
            child,
            output,
            status: String::new(),
            said: String::new(),
            staging,
            _lease: lease,
        };
        let deadline = Instant::now() + wait;
        while login.url.is_empty() {
            let Some((error, line)) = login.next(deadline) else {
                return Err(login.failure("没有取得官方授权地址"));
            };
            if error {
                login.hear(&line);
            } else if let Some(url) = authorization_url(&line) {
                login.url = url;
            }
        }
        Ok(login)
    }

    fn next(&self, deadline: Instant) -> Option<(bool, String)> {
        self.output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    }

    fn hear(&mut self, line: &str) {
        self.said.push_str(line.trim());
        self.said.push(' ');
    }

    fn failure(&self, what: &str) -> Error {
        let said: String = self.said.trim().chars().take(300).collect();
        err(
            "authentication_failed",
            if said.is_empty() {
                format!("{what}，请重新开始网页登录")
            } else {
                format!("{what}（{said}），请重新开始网页登录")
            },
        )
    }

    fn view(&self) -> Value {
        json!({"loginId":self.id,"authUrl":self.url})
    }

    fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Hands the code to the CLI and waits for its verdict. The code is written nowhere else.
    fn complete(&mut self, code: &str, wait: Duration) -> Result<Account> {
        let mut input = self
            .input
            .take()
            .ok_or_else(|| self.failure("授权码已经提交过"))?;
        input
            .write_all(format!("{code}\n").as_bytes())
            .and_then(|_| input.flush())
            .map_err(|_| self.failure("登录程序已退出"))?;
        let deadline = Instant::now() + wait;
        let mut reporting = false;
        while let Some((error, line)) = self.next(deadline) {
            if error {
                self.hear(&line);
            } else if reporting {
                self.status.push_str(&line);
                self.status.push('\n');
            } else {
                reporting = line.ends_with(STATUS);
            }
        }
        if Instant::now() >= deadline {
            return Err(self.failure("登录结果未知"));
        }
        if !reporting || !self.staging.path().join(CREDENTIAL).is_file() {
            return Err(self.failure("官方登录没有完成"));
        }
        let status =
            serde_json::from_str(&self.status).map_err(|_| self.failure("官方登录状态格式无效"))?;
        Account::read(&status)
    }
}

pub struct ClaudeAuthentication {
    root: PathBuf,
    login: Mutex<Option<Login>>,
}

impl ClaudeAuthentication {
    pub fn new(dataset: &Path) -> Result<Self> {
        private_directory(&dataset.join("credentials"))?;
        for path in [ACCOUNTS, LOGINS] {
            private_directory(&dataset.join(path))?;
        }
        Ok(Self {
            root: fs::canonicalize(dataset).map_err(storage)?,
            login: Mutex::new(None),
        })
    }

    fn active(&self) -> Result<Option<Account>> {
        let path = self.root.join(ACCOUNTS).join(ACTIVE);
        reject_symlink(&path)?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage(e)),
        };
        let account: Account = serde_json::from_slice(&bytes)
            .map_err(|_| err("credential_store", "Claude Code 账户登记格式无效"))?;
        let reference = format!("{REFERENCE}{}", account.identity);
        Ok(account_directory(&self.root, &reference)
            .is_ok()
            .then_some(account))
    }

    pub fn catalog_account_identity(&self) -> Result<Option<String>> {
        Ok(self.active()?.map(|account| account.identity))
    }

    pub fn credential_reference(&self) -> Result<String> {
        self.active()?
            .map(|account| format!("{REFERENCE}{}", account.identity))
            .ok_or_else(|| {
                err(
                    "authentication_required",
                    "请先在「设置」中完成 Claude Code 官方网页登录",
                )
            })
    }

    /// `image` is the prepared execution image. A running login is returned as it is, so a
    /// reloaded page continues with the same address.
    pub fn start(&self, image: &str) -> Result<Value> {
        let mut slot = self.login.lock().map_err(storage)?;
        if let Some(login) = slot.as_mut().filter(|login| login.input.is_some())
            && !login.ended()
        {
            return Ok(login.view());
        }
        *slot = None;
        let staging = tempfile::Builder::new()
            .prefix("login-")
            .tempdir_in(self.root.join(LOGINS))
            .map_err(storage)?;
        let mut command = Command::new("docker");
        command.arg("run");
        let lease = Lease::attach(&mut command, "claude-login")?;
        container(&mut command);
        command
            .arg("--mount")
            .arg(format!(
                "type=bind,source={},target={MOUNT}",
                staging.path().display()
            ))
            .args(["--entrypoint", "/bin/sh", image, "-c"])
            .arg(format!(
                "timeout --foreground {} claude auth login --claudeai && echo && echo {STATUS} && exec claude auth status --json",
                LOGIN_LIFETIME.as_secs()
            ));
        let login = Login::begin(command, staging, Some(lease), REPLY)?;
        let view = login.view();
        *slot = Some(login);
        Ok(view)
    }

    pub fn submit(&self, login_id: &str, code: &str) -> Result<Value> {
        let code = code.trim();
        require(
            !code.is_empty() && code.len() <= 4096 && code.bytes().all(|b| b.is_ascii_graphic()),
            "授权码格式无效，请完整粘贴官方网页显示的授权码",
        )?;
        let mut slot = self.login.lock().map_err(storage)?;
        // The CLI accepts one code. Whatever its verdict, another attempt starts over.
        let mut login = slot
            .take_if(|login| login.id == login_id)
            .ok_or_else(|| err("not_found", "登录请求已结束，请重新开始网页登录"))?;
        let account = login.complete(code, REPLY)?;
        self.adopt(&login.staging.path().join(CREDENTIAL), &account)?;
        Ok(self.local_view(Some(&account), None, Some(false)))
    }

    /// Sessions of the same account keep their mount: only the file inside is replaced.
    fn adopt(&self, credential: &Path, account: &Account) -> Result<()> {
        reject_symlink(credential)?;
        let accounts = self.root.join(ACCOUNTS);
        let directory = accounts.join(&account.identity);
        private_directory(&directory)?;
        let target = directory.join(CREDENTIAL);
        reject_symlink(&target)?;
        fs::rename(credential, target).map_err(storage)?;
        let pending = accounts.join(format!("{ACTIVE}.{}", id()));
        fs::write(&pending, serde_json::to_vec(account).map_err(storage)?).map_err(storage)?;
        fs::rename(pending, accounts.join(ACTIVE)).map_err(storage)
    }

    pub fn cancel(&self, login_id: &str) -> Result<Value> {
        let mut slot = self.login.lock().map_err(storage)?;
        slot.take_if(|login| login.id == login_id)
            .ok_or_else(|| err("not_found", "登录请求不属于当前登录流程"))?;
        Ok(json!({"cancelled":true}))
    }

    /// Presence is local state, not a claim that the provider still accepts the account.
    pub fn status(&self) -> Result<Value> {
        let account = self.active()?;
        // A busy login is unknown, not proof that it ended.
        let pending = self.login.try_lock().ok().map(|mut slot| {
            if slot.as_mut().is_some_and(Login::ended) {
                *slot = None;
            }
            slot.as_ref().map(Login::view)
        });
        let running = pending.as_ref().map(Option::is_some);
        Ok(self.local_view(account.as_ref(), pending.flatten(), running))
    }

    fn local_view(
        &self,
        account: Option<&Account>,
        login: Option<Value>,
        pending: Option<bool>,
    ) -> Value {
        json!({"authenticated":account.is_some(),"verification":"local credential presence",
            "account":account.map(|a| json!({"email":a.email,"organization":a.organization,
                "subscription_type":a.subscription_type})),
            "pending":pending,"pending_login":login})
    }
}

fn container(command: &mut Command) {
    #[cfg(unix)]
    // SAFETY: both calls only read this process's own identity and cannot fail.
    let (user, group) = unsafe { (libc::getuid(), libc::getgid()) };
    #[cfg(unix)]
    command.arg(format!("--user={user}:{group}"));
    command.args([
        "--rm",
        "-i",
        "--pull=never",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--tmpfs=/state:rw,mode=1777",
        "--tmpfs=/tmp:rw,mode=1777",
        "--workdir=/tmp",
        "--env=HOME=/state",
        "--env=CLAUDE_CONFIG_DIR=/state/claude",
        "--env=DISABLE_AUTOUPDATER=1",
    ]);
    command.arg(format!("--env=CLAUDE_SECURESTORAGE_CONFIG_DIR={MOUNT}"));
}

/// The models the installed version knows, in the shape of the Codex catalog. It needs neither
/// a login nor a network.
pub fn models(image: &str) -> Result<Value> {
    let mut command = Command::new("docker");
    command.arg("run");
    let _lease = Lease::attach(&mut command, "claude-models")?;
    container(&mut command);
    command.args(["--network=none", "--entrypoint=/bin/sh", image, "-c", PROBE]);
    let mut wire = crate::jsonl::JsonlProcess::spawn(command)?;
    let found = crate::harness::claude::catalog(&mut wire)?;
    Ok(json!({"source":"installed_cli","inference_verified":false,"models":listed(&found)}))
}

fn listed(found: &Value) -> Vec<Value> {
    let mut seen = std::collections::BTreeSet::new();
    found["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["resolvedModel"]
                .as_str()
                .or_else(|| model["value"].as_str())?;
            seen.insert(id.to_owned()).then(|| {
                let efforts: Vec<_> = model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|effort| json!({"reasoningEffort":effort}))
                    .collect();
                json!({"id":id,"model":id,"displayName":id,"supportedReasoningEfforts":efforts})
            })
        })
        .collect()
}

#[cfg(all(test, unix))]
#[path = "claude_auth_tests.rs"]
mod tests;
