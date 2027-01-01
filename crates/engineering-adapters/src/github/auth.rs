use super::*;
use crate::process::Output;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Serialize, serde::Deserialize)]
struct SavedCredential {
    token: String,
    revision: Id,
}

#[derive(Clone, Serialize)]
pub struct GitHubAuthStatus {
    revision: Id,
    source: &'static str,
    status: &'static str,
    login: Option<String>,
    message: Option<String>,
    checked_at_ms: Option<u64>,
}

pub(super) struct CheckedAuth {
    key: Id,
    started: Instant,
    status: GitHubAuthStatus,
}

fn checked_at_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

pub(super) fn prepare_command(command: &mut Command) {
    command
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GITHUB_ACCESS_TOKEN");
    command
        .env_remove("GH_DEBUG")
        .env("GH_PROMPT_DISABLED", "1");
}

fn status_code(output: &Output) -> Option<u64> {
    let body = serde_json::from_slice::<Value>(&output.stdout).ok()?;
    body["status"]
        .as_u64()
        .or_else(|| body["status"].as_str()?.parse().ok())
}

pub(super) fn api_error(output: &Output, message: &str) -> Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if status_code(output) == Some(401) || stderr.contains("(HTTP 401)") {
        return err(
            "github_auth_invalid",
            "GitHub Token 无效或已过期，请在设置的 GitHub 连接中更新",
        );
    }
    if stderr.contains("gh auth login") || stderr.contains("GH_TOKEN environment variable") {
        return err(
            "github_auth_required",
            "请在设置的 GitHub 连接中配置 Token，或登录宿主机上的 GitHub CLI",
        );
    }
    err("github_unavailable", message)
}

pub(crate) const GITHUB_SERVICE_KEY: &str = "github/v1";
pub(crate) const GITHUB_REFERENCE: &str = "integration-secret:6e331880-bdcc-4be3-bac8-2588f6b6af3d";
pub(crate) const GITHUB_POLICY_REFERENCE: &str =
    "integration-secret:68f818e0-3e08-47d1-8b2c-a1bd389b7597";
const GITHUB_ENV_VARS: &[&str] = &["GH_TOKEN", "GITHUB_TOKEN", "GITHUB_ACCESS_TOKEN"];

