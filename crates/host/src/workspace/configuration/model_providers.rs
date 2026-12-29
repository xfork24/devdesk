//! Model provider RPC surface: assembled from published provider sources, never a
//! compiled-in roster. Discovery I/O delegates to adapters.
use super::*;

fn dsh_catalog_route(provider: &ProviderFacts) -> Option<&'static str> {
    if provider.kind != ProviderKind::CloudSubscription {
        return None;
    }
    match provider.model_family() {
        "zai-coding-cn" => Some("zai-coding-cn"),
        "minimax-cn" => Some("minimax-cn"),
        _ => None,
    }
}

fn official_deepseek_catalog(provider: &ProviderFacts) -> bool {
    provider.kind == ProviderKind::CloudSubscription
        && provider.model_family() == "deepseek"
        && provider.endpoint == "https://api.deepseek.com"
        && provider.requires_key
}

impl Workspace {
    pub(crate) fn prepare_saved_credentials(&self, required: bool) -> Result<()> {
        let root = PathBuf::from(self.global.root());
        let handle = |result: Result<()>| match result {
            Err(error) if !required => {
                eprintln!("DevDesk: 启动凭据检查 · {error}");
                Ok(())
            }
            result => result,
        };
        handle(devdesk_core::prepare_extension_authentication(
            &root, required,
        ))?;
        handle((|| {
            let vault = credentials::CredentialVault::new(&root)?;
            for (_, provider) in self.model_provider_facts()? {
                if !provider.requires_key {
                    continue;
                }
                let result = (|| {
                    let saved = self.global.model_credential_reference(&provider)?;
                    let status = vault.status_model_reference(&provider, saved.as_deref())?;
                    let reference = if status.storage == "dotenv" {
                        status.reference
                    } else if let Some(saved) = saved {
                        saved
                    } else {
                        return Ok(());
                    };
                    let check = || vault.verify_model_reference(&provider, &reference);
                    match check() {
                        Err(error)
                            if cfg!(target_os = "macos")
                                && error.code == "authentication_required" =>
                        {
                            eprintln!(
                                "DevDesk: 请在 macOS 弹窗中授权 {} 的模型凭据（选择「始终允许」）。",
                                provider.label
                            );
                            vault
                                .authorize_interactively(&reference)
                                .and_then(|()| check())
                        }
                        result => result,
                    }
                })();
                handle(result.map_err(|mut error| {
                    error.message =
                        format!("{} 的模型凭据检查失败。{}", provider.label, error.message);
                    error
                }))?;
            }
            Ok(())
        })())
    }

