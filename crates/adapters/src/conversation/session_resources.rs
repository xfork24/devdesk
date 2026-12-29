//! Serialize preparation per provider without holding database or project-selection locks.
use super::*;
use std::collections::BTreeMap;
use std::sync::RwLock;

#[derive(Default)]
pub struct RuntimePreparation {
    codex: Mutex<()>,
    dsh: Mutex<()>,
    pi: Mutex<()>,
    opencode: Mutex<()>,
    mcode: Mutex<()>,
    zcode: Mutex<()>,
    claude_code: Mutex<()>,
    auth: Mutex<()>,
    auth_cancel: std::sync::atomic::AtomicBool,
    status: RwLock<BTreeMap<String, Value>>,
}
impl RuntimePreparation {
    pub fn run<T>(&self, key: &str, work: impl FnOnce(&dyn Fn(&str)) -> Result<T>) -> Result<T> {
        let _guard = match key {
            "codex" => &self.codex,
            "dsh" => &self.dsh,
            "pi" => &self.pi,
            "opencode" => &self.opencode,
            "mcode" => &self.mcode,
            "zcode" => &self.zcode,
            "claude_code" => &self.claude_code,
            _ => &self.auth,
        }
        .lock()
        .map_err(|e| err("storage", e.to_string()))?;
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let progress = |message: &str| {
            self.status.write().unwrap().insert(
                key.into(),
                json!({"provider":key,"status":"preparing","message":message,"started":started}),
            );
        };
        progress("正在检查运行环境");
        let result = work(&progress);
        self.status.write().unwrap().insert(key.into(), match &result {
            Ok(_) => json!({"provider":key,"status":"ready","message":"运行环境已就绪","started":started}),
            Err(error) => json!({"provider":key,"status":"failed","message":error.message,"code":error.code,"started":started}),
        });
        result
    }
    pub fn status(&self) -> Value {
        json!({"preparations":self.status.read().unwrap().values().collect::<Vec<_>>()})
    }
}

