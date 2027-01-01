//! Runtime ports are assembled here; policy and durable receipts are core use cases.
use super::*;
impl Workspace {
    pub(super) fn runtime_preparation_status(&self) -> Value {
        let mut status = self.runtime_setup.status();
        if let Some(auth) = status["preparations"]
            .as_array_mut()
            .and_then(|rows| rows.iter_mut().find(|row| row["provider"] == "codex-auth"))
            && auth["status"] == "waiting"
            && self.codex_auth.local_status()["pending"] == false
        {
            // Project the current login state without retaining another terminal
            // flag that could race with a later login or another browser tab.
            auth["status"] = json!("ready");
            auth["message"] = json!("官方网页授权流程已结束");
        }
        status
    }
    pub(super) fn ensure_runtime(
        &self,
        provider: HarnessProvider,
        preferred: Option<&str>,
    ) -> Result<RuntimeInstallation> {
        ports::SessionResources::ensure_runtime(&self.session_resources(), provider, preferred)
    }
    pub(super) fn ensure_codex_auth(&self) -> Result<RuntimeInstallation> {
        self.runtime_setup.prepare_auth(&self.global)
    }
    /// The official CLI signs in from the same image that later runs the sessions.
    pub(super) fn claude_code_auth(&self, method: &str, params: &Value) -> Result<Value> {
        let field = |name: &str| {
            params[name]
                .as_str()
                .ok_or_else(|| err("invalid_params", format!("需要 {name}")))
        };
        match method {
            "claude_code.auth.status" => self.claude_auth.status(),
            "claude_code.auth.start" => {
                let harness = self
                    .global
                    .default_execution_harness(HarnessProvider::ClaudeCode)?;
                let runtime = self.materialize_harness(&self.configuration, &harness)?;
                self.claude_auth.start(claude_image(&runtime)?)
            }
            "claude_code.auth.submit" => {
                self.claude_auth.submit(field("login_id")?, field("code")?)
            }
            "claude_code.auth.cancel" => self.claude_auth.cancel(field("login_id")?),
            _ => Err(err("method_not_found", "未知 Claude Code 登录命令")),
        }
    }
    /// The newest prepared image of this platform. Reading a catalog never builds one.
    pub(super) fn claude_code_models(&self) -> Result<Value> {
        let installations = self.global.runtime_installations()?;
        let runtime = installations
            .iter()
            .rfind(|i| {
                i.key.provider == HarnessProvider::ClaudeCode
                    && i.key.arch == std::env::consts::ARCH
                    && permissions::validate_runtime_version(i).is_ok()
            })
            .ok_or_else(|| {
                err(
                    "runtime_image_unavailable",
                    "请先准备 Claude Code 执行镜像，再读取模型目录",
                )
            })?;
        claude_auth::models(claude_image(runtime)?)
    }
    /// The engine whose sandbox the image is built for. A named project has its own choice, also
    /// for a Harness of the shared catalog.
    pub(super) fn harness_to_prepare(
        &self,
        id: &str,
        project: Option<&str>,
    ) -> Result<(Arc<Engine>, ConfigurationRecord)> {
        let engine = match project {
            Some(project) => self.project_engine(Some(project))?,
            None => self.configuration.clone(),
        };
        let harness = engine
            .store
            .configuration_snapshot()?
            .state
            .configuration(id)?
            .clone();
        require(harness.r#type == "harness", "需要 Harness 修订")?;
        Ok((engine, harness))
    }
    pub(super) fn materialize_harness(
        &self,
        e: &Engine,
        record: &ConfigurationRecord,
    ) -> Result<RuntimeInstallation> {
        e.materialize_harness(&self.session_resources(), record)
    }
}

fn claude_image(runtime: &RuntimeInstallation) -> Result<&str> {
    match &runtime.artifact {
        RuntimeArtifact::DockerImage { image_id } => Ok(image_id),
        _ => Err(err("blocked", "Claude Code 登录需要本机执行镜像")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preparation_queries_clear_finished_logins_but_preserve_preparation_and_failures() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        for method in [
            "runtime.preparation_status",
            "codex.auth.preparation_status",
        ] {
            workspace.runtime_setup.auth_progress("请求官方授权地址");
            let status = workspace.dispatch(method, json!({})).unwrap();
            assert_eq!(status["preparations"][0]["status"], "preparing");

            workspace.runtime_setup.auth_login_result(&Ok(json!({})));
            let status = workspace.dispatch(method, json!({})).unwrap();
            assert_eq!(status["preparations"][0]["status"], "ready");
            assert_ne!(
                status["preparations"][0]["message"],
                "等待用户完成官方网页授权"
            );

            workspace
                .runtime_setup
                .auth_login_result(&Err(err("provider_failure", "获取官方授权地址失败")));
            let status = workspace.dispatch(method, json!({})).unwrap();
            assert_eq!(status["preparations"][0]["status"], "failed");
            assert_eq!(status["preparations"][0]["message"], "获取官方授权地址失败");
        }
    }
}