    /// All published model providers as `(source reference, facts)` pairs, with
    /// catalog capacities attached when a harness covers them.
    pub(super) fn model_provider_facts(&self) -> Result<Vec<(Id, ProviderFacts)>> {
        let catalog = self.configuration.store.configuration_snapshot()?;
        let state = catalog.state.as_ref();
        let mut facts = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for r in state.governance.iter().filter(|r| {
            r.r#type == "model_provider"
                && template_record_current(state, r)
                && !devdesk_core::configuration_retired(state, r)
                && !state.governance.iter().any(|next| {
                    next.r#type == r.r#type
                        && next.definition_id == r.definition_id
                        && next.version > r.version
                })
        }) {
            let mut p: ProviderFacts = r.decode()?;
            if seen.insert(p.id.clone()) && p.models.is_empty() {
                for h in state
                    .governance
                    .iter()
                    .filter(|h| h.r#type == "harness" && template_record_current(state, h))
                {
                    if let Ok(covered) = state.provider_facts(h, &p.id)
                        && !covered.models.is_empty()
                    {
                        p.models = covered.models;
                        break;
                    }
                }
            }
            facts.push((r.id.clone(), p));
        }
        Ok(facts)
    }

    fn selected_provider(&self, params: &Value) -> Result<ProviderFacts> {
        self.selected_provider_record(params)
            .map(|(_, provider)| provider)
    }
    fn selected_provider_record(&self, params: &Value) -> Result<(Id, ProviderFacts)> {
        let id = match params.get("model_provider") {
            None => "deepseek",
            Some(Value::String(p)) => p,
            _ => return Err(err("invalid_params", "model_provider 必须为服务商标识")),
        };
        let (reference, mut facts) = self
            .model_provider_facts()?
            .into_iter()
            .find(|(_, p)| p.id == id)
            .ok_or_else(|| err("unsupported_model_provider", "未知模型服务商"))?;
        if facts.kind == ProviderKind::LocalServer
            && let Some(endpoint) = params.get("endpoint")
        {
            let endpoint = endpoint
                .as_str()
                .ok_or_else(|| err("invalid_params", "endpoint 必须为服务地址字符串"))?;
            facts.endpoint = ollama_endpoint(endpoint)?.0;
        }
        Ok((reference, facts))
    }

    fn model_catalog_credential(
        &self,
        provider: &ProviderFacts,
    ) -> Result<credentials::CredentialStatus> {
        let reference = self.global.model_credential_reference(provider)?;
        let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
        vault.status_model_reference(provider, reference.as_deref())
    }
}

impl Workspace {
    pub(super) fn model_provider_api(&self, method: &str, params: &Value) -> Option<Result<Value>> {
        if !matches!(
            method,
            "query.model_providers"
                | "query.model_catalog_identity"
                | "models.list"
                | "credentials.status"
                | "credentials.check"
                | "credentials.authorize"
        ) {
            return None;
        }
        Some((|| {
            let allowed: &[&str] = match method {
                "query.model_providers" => &["project_id"],
                "models.list" | "query.model_catalog_identity" => {
                    &["project_id", "model_provider", "endpoint"]
                }
                _ => &["project_id", "provider", "model_provider"],
            };
            require(
                params
                    .as_object()
                    .is_some_and(|p| p.keys().all(|k| allowed.contains(&k.as_str()))),
                "模型服务商请求包含未知字段",
            )?;
            if method == "query.model_providers" {
                let providers: Vec<_> = self
                    .model_provider_facts()?
                    .into_iter()
                    .map(|(reference, p)| {
                        json!({
                            "id": p.id, "reference": reference, "label": p.label,
                            "kind": p.kind, "harness": p.harness, "route": p.route,
                            "model_family": p.model_family(),
                            "protocol": p.protocol, "endpoint": p.endpoint,
                            "auth_kind": if p.kind == ProviderKind::OAuthManaged { "oauth" }
                                else if p.requires_key { "api_key" } else { "none" },
                            "models": p.models,
                            "catalog_authority": if official_deepseek_catalog(&p) { Some("provider_endpoint") } else { dsh_catalog_route(&p).map(|_| "dsh_runtime") },
                        })
                    })
                    .collect();
                return Ok(json!({"providers": providers}));
            }
            if method == "query.model_catalog_identity" {
                let provider = params["model_provider"].as_str().unwrap_or("openai");
                let (account, available, facts) = if provider == "openai" {
                    let account = self.codex_auth.catalog_account_identity()?;
                    (json!(account), account.is_some(), Value::Null)
                } else {
                    let p = self.selected_provider(params)?;
                    if p.harness == HarnessProvider::ClaudeCode.as_str() {
                        (
                            json!(self.claude_auth.catalog_account_identity()?),
                            true,
                            json!(p),
                        )
                    } else if p.kind == ProviderKind::LocalServer || official_deepseek_catalog(&p) {
                        let status = self.model_catalog_credential(&p)?;
                        (
                            json!(status.reference),
                            status.configured && status.available,
                            json!(p),
                        )
                    } else {
                        (Value::Null, true, json!(p))
                    }
                };
                let snapshot = self.configuration.store.configuration_snapshot()?;
                let harnesses: Vec<_> = snapshot
                    .state
                    .governance
                    .iter()
                    .filter(|r| {
                        r.r#type == "harness" && template_record_current(&snapshot.state, r)
                    })
                    .map(|r| (&r.id, &r.content_hash))
                    .collect();
                let installations = self.global.runtime_installations()?;
                let installation = installations.iter().find(|i| i.key.provider == HarnessProvider::Codex && i.key.os == std::env::consts::OS && i.key.arch == std::env::consts::ARCH && snapshot.state.governance.iter().any(|r| r.r#type=="harness" && r.data["provider"]=="codex" && r.data["runtime_version"]==i.key.version && template_record_current(&snapshot.state,r)) && matches!(&i.artifact,RuntimeArtifact::Executable{canonical_path,..} if Path::new(canonical_path).is_file()));
                let available = available && (provider != "openai" || installation.is_some());
                let identity = configuration_hash(&(
                    "model-catalog/v1",
                    &self.catalog_instance,
                    provider,
                    &params["endpoint"],
                    account,
                    facts,
                    harnesses,
                    &installations,
                ));
                return Ok(
                    json!({"identity":identity,"available":available,"installation_id":installation.map(|i|&i.id)}),
                );
            }
            let (provider_ref, p) = self.selected_provider_record(params)?;
            if method == "models.list" {
                return if p.kind == ProviderKind::LocalServer {
                    let vault = credentials::CredentialVault::new(Path::new(&self.global.root()))?;
                    let mut catalog =
                        devdesk_adapters::model_providers::discover_ollama_catalog(&vault, &p)?;
                    catalog["provider"] = json!(p.id);
                    Ok(catalog)
                } else {
                    require(
                        params.get("endpoint").is_none(),
                        "云服务商目录不接受自定义端点",
                    )?;
                    if p.harness == HarnessProvider::ClaudeCode.as_str() {
                        let mut catalog = self.claude_code_models()?;
                        catalog["provider"] = json!(p.id);
                        return Ok(catalog);
                    }
                    if official_deepseek_catalog(&p) {
                        let status = self.model_catalog_credential(&p)?;
                        if !status.configured || !status.available {
                            return Err(err(
                                "authentication_required",
                                "请先配置并授权 DeepSeek API key，再读取账号模型目录",
                            ));
                        }
                        return devdesk_adapters::model_providers::discover_deepseek_models(
                            self.global.as_ref(),
                            &p,
                            &status.reference,
                        );
                    }
                    if let Some(route) = dsh_catalog_route(&p) {
                        return devdesk_adapters::model_providers::discover_dsh_models(
                            self.global.as_ref(),
                            &p,
                            route,
                        );
                    }
                    Ok(
                        json!({"provider":p.id,"source":"pinned_catalog","inference_verified":false,"models":p.models}),
                    )
                };
            }
            if let Some(h) = params.get("provider") {
                require(
                    h.as_str() == Some(p.harness.as_str()),
                    "所选服务商归属其他 Harness",
                )?;
            }
            let root = PathBuf::from(self.global.root());
            let vault = credentials::CredentialVault::new(&root)?;
            let key = devdesk_core::credential_updates::binding_key(&p.harness, &p.id);
            let binding = self
                .global
                .read_resources(std::slice::from_ref(&key))?
                .into_iter()
                .next()
                .ok_or_else(|| err("storage", "缺少凭据引用读取结果"))?;
            let status =
                vault.status_model_reference(&p, binding.value.as_ref().and_then(Value::as_str))?;
            if method == "credentials.status" {
                let mut result = json!(status);
                result["credential_version"] = json!({"resource":key,"revision":binding.revision});
                result["provider_ref"] = json!(provider_ref);
                return Ok(result);
            }
            require(
                status.auth_kind == "api_key",
                "Ollama 免密连接请检查模型服务，无需授权凭据",
            )?;
            require(status.configured, "请先保存所选服务商凭据")?;
            vault.validate_model_reference(&p, &status.reference)?;
            if method == "credentials.authorize" && status.storage != "dotenv" {
                vault.authorize_interactively(&status.reference)?;
            }
            vault.verify_model_reference(&p, &status.reference)?;
            Ok(
                json!({"authorized":true,"model_provider":p.id,"storage":status.storage,"inference_verified":false}),
            )
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_publication_admission_rejects_missing_or_stale_guards_before_vault_io() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        assert_eq!(workspace.dispatch("credentials.configure",json!({"provider":"dsh","model_provider":"minimax-cn","api_key":"dummy-test-key"})).unwrap_err().code,"precondition_required");
        let provider = workspace
            .model_provider_facts()
            .unwrap()
            .into_iter()
            .find(|(_, provider)| provider.id == "minimax-cn")
            .unwrap()
            .0;
        assert_eq!(workspace.dispatch("credentials.configure",json!({"command_id":"stale-credential","expected_revision":100,"provider":"dsh","model_provider":"minimax-cn","provider_ref":provider,"api_key":"dummy-test-key"})).unwrap_err().code,"revision_conflict");
    }
    #[test]
    fn catalog_configuration_and_keyless_status_do_not_start_a_model() {
        let root = tempfile::tempdir().unwrap();
        let w = Workspace::open(root.path()).unwrap();
        let catalog = w.dispatch("query.model_providers", json!({})).unwrap();
        let providers = catalog["providers"].as_array().unwrap();
        for (harness, model_provider) in
            [("codex", "openai"), ("dsh", "ollama"), ("pi", "pi-ollama")]
        {
            assert!(
                providers
                    .iter()
                    .any(|row| row["harness"] == harness && row["id"] == model_provider)
            );
        }
        for model_provider in ["ollama", "pi-ollama"] {
            let status = w
                .dispatch(
                    "credentials.status",
                    json!({"model_provider":model_provider}),
                )
                .unwrap();
            assert_eq!(status["auth_kind"], "none");
            assert_eq!(status["available"], true);
            assert_eq!(status["reference"], "");
        }
        for params in [
            json!({"model_provider":"unknown"}),
            json!({"model_provider":7}),
            json!({"model_provider":"ollama","endpoint":7}),
            json!({"model_provider":"minimax-cn","endpoint":"https://other.invalid"}),
        ] {
            assert!(w.dispatch("models.list", params).is_err());
        }
        let models = w
            .dispatch("models.list", json!({"model_provider":"openai"}))
            .unwrap();
        assert_eq!(models["inference_verified"], false);
        assert_eq!(models["source"], "pinned_catalog");
        let create = |method: &str, data: Value| {
            w.dispatch(
                method,
                json!({"command_id":id(),"payload":if method == "capability.create" { data } else { json!({"name":"provider test","data":data}) }}),
            )
        };
        let model=create("model.create",json!({"provider":"ollama","model":"fixture-local","context_window":32768,"max_output_tokens":4096})).unwrap();
        assert!(create("capability.create",json!({"name":"rejected","scope":"global","model_ref":model["id"],"harness_ref":DEFAULT_HARNESS_ID,"tools":[DEFAULT_NATIVE_TOOL_ID],"skills":[],"data":{}})).is_err());
        create("capability.create",json!({"name":"accepted","scope":"global","model_ref":model["id"],"harness_ref":"builtin-harness-dsh-multi-provider:3","tools":[DEFAULT_DSH_NATIVE_TOOL_ID],"skills":[],"data":{}})).unwrap();
        assert!(
            w.dispatch("query.runtime_installations", json!({}))
                .unwrap()["installations"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let ollama = w
            .model_provider_facts()
            .unwrap()
            .into_iter()
            .find(|(_, p)| p.id == "ollama")
            .map(|(_, p)| p)
            .unwrap();
        assert!(
            w.global
                .model_credential_reference(&ollama)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn provider_catalog_selects_latest_revision_while_harness_keeps_its_pin() {
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(root.path()).unwrap();
        let state = workspace.configuration.store.snapshot().unwrap();
        let old = state
            .governance
            .iter()
            .find(|r| r.r#type == "model_provider" && r.data["id"] == "openai")
            .unwrap();
        let mut data = old.data.clone();
        data["label"] = json!("Revised provider label");
        let revised = workspace.dispatch("model_provider.revise", json!({"command_id":id(),"target":old.id,"expected_revision":old.revision,"payload":{"data":data}})).unwrap();
        let catalog = workspace
            .dispatch("query.model_providers", json!({}))
            .unwrap();
        let providers: Vec<_> = catalog["providers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["id"] == "openai")
            .collect();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0]["reference"], revised["id"]);
        assert_eq!(providers[0]["label"], "Revised provider label");
        let current = workspace.configuration.store.snapshot().unwrap();
        let harness = current.configuration(DEFAULT_HARNESS_ID).unwrap();
        assert_eq!(
            current.provider_facts(harness, "openai").unwrap().label,
            old.data["label"].as_str().unwrap()
        );
    }

    #[test]
    #[cfg(all(debug_assertions, unix))]
    fn ollama_defaults_are_bound_per_connector_and_only_for_trusted_model_endpoints() {
        use devdesk_core::ports::SessionResources;
        use std::os::unix::fs::PermissionsExt;
        // A child process keeps the synthetic dotenv isolated from concurrent tests.
        const CHILD: &str = "DEVDESK_OLLAMA_FIXTURE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600)).unwrap();
            std::fs::write(file.path(), "Ollama-API-Key=fixture-ollama-key\n").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, "1")
                .env("DEVDESK_ENV_FILE", file.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(root.path()).unwrap();
        let resources = workspace.session_resources();
        let vault = credentials::CredentialVault::new(Path::new(&workspace.global.root())).unwrap();
        let snapshot = workspace
            .configuration
            .store
            .configuration_snapshot()
            .unwrap();
        let mut refs = std::collections::BTreeSet::new();
        for (harness, provider) in [
            (HarnessProvider::Dsh, "ollama"),
            (HarnessProvider::Pi, "pi-ollama"),
            (HarnessProvider::Opencode, "opencode-ollama"),
        ] {
            let facts = snapshot.state.provider_facts_any(provider).unwrap();
            let model: ModelDefinition = serde_json::from_value(json!({
                "provider":"ollama", "model":"fixture-local", "context_window":32768, "max_output_tokens":4096
            })).unwrap();
            let source = resolve_model_connection(&model, &facts).unwrap().unwrap();
            let reference = resources
                .credential_reference(harness, Some(&source), &snapshot.state)
                .unwrap()
                .unwrap();
            assert!(refs.insert(reference.clone()));
            let digest = resources
                .model_profile_digest(harness, &source, &model.model, Some(&reference))
                .unwrap();
            assert_ne!(
                digest,
                resources
                    .model_profile_digest(harness, &source, &model.model, None)
                    .unwrap()
            );
            let mut binding: RuntimeBinding = serde_json::from_value(json!({
                "installation":{"id":id(),"key":{"provider":harness,"version":"fixture","os":"linux","arch":"aarch64"},
                    "artifact":{"kind":"docker_image","image_id":format!("sha256:{}", "a".repeat(64))},"source":"fixture","license":"MIT"},
                "adapter_version":"fixture","model":model.model,"tool_policy":"read_only","work_type":"discussion",
                "configuration_digest":"fixture","model_connection":source,"model_profile_digest":digest,"credential_ref":reference
            })).unwrap();
            let mut worker =
                devdesk_adapters::model_providers::binding_model_connection(&binding).unwrap();
            assert_eq!(worker.api_key_env, "OLLAMA_API_KEY");
            assert_eq!(
                vault
                    .read_connection_reference(&worker, &reference)
                    .unwrap(),
                b"fixture-ollama-key"
            );
            binding.credential_ref = None;
            assert!(devdesk_adapters::model_providers::binding_model_connection(&binding).is_err());
            worker.worker_endpoint = "https://other.invalid/v1".into();
            assert!(
                vault
                    .read_connection_reference(&worker, &reference)
                    .is_err()
            );
            let other = ModelDefinition {
                endpoint: Some("http://192.168.1.10:11434".into()),
                ..model
            };
            let custom = resolve_model_connection(&other, &facts).unwrap().unwrap();
            assert_eq!(
                resources
                    .credential_reference(harness, Some(&custom), &snapshot.state)
                    .unwrap(),
                None
            );
        }
    }

    #[test]
    fn ollama_service_address_is_persisted_and_explicit_models_freeze_the_same_route() {
        let root = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(root.path()).unwrap();
        let before = workspace
            .configuration
            .store
            .configuration_snapshot()
            .unwrap();
        let provider = before
            .state
            .governance
            .iter()
            .find(|record| record.r#type == "model_provider" && record.data["id"] == "ollama")
            .unwrap();
        let address = "http://192.168.1.10:11435";
        let mut data = provider.data.clone();
        data["endpoint"] = json!(address);
        let saved = workspace
            .dispatch(
                "model_provider.revise",
                json!({
                    "command_id":id(),"target":provider.id,"expected_revision":provider.revision,
                    "payload":{"data":data}
                }),
            )
            .unwrap();
        let providers = workspace
            .dispatch("query.model_providers", json!({}))
            .unwrap();
        let current = providers["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["id"] == "ollama")
            .unwrap();
        assert_eq!(current["reference"], saved["id"]);
        assert_eq!(current["endpoint"], address);
        let model = workspace
            .dispatch(
                "model.create",
                json!({
                    "command_id":id(),"payload":{"name":"Local route fixture","data":{
                        "provider":"ollama","endpoint":address,"model":"fixture-local",
                        "context_window":32768,"max_output_tokens":4096
                    }}
                }),
            )
            .unwrap();
        let catalog = workspace
            .configuration
            .store
            .configuration_snapshot()
            .unwrap();
        let harness = catalog
            .state
            .configuration("builtin-harness-dsh-multi-provider:3")
            .unwrap();
        assert_ne!(
            catalog
                .state
                .provider_facts(harness, "ollama")
                .unwrap()
                .endpoint,
            address
        );
        let definition: ModelDefinition = catalog
            .state
            .configuration(model["id"].as_str().unwrap())
            .unwrap()
            .decode()
            .unwrap();
        let connection = catalog
            .state
            .resolve_model_connection(&definition, harness)
            .unwrap()
            .unwrap();
        assert_eq!(connection.endpoint, format!("{address}/v1"));
        assert_eq!(connection.worker_endpoint, format!("{address}/v1"));
        assert_eq!(definition.endpoint.as_deref(), Some(address));
        assert!(workspace.global.runtime_installations().unwrap().is_empty());
    }

    #[test]
    fn removed_agent_diagnostics_have_no_dispatch_or_runtime_side_effects() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":id(),"payload":{"title":"Agent source editing"}}),
            )
            .unwrap();
        let engine = w.project_engine(project["id"].as_str()).unwrap();
        let before = engine.store.snapshot().unwrap();
        for method in ["agent.connection.check", "agent.model.verify"] {
            let params = json!({"project_id":project["id"],"agent_revision_id":default_configured_agent_id("analyst")});
            assert!(w.model_provider_api(method, &params).is_none());
            assert!(w.dispatch(method, params.clone()).is_err());
            let mut command = params;
            command["command_id"] = json!(id());
            command["payload"] = json!({});
            assert_eq!(
                w.dispatch(method, command).unwrap_err().code,
                "method_not_found"
            );
        }
        let after = engine.store.snapshot().unwrap();
        assert_eq!(after.sessions.len(), before.sessions.len());
        assert_eq!(after.turns.len(), before.turns.len());
        assert!(w.global.runtime_installations().unwrap().is_empty());
    }
}
