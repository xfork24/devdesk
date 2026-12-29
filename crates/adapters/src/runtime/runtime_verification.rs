//! Observations are bound to the actual artifact, driver and permission assets.
//! Initialization probes make no model calls and do not certify inference or tool execution.
use super::*;
use std::process::Command;
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl GlobalStore {
    fn verification_key(&self, installation: &RuntimeInstallation) -> Result<String> {
        configuration_digest(&json!({"artifact":installation.artifact,"recipe":installation.recipe_digest,
            "driver":harness::managed_adapter_identity(installation.key.provider),"assets":permissions::asset_digests()}))
            .map(|digest| format!("runtime.verification.{digest}"))
    }
    pub fn runtime_verification(
        &self,
        installation: &RuntimeInstallation,
    ) -> Result<Option<Value>> {
        catalog::setting(
            &*self.connection.lock().map_err(storage)?,
            &self.verification_key(installation)?,
        )
    }
    pub fn require_runtime_verification(&self, installation: &RuntimeInstallation) -> Result<()> {
        require(
            self.runtime_integrity(&installation.id)?.verified,
            "实际运行产物已漂移",
        )?;
        require(
            self.runtime_verification(installation)?
                .is_some_and(|v| v["status"] == "verified"),
            "实际执行安装尚未通过当前驱动/权限资产的协议验证，请重新准备",
        )
    }
    pub fn verify_runtime_protocol(&self, installation: &RuntimeInstallation) -> Result<Value> {
        permissions::validate_runtime_version(installation)?;
        require(
            self.runtime_integrity(&installation.id)?.verified,
            "镜像不可用",
        )?;
        if let Some(report) = self.runtime_verification(installation)?
            && report["status"] == "verified"
        {
            return Ok(report);
        }
        let RuntimeArtifact::DockerImage { image_id } = &installation.artifact else {
            unreachable!()
        };
        let name = format!("devdesk-probe-{}", id());
        let mut command = Command::new("docker");
        command.arg("run");
        let _lease = crate::docker_lease::Lease::attach(&mut command, "protocol-probe")?;
        command.args([
            "--rm",
            "-i",
            "--name",
            &name,
            "--network",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--tmpfs",
            "/state:rw,mode=1777",
            "--tmpfs",
            "/tmp:rw,mode=1777",
            "--workdir",
            "/tmp",
            "--env",
            "CODEX_HOME=/state/codex",
            "--env",
            "HOME=/state",
            "--entrypoint",
            "/bin/sh",
            image_id,
        ]);
        match installation.key.provider {
            HarnessProvider::Codex => {
                command.args(["-c", "mkdir -p /state/codex && exec codex app-server"]);
            }
            HarnessProvider::Dsh => {
                command.args(["-c", "exec dsh --profile sdk"]);
            }
            HarnessProvider::Opencode => {
                command.args(["-c", "export OPENCODE_DISABLE_MODELS_FETCH=1 OPENCODE_DISABLE_PROJECT_CONFIG=1 OPENCODE_DISABLE_AUTOUPDATE=1; exec opencode acp"]);
            }
            HarnessProvider::Mcode => {
                command.args(["-c", "export MINIMAX_DATA_DIR=/state/mcode CI=1 NO_UPDATE_NOTIFIER=1; exec mcode acp"]);
            }
            HarnessProvider::Zcode => {
                command.args([
                    "-c",
                    "exec node --input-type=module -e \"$1\" -- --probe",
                    "zcode-probe",
                    std::str::from_utf8(permissions::ZCODE_BRIDGE).map_err(storage)?,
                ]);
            }
            HarnessProvider::ClaudeCode => {
                command.args(["-c", "exec claude -p --input-format stream-json --output-format stream-json --verbose --permission-prompt-tool stdio --setting-sources \"\" --strict-mcp-config --disable-slash-commands"]);
            }
            HarnessProvider::Pi => {
                command.args(["-c", "export PI_CODING_AGENT_DIR=/state/pi PI_OFFLINE=1 PI_TELEMETRY=0 PI_SKIP_VERSION_CHECK=1; exec pi --mode rpc -ne --no-approve --no-mcp"]);
            }
        }
        let mut wire = jsonl::JsonlProcess::spawn(command)?;
        let observations = match installation.key.provider {
            HarnessProvider::Codex => {
                wire.initialize_codex()?;
                let result = wire.request("thread/start",json!({"cwd":"/tmp","approvalPolicy":"never","sandbox":"read-only",
                    "dynamicTools":[{"type":"function","name":"devdesk_probe","description":"Registration probe; never invoked","inputSchema":{"type":"object","properties":{}}}]}))?;
                require(
                    result["thread"]["id"].as_str().is_some(),
                    "执行安装未返回有效 thread 身份",
                )?;
                vec!["initialize", "thread/start", "dynamic-tool-registration"]
            }
            HarnessProvider::Dsh => {
                wire.rpc2();
                let catalog = self.configuration_snapshot()?;
                let route = catalog
                    .records("model_provider")
                    .filter_map(|r| r.decode::<ProviderFacts>().ok())
                    .find(|facts| {
                        facts.harness == installation.key.provider.as_str() && facts.native
                    })
                    .ok_or_else(|| {
                        err(
                            "configuration_required",
                            "协议验证需要已声明的原生服务商路由",
                        )
                    })?;
                wire.request_at_startup(
                    "initialize",
                    json!({"cwd":"/tmp","provider":route.route,"model":"probe-no-inference","maxTokens":route.min_output_request,
                        "approvalRequests":true,"capabilities":{"userQuestions":true}}),
                    harness::DSH_STARTUP_TIMEOUT,
                ).map_err(|error| {
                    if error.code == "needs_reconciliation" {
                        err("provider_unavailable", error.message).technical_not_applied()
                    } else {
                        error
                    }
                })?;
                vec!["initialize"]
            }
            HarnessProvider::Opencode | HarnessProvider::Mcode | HarnessProvider::Zcode => {
                let capabilities = harness::acp::handshake(&mut wire)?;
                require(
                    capabilities["mcpCapabilities"]["http"] == true
                        && (capabilities["sessionCapabilities"].get("resume").is_some()
                            || capabilities["loadSession"] == true),
                    "固定 ACP 安装缺少 HTTP MCP 或恢复能力",
                )?;
                vec![
                    "initialize",
                    "acp-http-mcp-capability",
                    "acp-resume-capability",
                ]
            }
            HarnessProvider::ClaudeCode => {
                harness::claude::catalog(&mut wire)?;
                vec!["initialize", "sdk-mcp-registration"]
            }
            HarnessProvider::Pi => {
                let state = wire.pi_initial_state()?;
                require(state["sessionId"].is_string(), "pi 探针没有返回会话身份")?;
                vec!["get_state"]
            }
        };
        drop(wire);
        let report = json!({"status":"verified","installation_id":installation.id,"artifact":installation.artifact,
            "recipe_digest":installation.recipe_digest,"driver":harness::managed_adapter_identity(installation.key.provider),
            "permission_assets":permissions::asset_digests(),"observations":observations,
            "inference_verified":false,"tool_execution_verified":false,"verified_at":now()});
        catalog::put_setting(
            &*self.connection.lock().map_err(storage)?,
            &self.verification_key(installation)?,
            &report,
        )?;
        Ok(report)
    }
    pub fn runtime_preparation_records(&self) -> Result<Vec<Value>> {
        let conn = self.connection.lock().map_err(storage)?;
        let mut statement = conn
            .prepare(
                "SELECT value FROM settings WHERE key LIKE 'runtime.preparation.%' ORDER BY key",
            )
            .map_err(storage)?;
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .map(|row| serde_json::from_str(&row.map_err(storage)?).map_err(storage))
            .collect()
    }
    pub fn cancel_runtime_preparation(&self, digest: &str) -> Result<Value> {
        require(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "需要完整配方摘要",
        )?;
        let conn = self.connection.lock().map_err(storage)?;
        let key = format!("runtime.preparation.{digest}");
        let mut value =
            catalog::setting(&conn, &key)?.ok_or_else(|| err("not_found", "准备意图不存在"))?;
        require(value["status"] == "preparing", "只有在途准备可以请求取消")?;
        value["cancel_requested"] = json!(true);
        catalog::put_setting(&conn, &key, &value)?;
        Ok(value)
    }
    pub(crate) fn preparation_checkpoint(&self, digest: &str) -> Result<()> {
        let conn = self.connection.lock().map_err(storage)?;
        let key = format!("runtime.preparation.{digest}");
        let value = catalog::setting(&conn, &key)?;
        require(
            !value.is_some_and(|v| v["cancel_requested"] == true),
            "执行安装准备已请求取消；不采用构建结果",
        )
    }
    pub(crate) fn preparation_intent(
        &self,
        source: &ConfigurationRecord,
        digest: &str,
        provider: HarnessProvider,
        status: &str,
        result: Option<&Value>,
    ) -> Result<()> {
        let conn = self.connection.lock().map_err(storage)?;
        let key = format!("runtime.preparation.{digest}");
        if status == "preparing"
            && result.is_none()
            && let Some(previous) = catalog::setting(&conn, &key)?
        {
            // On restart the result of the old build is unknown. A recovery request
            // inspects its content-addressed tag before deciding whether to rebuild.
            require(
                previous["status"] != "preparing",
                "准备结果未知；先核对原意图，不能直接重发构建",
            )?;
        }
        catalog::put_setting(
            &conn,
            &key,
            &json!({"source_ref":source.id,"provider":provider,"recipe_digest":digest,"status":status,"result":result,"updated_at":now()}),
        )
    }
    pub fn preparation_provider(&self, digest: &str) -> Result<String> {
        self.runtime_preparation_records()?
            .iter()
            .find(|r| r["recipe_digest"] == digest)
            .and_then(|r| r["provider"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| err("not_found", "准备意图不存在"))
    }
    pub fn reconcile_runtime_preparation(&self, digest: &str) -> Result<Value> {
        require(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "需要完整配方摘要",
        )?;
        let conn = self.connection.lock().map_err(storage)?;
        let key = format!("runtime.preparation.{digest}");
        let mut value =
            catalog::setting(&conn, &key)?.ok_or_else(|| err("not_found", "准备意图不存在"))?;
        require(value["status"] == "preparing", "只核对未知/在途准备")?;
        // Caller is serialized with preparation by RuntimePreparation.run. The next
        // attempt first inspects the immutable tag and reuses a completed image.
        value["status"] = json!("reconciled");
        value["cancel_requested"] = json!(false);
        catalog::put_setting(&conn, &key, &value)?;
        Ok(value)
    }
}