impl GitHubPullRequests {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            vault: Some(credentials::CredentialVault::for_extension(
                root,
                GITHUB_SERVICE_KEY,
            )?),
            root: Some(root.into()),
            credential_update: Mutex::new(()),
            checked_auth: Mutex::new(None),
            repository_updates: Mutex::new(()),
            watches: Default::default(),
        })
    }

    fn development_token(&self) -> Result<Option<String>> {
        self.vault
            .as_ref()
            .map(|vault| vault.debug_env_credential(GITHUB_ENV_VARS))
            .transpose()
            .map(Option::flatten)
    }

    pub(crate) fn effective_credential(&self) -> Result<(Option<String>, Id, &'static str)> {
        if let Some(token) = self.development_token()? {
            return Ok((Some(token), "0".into(), "file"));
        }
        if let Some(saved) = self.saved_credential(GITHUB_REFERENCE)? {
            return Ok((Some(saved.token), saved.revision, "devdesk"));
        }
        match std::env::var("DEVDESK_GITHUB_LOCAL_AUTH").as_deref() {
            Ok("environment") => {
                let token = GITHUB_ENV_VARS
                    .iter()
                    .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
                Ok((token, "0".into(), "environment"))
            }
            Ok("cli") => Ok((None, "0".into(), "cli")),
            Ok("") | Err(_) => Ok((None, "0".into(), "unconfigured")),
            Ok(_) => Err(err(
                "github_auth_required",
                "DEVDESK_GITHUB_LOCAL_AUTH 必须为 cli 或 environment",
            )),
        }
    }

    pub(crate) fn bind_token(
        command: &mut Command,
        token: Option<&str>,
        source: &str,
    ) -> Result<()> {
        if let Some(token) = token {
            command.env("GH_TOKEN", token);
        } else if source != "cli" {
            return Err(err(
                "github_auth_required",
                "请在 DevDesk 保存 GitHub Token；本机回退需显式配置",
            ));
        }
        Ok(())
    }

    /// Check configured credentials before serving requests. An explicit
    /// preflight also validates the fallback GitHub CLI session.
    pub fn prepare_authentication(&self, root: &Path, required: bool) -> Result<()> {
        let credential = match self.effective_credential() {
            Err(error) if error.code == "authentication_required" && cfg!(target_os = "macos") => {
                eprintln!(
                    "DevDesk: 请在 macOS 弹窗中授权已保存的 GitHub 凭据（选择「始终允许」）。"
                );
                credentials::CredentialVault::authorize_extension_secret(
                    root,
                    GITHUB_SERVICE_KEY,
                    GITHUB_REFERENCE,
                )?;
                self.effective_credential()
            }
            result => result,
        }?;
        if required || credential.0.is_some() {
            Self::verify_login(credential.0.as_deref(), credential.2)?;
        }
        Ok(())
    }

    fn saved_credential(&self, reference: &str) -> Result<Option<SavedCredential>> {
        let Some(vault) = &self.vault else {
            return Ok(None);
        };
        vault
            .read_extension_secret(reference, "github")
            .map_err(|mut error| {
                error.message = format!("GitHub 凭据检查失败。{}", error.message);
                error
            })?
            .map(|mut bytes| {
                let credential = serde_json::from_slice(&bytes)
                    .map_err(|_| err("credential_store", "GitHub 凭据记录无法读取"));
                bytes.fill(0);
                credential
            })
            .transpose()
    }

    pub(crate) fn bind_checked_git_auth(
        &self,
        command: &mut Command,
        token: Option<&str>,
        source: &str,
    ) -> Result<()> {
        prepare_command(command);
        Self::bind_token(command, token, source)
    }

    pub(crate) fn apply_git_auth(&self, command: &mut Command) -> Result<bool> {
        prepare_command(command);
        let (token, _, source) = self.effective_credential()?;
        let configured = token.is_some() || source == "cli";
        if configured {
            Self::bind_token(command, token.as_deref(), source)?;
        }
        Ok(configured)
    }

    pub(crate) fn github_api() -> Command {
        let mut command = Command::new("gh");
        command.args(["api", "--hostname", "github.com"]);
        prepare_command(&mut command);
        command
    }

    pub(crate) fn api_command(&self) -> Result<Command> {
        let mut command = Self::github_api();
        let (token, _, source) = self.effective_credential()?;
        Self::bind_token(&mut command, token.as_deref(), source)?;
        Ok(command)
    }

    fn verify_login(token: Option<&str>, source: &str) -> Result<String> {
        let mut command = Self::github_api();
        command.args(["user", "--jq", ".login"]);
        Self::bind_token(&mut command, token, source)?;
        let output =
            capture_command_split(command, Duration::from_secs(12), None).map_err(|error| {
                let detail = error.message.chars().take(200).collect::<String>();
                match error.code.as_str() {
                    "provider_unavailable" => err(
                        "github_cli_unavailable",
                        format!("宿主机无法启动 GitHub CLI（gh）：{detail}"),
                    ),
                    _ => err(
                        "github_unavailable",
                        format!("无法连接 GitHub，请检查网络后重试（{detail}）"),
                    ),
                }
            })?;
        if output.code != 0 {
            return Err(api_error(
                &output,
                "无法验证 GitHub 身份，请检查 GitHub 访问权限和网络连接",
            ));
        }
        let login = String::from_utf8_lossy(&output.stdout);
        let login = login.trim();
        if login.is_empty()
            || login.len() > 100
            || !login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(err("github_unavailable", "GitHub 未返回有效的账号"));
        }
        Ok(login.into())
    }

    pub fn auth_status(&self) -> Result<GitHubAuthStatus> {
        let (token, revision, source) = self.effective_credential()?;
        let key = devdesk_domain::configuration_hash(&(token.as_deref(), &revision, source));
        let started = Instant::now();
        let status = match Self::verify_login(token.as_deref(), source) {
            Ok(login) => GitHubAuthStatus {
                revision,
                source,
                status: "connected",
                login: Some(login),
                message: None,
                checked_at_ms: checked_at_ms(),
            },
            Err(error) => GitHubAuthStatus {
                revision,
                source,
                status: match error.code.as_str() {
                    "github_auth_required" => "unconfigured",
                    "github_auth_invalid" => "invalid",
                    _ => "unavailable",
                },
                login: None,
                message: Some(error.message),
                checked_at_ms: checked_at_ms(),
            },
        };
        self.remember_check(key, started, &status)?;
        Ok(status)
    }

    pub fn local_auth_status(&self) -> Result<GitHubAuthStatus> {
        let (token, revision, source) = self.effective_credential()?;
        let key = devdesk_domain::configuration_hash(&(token.as_deref(), &revision, source));
        let checked = self.checked_auth.lock().map_err(storage)?;
        if let Some(check) = checked
            .as_ref()
            .filter(|check| check.key == key && check.started.elapsed() < Duration::from_secs(60))
        {
            return Ok(check.status.clone());
        }
        Ok(GitHubAuthStatus {
            revision,
            source,
            status: if token.is_none() && source != "cli" {
                "unconfigured"
            } else {
                "unverified"
            },
            login: None,
            message: None,
            checked_at_ms: None,
        })
    }

    fn remember_check(&self, key: Id, started: Instant, status: &GitHubAuthStatus) -> Result<()> {
        let mut checked = self.checked_auth.lock().map_err(storage)?;
        if checked
            .as_ref()
            .is_none_or(|check| check.started <= started)
        {
            *checked = Some(CheckedAuth {
                key,
                started,
                status: status.clone(),
            });
        }
        Ok(())
    }

    pub fn configure_auth(&self, expected: &str, token: &str) -> Result<GitHubAuthStatus> {
        if self.development_token()?.is_some() {
            return Err(err(
                "credential_source_managed",
                "GitHub Token 由开发测试的 .env 提供，请在该文件更新",
            ));
        }
        self.configure_saved(expected, token, GITHUB_REFERENCE)
    }

    pub fn policy_reader_status(&self) -> Result<GitHubAuthStatus> {
        let credential = self.saved_credential(GITHUB_POLICY_REFERENCE)?;
        Ok(GitHubAuthStatus {
            revision: credential
                .as_ref()
                .map_or_else(|| "0".into(), |value| value.revision.clone()),
            source: "policy_reader",
            status: if credential.is_some() {
                "unverified"
            } else {
                "unconfigured"
            },
            login: None,
            message: None,
            checked_at_ms: None,
        })
    }

    pub fn configure_policy_reader(&self, expected: &str, token: &str) -> Result<GitHubAuthStatus> {
        self.configure_saved(expected, token, GITHUB_POLICY_REFERENCE)
    }

    pub(crate) fn policy_reader_command(&self) -> Result<Option<Command>> {
        let Some(credential) = self.saved_credential(GITHUB_POLICY_REFERENCE)? else {
            return Ok(None);
        };
        let mut command = Self::github_api();
        Self::bind_token(&mut command, Some(&credential.token), "policy_reader")?;
        Ok(Some(command))
    }

    fn configure_saved(
        &self,
        expected: &str,
        token: &str,
        reference: &str,
    ) -> Result<GitHubAuthStatus> {
        let token = token.trim();
        if !(8..=4096).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(err("invalid_params", "GitHub Token 格式无效"));
        }
        let vault = self
            .vault
            .as_ref()
            .ok_or_else(|| err("credential_store_unavailable", "GitHub 凭据库未配置"))?;
        let started = Instant::now();
        let login = Self::verify_login(Some(token), "devdesk")?;
        let _update = self.credential_update.lock().map_err(storage)?;
        let current = self.saved_credential(reference)?;
        if current.as_ref().map_or("0", |value| &value.revision) != expected {
            return Err(err(
                "revision_conflict",
                "GitHub 凭据版本已变化，请检查连接后重试",
            ));
        }
        let revision = id();
        let record = SavedCredential {
            token: token.into(),
            revision: revision.clone(),
        };
        vault.write_extension_secret(
            reference,
            &serde_json::to_string(&record).map_err(storage)?,
            "GitHub Token",
        )?;
        let source = if reference == GITHUB_REFERENCE {
            "devdesk"
        } else {
            "policy_reader"
        };
        let key = devdesk_domain::configuration_hash(&(Some(token), &revision, source));
        let status = GitHubAuthStatus {
            revision,
            source,
            status: "connected",
            login: Some(login),
            message: None,
            checked_at_ms: checked_at_ms(),
        };
        if reference == GITHUB_REFERENCE {
            self.remember_check(key, started, &status)?;
        }
        Ok(status)
    }
}
