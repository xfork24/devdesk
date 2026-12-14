//! OS vault access. Background macOS calls cannot display authorization dialogs.
use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct CredentialStatus {
    pub provider: HarnessProvider,
    pub model_provider: String,
    pub auth_kind: &'static str,
    pub configured: bool,
    pub reference: String,
    pub storage: &'static str,
    pub available: bool,
}

pub struct CredentialVault {
    service: String,
}

// External extensions use dedicated integration accounts under isolated service namespaces.

#[cfg(debug_assertions)]
fn read_private_file(path: &Path, limit: usize) -> Result<String> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| err("credential_file_invalid", "无法打开开发测试凭据文件"))?;
    let metadata = file.metadata().map_err(storage)?;
    let private = metadata.is_file();
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::MetadataExt;
        private && metadata.mode() & 0o077 == 0 && metadata.uid() == unsafe { libc::geteuid() }
    };
    if !private {
        return Err(err(
            "credential_file_invalid",
            "本地凭据文件必须是当前用户独占的普通文件（chmod 600）",
        ));
    }
    let mut body = String::new();
    file.take(limit as u64 + 1)
        .read_to_string(&mut body)
        .map_err(|_| err("credential_file_invalid", "无法读取本地凭据文件"))?;
    if body.len() > limit {
        return Err(err("credential_file_invalid", "本地凭据文件超出大小限制"));
    }
    Ok(body)
}

#[cfg(debug_assertions)]
fn valid_local_key(token: &str) -> bool {
    (8..=4096).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
}

/// Load only the requested keys. The file is never evaluated as shell code.
#[cfg(debug_assertions)]
fn local_env_credential(names: &[&str]) -> Result<Option<String>> {
    let Some(path) = std::env::var_os("DEVDESK_ENV_FILE") else {
        return Ok(None);
    };
    let file = read_private_file(Path::new(&path), 64 * 1024)?;
    for name in names {
        let mut value = None;
        for line in file.lines() {
            let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
            let Some((key, raw)) = line.split_once('=') else {
                continue;
            };
            if key.trim().replace('-', "_").to_ascii_uppercase() != *name {
                continue;
            }
            let raw = raw.trim();
            let token = raw
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(raw);
            if !valid_local_key(token) || value.is_some() {
                return Err(err(
                    "credential_file_invalid",
                    format!(".env 中的 {name} 无效或重复"),
                ));
            }
            value = Some(token.to_owned());
        }
        if value.is_some() {
            return Ok(value);
        }
    }
    Ok(None)
}

#[cfg(debug_assertions)]
fn local_model_key(variable: &str, endpoint: &str) -> Result<Option<String>> {
    // A local key can only be routed to its known provider endpoint. Shared
    // vendor names let several built-in Harnesses use the same subscription.
    let aliases: &[&str] = match (variable, endpoint) {
        (
            "MINIMAX_CN_API_KEY" | "MCODE_MINIMAX_CN_API_KEY" | "OPENCODE_MINIMAX_CN_API_KEY",
            "https://api.minimax.cn/anthropic",
        )
        | ("ZCODE_MINIMAX_CN_API_KEY", "https://api.minimax.cn/v1") => {
            &["MINIMAX_CN_API_KEY", "MINIMAX_API_KEY"]
        }
        (
            "DEEPSEEK_API_KEY" | "OPENCODE_DEEPSEEK_API_KEY" | "MCODE_DEEPSEEK_API_KEY",
            "https://api.deepseek.com",
        ) => &["DEEPSEEK_API_KEY"],
        (
            "ZAI_CODING_CN_API_KEY"
            | "OPENCODE_ZAI_CODING_CN_API_KEY"
            | "MCODE_ZAI_CODING_CN_API_KEY"
            | "ZCODE_ZAI_CODING_CN_API_KEY",
            "https://open.bigmodel.cn/api/coding/paas/v4",
        ) => &["ZAI_CODING_CN_API_KEY", "GLM_API_KEY", "ZHIPU_API_KEY"],
        _ => return Ok(None),
    };
    if let Some(key) = local_env_credential(&[variable])? {
        return Ok(Some(key));
    }
    local_env_credential(aliases)
}