pub struct SessionResourceAdapter<'a> {
    pub global: &'a GlobalStore,
    pub codex_auth: &'a codex_auth::CodexAuthentication,
    pub claude_auth: &'a claude_auth::ClaudeAuthentication,
    pub preparation: &'a RuntimePreparation,
}
impl RuntimePreparation {
    pub fn cancel_auth(&self) {
        self.auth_cancel
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn auth_cancelled(&self) -> bool {
        self.auth_cancel.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub fn auth_progress(&self, message: &str) {
        self.update_auth_status("preparing", message);
    }
    pub fn auth_login_result(&self, result: &Result<Value>) {
        match result {
            Ok(_) => self.update_auth_status("waiting", "等待用户完成官方网页授权"),
            Err(error) => self.update_auth_status("failed", &error.message),
        }
    }
    fn update_auth_status(&self, status: &str, message: &str) {
        let mut preparations = self.status.write().unwrap();
        let row = preparations.entry("codex-auth".into()).or_insert_with(|| {
            let started = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            json!({"provider":"codex-auth","started":started})
        });
        row["message"] = json!(message);
        row["status"] = json!(status);
    }
    pub fn prepare_auth(&self, global: &GlobalStore) -> Result<RuntimeInstallation> {
        self.run("codex-auth", |progress| {
            self.auth_cancel
                .store(false, std::sync::atomic::Ordering::SeqCst);
            global.prepare_codex_auth_cancellable(progress, &|| self.auth_cancelled())
        })
    }
}
impl ports::SessionResources for SessionResourceAdapter<'_> {
    fn shared_store(&self) -> &dyn ProjectStore {
        self.global
    }
    fn architecture(&self) -> String {
        std::env::consts::ARCH.into()
    }
    fn prepare_harness(
        &self,
        record: &ConfigurationRecord,
        resource: &ConfigurationRecord,
    ) -> Result<RuntimeInstallation> {
        let harness: HarnessDefinition = record.decode()?;
        let selected = crate::compose_execution_recipe(record, resource)?;
        require(
            selected.provider.as_str() == harness.provider,
            "执行安装的协议驱动不匹配",
        )?;
        self.preparation.run(harness.provider.as_str(), |progress| {
            self.global
                .prepare_execution_recipe(resource, &selected, progress)
        })
    }
    fn compose_recipe(
        &self,
        record: &ConfigurationRecord,
        resource: &ConfigurationRecord,
    ) -> Result<ExecutionRecipe> {
        crate::compose_execution_recipe(record, resource)
    }
    fn installations(&self) -> Result<Vec<RuntimeInstallation>> {
        self.global.runtime_installations()
    }
    fn ensure_runtime(
        &self,
        provider: HarnessProvider,
        preferred: Option<&str>,
    ) -> Result<RuntimeInstallation> {
        if let Some(id) = preferred {
            let runtime = self
                .global
                .runtime_installations()?
                .into_iter()
                .find(|r| {
                    r.id == id
                        && r.key.provider == provider
                        && r.key.os == "linux"
                        && matches!(r.artifact, RuntimeArtifact::DockerImage { .. })
                })
                .ok_or_else(|| err("blocked", "所选 Harness 安装不存在或平台不兼容"))?;
            let integrity = self.global.runtime_integrity(id)?;
            if !integrity.verified {
                return Err(err(
                    "runtime_image_unavailable",
                    format!(
                        "{}。请恢复固定镜像后重试，安装 {id} 不会自动替换",
                        integrity.reason
                    ),
                ));
            }
            return Ok(runtime);
        }
        self.preparation.run(provider.as_str(), |progress| {
            self.global.prepare_docker_runtime(provider, progress)
        })
    }
    fn runtime_verified(&self, id: &str) -> Result<bool> {
        Ok(self.global.runtime_integrity(id)?.verified)
    }
    fn installation_recipe(&self, i: &RuntimeInstallation) -> String {
        permissions::installation_recipe(i)
    }
    fn validate_installation(&self, i: &RuntimeInstallation) -> Result<()> {
        permissions::validate_runtime_version(i)?;
        if self.global.runtime_verification(i)?.is_none() {
            // A Host rebuild changes the driver digest, not the selected image.
            // Re-probe that exact installation without model inference or replacement.
            self.preparation.run(i.key.provider.as_str(), |progress| {
                progress("正在验证当前驱动与运行环境的协议");
                self.global.verify_runtime_protocol(i)
            })?;
        }
        self.global.require_runtime_verification(i)
    }
    fn verify_permissions(
        &self,
        s: &ProjectState,
        l: &VersionedPermissionLock,
        i: &RuntimeInstallation,
    ) -> Result<()> {
        permission_profiles::verify_permission_installation(s, l, i)
    }
    fn compile_permissions(
        &self,
        s: &ProjectState,
        l: &VersionedPermissionLock,
        scope: Option<ExecutionScope>,
    ) -> Result<ExecutionPermissions> {
        permission_profiles::compile_permission_profiles(s, l, scope)
    }
    fn adapter_identity(&self, p: HarnessProvider) -> String {
        harness::managed_adapter_identity(p)
    }
    fn credential_reference(
        &self,
        provider: HarnessProvider,
        connection: Option<&ModelConnection>,
        state: &ProjectState,
    ) -> Result<Option<String>> {
        match provider {
            HarnessProvider::Codex => self
                .codex_auth
                .credential_reference()
                .map(Some)
                .map_err(Error::technical_not_applied),
            HarnessProvider::ClaudeCode => self
                .claude_auth
                .credential_reference()
                .map(Some)
                .map_err(Error::technical_not_applied),
            HarnessProvider::Dsh
            | HarnessProvider::Pi
            | HarnessProvider::Opencode
            | HarnessProvider::Mcode
            | HarnessProvider::Zcode => {
                let c = connection.ok_or_else(|| err("invalid_configuration", "缺少模型连接"))?;
                let mut facts = state.provider_facts_any(&c.provider)?;
                require(facts.harness == provider.as_str(), "服务商归属其他 Harness")?;
                // The model can override the provider's default endpoint.
                facts.endpoint.clone_from(&c.endpoint);
                let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
                let status = vault.status_model_reference(
                    &facts,
                    self.global.model_credential_reference(&facts)?.as_deref(),
                )?;
                if status.auth_kind == "none" {
                    return Ok(None);
                }
                if !status.available {
                    return Err(err(
                        "credential_store_unavailable",
                        format!(
                            "无法访问系统凭据库（无法校验 {} 的「{}」凭据），请检查桌面会话或系统钥匙串授权后重试",
                            provider.as_str(),
                            facts.label
                        ),
                    )
                    .technical_not_applied());
                }
                if !status.configured {
                    return Err(err(
                        "credential_required",
                        format!(
                            "{} 尚未配置「{}」API 凭据（{}）；请前往「设置 → 模型服务商凭据」为 {} 配置后重试",
                            provider.as_str(),
                            facts.label,
                            facts.id,
                            provider.as_str()
                        ),
                    )
                    .technical_not_applied());
                }
                // No worker or provider call exists during binding validation.
                vault
                    .verify_model_reference(&facts, &status.reference)
                    .map_err(|error| error.technical_not_applied())?;
                Ok(Some(status.reference))
            }
        }
    }
    fn model_profile_digest(
        &self,
        provider: HarnessProvider,
        c: &ModelConnection,
        m: &str,
        credential_ref: Option<&str>,
    ) -> Result<String> {
        model_providers::bound_profile_digest(provider, c, m, credential_ref)
    }
    fn runtime_digest(&self, a: &Definition, b: &RuntimeBinding) -> Result<String> {
        runtime_digest(a, b)
    }
}