// An Ollama address can be overridden per Model. Never send a shared development
// credential to an arbitrary address, including a different service on loopback.
pub(crate) fn ollama_account(
    kind: ProviderKind,
    id: &str,
    route: &str,
    endpoint: &str,
) -> Option<&'static str> {
    if kind != ProviderKind::LocalServer || route != "ollama" {
        return None;
    }
    let (url, _, _) = ollama_endpoint(endpoint).ok()?;
    if !matches!(
        url.as_str(),
        "http://127.0.0.1:11434/v1"
            | "http://localhost:11434/v1"
            | "http://[::1]:11434/v1"
            | "https://ollama.com/v1"
    ) {
        return None;
    }
    match id {
        "ollama" => Some("ollama-api-key-"),
        "pi-ollama" => Some("pi-ollama-api-key-"),
        "opencode-ollama" => Some("opencode-ollama-api-key-"),
        _ => None,
    }
}

#[cfg(debug_assertions)]
fn dotenv_account(facts: &ProviderFacts) -> Option<&str> {
    if facts.requires_key {
        Some(&facts.credential_account)
    } else {
        ollama_account(facts.kind, &facts.id, &facts.route, &facts.endpoint)
    }
}

#[cfg(debug_assertions)]
fn dotenv_key(facts: &ProviderFacts) -> Result<Option<String>> {
    if facts.requires_key {
        local_model_key(&facts.api_key_env, &facts.endpoint)
    } else if dotenv_account(facts).is_some() {
        local_env_credential(&["OLLAMA_API_KEY"])
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "linux")]
fn secret_tool() -> Result<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|p|p.join("secret-tool")).find(|p|p.is_file()))
        .ok_or_else(|| err("credential_store_unavailable", "Linux 需要 Secret Service 与 secret-tool；Ubuntu 安装 libsecret-tools 并使用已解锁的桌面凭据库"))
}
impl CredentialVault {
    fn integration_account(reference: &str) -> Result<String> {
        let id = reference
            .strip_prefix("integration-secret:")
            .ok_or_else(|| err("credential_store", "无效接入凭据引用"))?;
        require(uuid::Uuid::parse_str(id).is_ok(), "无效接入凭据身份")?;
        Ok(format!("integration-key-{id}"))
    }
    pub fn configure_integration(&self, secret: &str) -> Result<String> {
        let reference = format!("integration-secret:{}", id());
        self.write_integration(&reference, secret)?;
        Ok(reference)
    }
    pub fn write_integration(&self, reference: &str, secret: &str) -> Result<()> {
        require(
            !secret.is_empty() && secret.len() <= 65536 && !secret.contains(['\n', '\r', '\0']),
            "凭据内容格式无效或过大",
        )?;
        let account = Self::integration_account(reference)?;
        #[cfg(target_os = "macos")]
        {
            crate::credentials_macos::store(&self.service, &account, secret)?;
        }
        #[cfg(target_os = "linux")]
        {
            let mut command = std::process::Command::new(secret_tool()?);
            command.args([
                "store",
                "--label=DevDesk integration",
                "service",
                &self.service,
                "account",
                &account,
            ]);
            let output = crate::process::capture_command(
                command,
                std::time::Duration::from_secs(20),
                Some(secret.as_bytes().to_vec()),
            )?;
            require(output.code == 0, "系统凭据库写入失败")?;
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            return Err(err("unsupported", "当前平台没有凭据适配器"));
        }
        Ok(())
    }
    pub fn read_integration(&self, reference: &str) -> Result<String> {
        let account = Self::integration_account(reference)?;
        #[cfg(target_os = "macos")]
        {
            String::from_utf8(crate::credentials_macos::read(&self.service, &account)?).map_err(
                |error| {
                    let mut bytes = error.into_bytes();
                    bytes.fill(0);
                    err("credential_store", "接入凭据编码无效")
                },
            )
        }
        #[cfg(target_os = "linux")]
        {
            let mut command = std::process::Command::new(secret_tool()?);
            command.args(["lookup", "service", &self.service, "account", &account]);
            let output =
                crate::process::capture_command(command, std::time::Duration::from_secs(20), None)?;
            require(output.code == 0, "接入凭据不可用")?;
            String::from_utf8(output.stdout)
                .map(|s| s.trim_end_matches('\n').to_owned())
                .map_err(storage)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Err(err("unsupported", "当前平台没有凭据适配器"))
        }
    }
    pub fn new(dataset: &Path) -> Result<Self> {
        let root = fs::canonicalize(dataset).map_err(storage)?;
        Ok(Self {
            service: format!(
                "devdesk.{:x}",
                Sha256::digest(root.to_string_lossy().as_bytes())
            ),
        })
    }
    pub fn for_extension(dataset: &Path, service_key: &str) -> Result<Self> {
        let dataset = Self::new(dataset)?;
        Ok(Self {
            service: format!(
                "devdesk.{:x}",
                Sha256::digest(format!("{service_key}:{}", dataset.service))
            ),
        })
    }
    pub fn debug_env_credential(&self, env_vars: &[&str]) -> Result<Option<String>> {
        #[cfg(debug_assertions)]
        return local_env_credential(env_vars);
        #[cfg(not(debug_assertions))]
        {
            let _ = env_vars;
            Ok(None)
        }
    }
    pub fn write_extension_secret(&self, reference: &str, value: &str, label: &str) -> Result<()> {
        self.write_integration(reference, value).map_err(|error| {
            if error.code == "blocked" || error.code == "needs_reconciliation" {
                err(
                    "credential_store_unavailable",
                    format!("无法保存 {label} 凭据，请解锁宿主机的系统凭据库后重试"),
                )
            } else {
                error
            }
        })
    }
    pub fn read_extension_secret(
        &self,
        reference: &str,
        authorize_name: &str,
    ) -> Result<Option<Vec<u8>>> {
        let account = Self::integration_account(reference)?;
        #[cfg(target_os = "linux")]
        {
            let _ = authorize_name;
            if secret_tool().is_err() {
                return Ok(None);
            }
            match self.lookup_linux_secret(&account) {
                Err(error)
                    if error.code == "credential_store_unavailable"
                        && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() =>
                {
                    Ok(None)
                }
                result => result,
            }
        }
        #[cfg(target_os = "macos")]
        {
            if !crate::credentials_macos::available() {
                return Ok(None);
            }
            crate::credentials_macos::lookup(&self.service, &account).map_err(|mut error| {
                if error.code == "authentication_required" {
                    error.message.push_str(&format!(
                        "。可用 devdesk-host --data <数据目录> --authorize-credential {authorize_name} 为此 Host 授权"
                    ));
                }
                error
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (account, authorize_name);
            Ok(None)
        }
    }
    pub fn authorize_extension_secret(
        dataset: &Path,
        service_key: &str,
        reference: &str,
    ) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            let vault = Self::for_extension(dataset, service_key)?;
            let account = Self::integration_account(reference)?;
            crate::credentials_macos::authorize(&vault.service, &account)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = service_key;
            Self::new(dataset)?.authorize_interactively(reference)
        }
    }
    fn provider(provider: HarnessProvider) -> Result<()> {
        require(
            provider.traits().host_model_route,
            "所选 Harness 不使用 Host API key 接口",
        )
    }
    fn model_harness(facts: &ProviderFacts) -> Result<HarnessProvider> {
        let provider = HarnessProvider::from_name(&facts.harness)
            .ok_or_else(|| err("invalid_configuration", "服务商归属未知 Harness"))?;
        Self::provider(provider)?;
        Ok(provider)
    }
    fn status_value(
        &self,
        provider: HarnessProvider,
        account: &str,
        configured: bool,
    ) -> CredentialStatus {
        CredentialStatus {
            provider,
            model_provider: "deepseek".into(),
            auth_kind: "api_key",
            configured,
            reference: format!("{}:{account}", self.service),
            storage: if cfg!(target_os = "macos") {
                "macos_keychain"
            } else if cfg!(target_os = "linux") {
                "linux_secret_service"
            } else {
                "unsupported"
            },
            available: {
                #[cfg(target_os = "macos")]
                {
                    crate::credentials_macos::available()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    false
                }
            } || {
                #[cfg(target_os = "linux")]
                {
                    secret_tool().is_ok()
                }
                #[cfg(not(target_os = "linux"))]
                {
                    false
                }
            },
        }
    }
    pub fn configure(
        &self,
        provider: HarnessProvider,
        deepseek: &ProviderFacts,
        secret: &str,
    ) -> Result<CredentialStatus> {
        require(
            provider == Self::model_harness(deepseek)?,
            "服务商归属其他 Harness",
        )?;
        self.configure_model(deepseek, secret)
    }
    /// Account namespaces come from the provider's published facts, never a code roster.
    pub fn configure_model(&self, facts: &ProviderFacts, secret: &str) -> Result<CredentialStatus> {
        self.write_model_candidate(facts, &id(), secret)
    }
    fn write_model_candidate(
        &self,
        facts: &ProviderFacts,
        candidate_id: &str,
        secret: &str,
    ) -> Result<CredentialStatus> {
        let provider = Self::model_harness(facts)?;
        require(facts.requires_key, "本地服务无需保存 API key")?;
        require(
            uuid::Uuid::parse_str(candidate_id).is_ok(),
            "凭据候选身份无效",
        )?;
        require(
            (8..=4096).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic()),
            "API key 格式无效",
        )?;
        let account = format!("{}{candidate_id}", facts.credential_account);
        #[cfg(target_os = "macos")]
        crate::credentials_macos::store(&self.service, &account, secret)?;
        #[cfg(target_os = "linux")]
        {
            let mut command = std::process::Command::new(secret_tool()?);
            command.args([
                "store",
                "--label=DevDesk model provider API key",
                "service",
                &self.service,
                "account",
                &account,
            ]);
            let output = crate::process::capture_command(
                command,
                std::time::Duration::from_secs(20),
                Some(secret.as_bytes().to_vec()),
            )
            .map_err(|_| {
                err(
                    "credential_store_unavailable",
                    "Secret Service 写入超时，请解锁桌面凭据库",
                )
            })?;
            require(
                output.code == 0,
                "无法保存 Secret Service 凭据，请检查桌面登录会话与凭据库",
            )?;
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        return Err(err(
            "credential_store_unavailable",
            "当前系统没有受支持的凭据库",
        ));
        #[allow(unreachable_code)]
        Ok(self.model_status_value(provider, facts, &account, true))
    }
    fn candidate_secret(&self, account: &str, reference: &str) -> Result<Option<Vec<u8>>> {
        #[cfg(target_os = "macos")]
        {
            let _ = reference;
            crate::credentials_macos::lookup(&self.service, account)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = reference;
            self.lookup_linux_secret(account)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (account, reference);
            Err(err(
                "credential_store_unavailable",
                "系统没有受支持的凭据库",
            ))
        }
    }
    #[cfg(target_os = "linux")]
    fn lookup_linux_secret(&self, account: &str) -> Result<Option<Vec<u8>>> {
        let mut command = std::process::Command::new(secret_tool()?);
        command.args(["lookup", "service", &self.service, "account", account]);
        let mut output = crate::process::capture_command_split(
            command,
            std::time::Duration::from_secs(15),
            None,
        )
        .map_err(|_| {
            err(
                "credential_store_unavailable",
                "无法读取系统凭据库，请检查桌面会话",
            )
        })?;
        // GNOME libsecret's lookup returns 1 without output only for a missing
        // value; errors emit stderr. Never turn an unknown failure into absence.
        // See GNOME libsecret secret-tool exit code behavior.
        if output.code == 1
            && !output.truncated
            && output.stdout.is_empty()
            && output.stderr.is_empty()
        {
            return Ok(None);
        }
        if output.code != 0 || output.truncated {
            return Err(err(
                "credential_store_unavailable",
                "无法读取系统凭据库，请检查桌面会话",
            ));
        }
        while output
            .stdout
            .last()
            .is_some_and(|b| *b == b'\n' || *b == b'\r')
        {
            output.stdout.pop();
        }
        Ok(Some(output.stdout))
    }
    pub fn status(
        &self,
        provider: HarnessProvider,
        deepseek: &ProviderFacts,
    ) -> Result<CredentialStatus> {
        self.status_reference(provider, deepseek, None)
    }
    fn reference_account(&self, reference: &str) -> Result<String> {
        let prefix = format!("{}:", self.service);
        let account = reference
            .strip_prefix(&prefix)
            .ok_or_else(|| err("credential_store", "凭据引用不属于当前数据集"))?;
        require(Self::account_shape(account).is_some(), "凭据引用格式无效")?;
        Ok(account.into())
    }
    pub fn status_reference(
        &self,
        provider: HarnessProvider,
        deepseek: &ProviderFacts,
        reference: Option<&str>,
    ) -> Result<CredentialStatus> {
        require(
            provider == Self::model_harness(deepseek)?,
            "服务商归属其他 Harness",
        )?;
        self.status_model_reference(deepseek, reference)
    }
    pub fn status_model_reference(
        &self,
        facts: &ProviderFacts,
        reference: Option<&str>,
    ) -> Result<CredentialStatus> {
        let provider = Self::model_harness(facts)?;
        #[cfg(debug_assertions)]
        if let Some(account) = dotenv_account(facts)
            && dotenv_key(facts)?.is_some()
        {
            let mut status = self.model_status_value(provider, facts, "", true);
            status.storage = "dotenv";
            status.available = true;
            status.reference = self.local_model_reference(account);
            return Ok(status);
        }
        if !facts.requires_key {
            return Ok(CredentialStatus {
                provider,
                model_provider: facts.id.clone(),
                auth_kind: "none",
                configured: true,
                reference: String::new(),
                storage: "none",
                available: true,
            });
        }
        let Some(reference) = reference else {
            return Ok(self.model_status_value(provider, facts, "", false));
        };
        // A restored dataset can contain a binding owned by its original path
        // or provider revision. Present it as unconfigured so the operator can
        // publish a replacement against the existing binding revision.
        let Ok(account) = self.model_account(facts, reference) else {
            return Ok(self.model_status_value(provider, facts, "", false));
        };

        #[cfg(target_os = "macos")]
        let configured = if crate::credentials_macos::available() {
            crate::credentials_macos::configured(&self.service, &account)?
        } else {
            true
        };
        #[cfg(target_os = "linux")]
        // The global vault reference is configuration metadata, not proof of an
        // unlocked collection. Status does not read/unlock a Linux secret.
        let configured = true;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let configured = false;
        Ok(self.model_status_value(provider, facts, &account, configured))
    }
    fn model_status_value(
        &self,
        provider: HarnessProvider,
        p: &ProviderFacts,
        account: &str,
        configured: bool,
    ) -> CredentialStatus {
        let mut status = self.status_value(provider, account, configured);
        status.model_provider = p.id.clone();
        if account.is_empty() {
            status.reference.clear();
        }
        status
    }
    /// Shape check: the account must be `<credential prefix><uuid>`.
    fn account_shape(account: &str) -> Option<(&str, &str)> {
        if account.len() < 37 {
            return None;
        }
        let split = account.len() - 36;
        let (prefix, uuid) = account.split_at(split);
        uuid::Uuid::parse_str(uuid)
            .is_ok()
            .then_some((prefix, uuid))
    }
    fn account_for_prefix(&self, prefix: &str, reference: &str) -> Result<String> {
        let account = self.reference_account(reference)?;
        require(
            Self::account_shape(&account).is_some_and(|(found, _)| found == prefix),
            "凭据引用不属于所选模型服务商",
        )?;
        Ok(account)
    }
    fn model_account(&self, facts: &ProviderFacts, reference: &str) -> Result<String> {
        self.account_for_prefix(&facts.credential_account, reference)
    }
    #[cfg(debug_assertions)]
    fn local_model_reference(&self, account: &str) -> String {
        format!("dotenv:{}:{account}", self.service)
    }
    pub fn validate_model_reference(&self, facts: &ProviderFacts, reference: &str) -> Result<()> {
        #[cfg(debug_assertions)]
        if dotenv_account(facts)
            .is_some_and(|account| reference == self.local_model_reference(account))
        {
            return Ok(());
        }
        self.model_account(facts, reference).map(|_| ())
    }
    pub(crate) fn read_model_reference(
        &self,
        facts: &ProviderFacts,
        reference: &str,
    ) -> Result<Vec<u8>> {
        #[cfg(debug_assertions)]
        if dotenv_account(facts)
            .is_some_and(|account| reference == self.local_model_reference(account))
        {
            return required_dotenv_key(dotenv_key(facts)?);
        }
        self.model_account(facts, reference)?;
        self.read_reference(reference)
    }
    /// Reads the key for a frozen model connection; the snapshot carries the
    /// provider's credential convention so no provider roster is needed here.
    pub fn read_connection_reference(
        &self,
        connection: &ModelConnection,
        reference: &str,
    ) -> Result<Vec<u8>> {
        require(
            !connection.credential_account.is_empty(),
            "此模型连接不使用凭据",
        )?;
        #[cfg(debug_assertions)]
        if reference == self.local_model_reference(&connection.credential_account) {
            if connection.kind == ProviderKind::LocalServer {
                connection.validate("credential-check", &Default::default())?;
                require(
                    connection.api_key_env == "OLLAMA_API_KEY"
                        && ollama_account(
                            connection.kind,
                            &connection.provider,
                            &connection.route,
                            &connection.endpoint,
                        ) == Some(connection.credential_account.as_str()),
                    "Ollama 默认凭据不适用于此连接",
                )?;
                return required_dotenv_key(local_env_credential(&["OLLAMA_API_KEY"])?);
            }
            require(
                connection.kind == ProviderKind::CloudSubscription
                    && connection.endpoint == connection.worker_endpoint,
                ".env 模型凭据只用于固定服务商端点",
            )?;
            return required_dotenv_key(local_model_key(
                &connection.api_key_env,
                &connection.endpoint,
            )?);
        }
        self.account_for_prefix(&connection.credential_account, reference)?;
        self.read_reference(reference)
    }
    pub fn verify_model_reference(&self, facts: &ProviderFacts, reference: &str) -> Result<()> {
        let mut key = self.read_model_reference(facts, reference)?;
        key.fill(0);
        Ok(())
    }
    pub(crate) fn read_reference(&self, reference: &str) -> Result<Vec<u8>> {
        let account = self.reference_account(reference)?;
        #[cfg(target_os = "macos")]
        {
            crate::credentials_macos::read(&self.service, &account)
        }
        #[cfg(target_os = "linux")]
        {
            let mut command = std::process::Command::new(secret_tool()?);
            command.args(["lookup", "service", &self.service, "account", &account]);
            let mut output =
                crate::process::capture_command(command, std::time::Duration::from_secs(15), None)
                    .map_err(|_| {
                        err(
                            "authentication_required",
                            "Secret Service 读取超时，请解锁桌面凭据库后重试",
                        )
                    })?;
            if output.code != 0 || output.truncated {
                return Err(err(
                    "authentication_required",
                    "Secret Service 凭据不可用，请检查桌面会话并重新保存密钥",
                ));
            }
            while output
                .stdout
                .last()
                .is_some_and(|b| *b == b'\n' || *b == b'\r')
            {
                output.stdout.pop();
            }
            require(!output.stdout.is_empty(), "模型服务商凭据为空")?;
            Ok(output.stdout)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = account;
            Err(err(
                "credential_store_unavailable",
                "当前系统没有受支持的凭据库",
            ))
        }
    }
    /// Only an explicit authorization action allows the vault to show system UI.
    pub fn authorize_interactively(&self, reference: &str) -> Result<()> {
        let account = self.reference_account(reference)?;
        #[cfg(target_os = "macos")]
        {
            crate::credentials_macos::authorize(&self.service, &account)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = account;
            self.verify_reference(reference)
        }
    }
    pub fn authorize_for_dataset(dataset: &Path, reference: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            if reference.starts_with("integration-secret:") {
                let vault = Self::new(dataset)?;
                let account = Self::integration_account(reference)?;
                return crate::credentials_macos::authorize(&vault.service, &account);
            }
        }
        Self::new(dataset)?.authorize_interactively(reference)
    }
    pub fn verify_reference(&self, reference: &str) -> Result<()> {
        let mut bytes = self.read_reference(reference)?;
        bytes.fill(0);
        Ok(())
    }
}
impl devdesk_core::credential_updates::CredentialCandidates for CredentialVault {
    fn ensure(
        &self,
        facts: &ProviderFacts,
        candidate_id: &str,
        secret: &str,
    ) -> Result<devdesk_core::credential_updates::CredentialCandidate> {
        let provider = Self::model_harness(facts)?;
        require(
            uuid::Uuid::parse_str(candidate_id).is_ok(),
            "凭据候选身份无效",
        )?;
        let account = format!("{}{candidate_id}", facts.credential_account);
        let reference = format!("{}:{account}", self.service);
        ensure_candidate_contents(
            secret,
            || self.candidate_secret(&account, &reference),
            || {
                self.write_model_candidate(facts, candidate_id, secret)
                    .map(|_| ())
            },
            || self.read_reference(&reference),
        )?;
        Ok(devdesk_core::credential_updates::CredentialCandidate {
            reference,
            status: serde_json::to_value(self.model_status_value(provider, facts, &account, true))
                .map_err(storage)?,
        })
    }
}

#[cfg(debug_assertions)]
fn required_dotenv_key(key: Option<String>) -> Result<Vec<u8>> {
    key.map(String::into_bytes)
        .ok_or_else(|| err("credentials_required", "当前 .env 中没有所选服务商的密钥"))
}

fn ensure_candidate_contents(
    secret: &str,
    lookup: impl FnOnce() -> Result<Option<Vec<u8>>>,
    write: impl FnOnce() -> Result<()>,
    read: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<()> {
    let mut stored = match lookup()? {
        Some(stored) => stored,
        None => {
            write()?;
            read()?
        }
    };
    let matches = stored == secret.as_bytes();
    stored.fill(0);
    require(matches, "凭据候选内容与原始意图不符，禁止覆盖")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn facts(id: &str, account: &str, requires_key: bool) -> ProviderFacts {
        serde_json::from_value(json!({
            "id": id, "label": id,
            "kind": if requires_key { "cloud_subscription" } else { "local_server" },
            "harness": "dsh", "endpoint": "https://provider.invalid",
            "route": id, "protocol": "openai-completions",
            "requires_key": requires_key, "credential_account": account
        }))
        .unwrap()
    }
    const KEYED: &[(&str, &str)] = &[
        ("deepseek", "deepseek-api-key-"),
        ("zai-coding-cn", "dsh-zai-coding-cn-api-key-"),
        ("minimax-cn", "dsh-minimax-cn-api-key-"),
    ];
    #[test]
    fn opaque_vault_references_are_dataset_scoped_and_never_accept_a_path() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = CredentialVault::new(a.path()).unwrap();
        let second = CredentialVault::new(b.path()).unwrap();
        let deepseek = facts("deepseek", "deepseek-api-key-", true);
        let unset = first.status_model_reference(&deepseek, None).unwrap();
        assert!(!unset.configured && unset.reference.is_empty());
        let reference = first
            .status_value(
                HarnessProvider::Dsh,
                &format!("deepseek-api-key-{}", id()),
                false,
            )
            .reference;
        assert!(first.reference_account(&reference).is_ok());
        assert!(second.reference_account(&reference).is_err());
        let copied = second
            .status_model_reference(&deepseek, Some(&reference))
            .unwrap();
        assert!(!copied.configured && copied.reference.is_empty());
        assert!(
            second
                .verify_model_reference(&deepseek, &reference)
                .is_err()
        );
        assert!(first.reference_account("/tmp/secret").is_err());
        assert!(
            first
                .reference_account(&format!("{}:deepseek-official-api-key", first.service))
                .is_err()
        );
    }
    #[test]
    fn provider_accounts_cannot_be_reused_across_providers_or_datasets() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = CredentialVault::new(a.path()).unwrap();
        let second = CredentialVault::new(b.path()).unwrap();
        for (provider, account) in KEYED {
            let p = facts(provider, account, true);
            let account = format!("{account}{}", id());
            let reference = format!("{}:{account}", first.service);
            assert!(first.validate_model_reference(&p, &reference).is_ok());
            assert!(second.validate_model_reference(&p, &reference).is_err());
            for (other, other_account) in KEYED {
                if other != provider {
                    assert!(
                        first
                            .validate_model_reference(
                                &facts(other, other_account, true),
                                &reference
                            )
                            .is_err()
                    );
                }
            }
        }
        let ollama = facts("ollama", "", false);
        let status = first.status_model_reference(&ollama, None).unwrap();
        assert!(status.available && status.configured && status.reference.is_empty());
        assert_eq!(status.auth_kind, "none");
        assert!(first.configure_model(&ollama, "FAKE_TEST_VALUE").is_err());
    }
    #[test]
    fn existing_candidates_are_verified_and_unknown_lookups_do_not_write() {
        ensure_candidate_contents(
            "test-key",
            || Ok(Some(b"test-key".to_vec())),
            || panic!("existing candidate overwritten"),
            || panic!("unexpected second read"),
        )
        .unwrap();
        assert!(
            ensure_candidate_contents(
                "test-key",
                || Ok(Some(b"another-key".to_vec())),
                || panic!("conflicting candidate overwritten"),
                || panic!("unexpected read")
            )
            .is_err()
        );
        assert_eq!(
            ensure_candidate_contents(
                "test-key",
                || Err(err("authentication_required", "test vault locked")),
                || panic!("unknown result treated as absence"),
                || panic!("unexpected read")
            )
            .unwrap_err()
            .code,
            "authentication_required"
        );
    }
    #[test]
    fn creation_requires_readback_and_a_lost_write_result_is_reconciled_before_retry() {
        assert!(
            ensure_candidate_contents(
                "test-key",
                || Ok(None),
                || Ok(()),
                || Ok(b"different".to_vec())
            )
            .is_err()
        );
        let stored = std::cell::Cell::new(false);
        assert_eq!(
            ensure_candidate_contents(
                "test-key",
                || Ok(None),
                || {
                    stored.set(true);
                    Err(err("needs_reconciliation", "test lost response"))
                },
                || panic!("unknown write result automatically read or retried")
            )
            .unwrap_err()
            .code,
            "needs_reconciliation"
        );
        assert!(stored.get());
        ensure_candidate_contents(
            "test-key",
            || Ok(Some(b"test-key".to_vec())),
            || panic!("unknown effect blindly resent"),
            || panic!("unexpected second read"),
        )
        .unwrap();
    }
}
