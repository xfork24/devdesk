//! Deterministic Host-supplied model route configuration. Profiles contain references, never key values.
//! Routing authority was frozen at bind time against the Harness catalog; here the
//! frozen snapshot only re-validates itself (content, never runtime version strings).
use super::*;

pub fn binding_model_connection(binding: &RuntimeBinding) -> Result<ModelConnection> {
    let provider = binding.installation.key.provider;
    require(
        provider.traits().host_model_route,
        "此 Harness 不使用 Host 模型路由",
    )?;
    let parameters = binding.effective_model_parameters();
    let Some(connection) = &binding.model_connection else {
        return Err(err(
            "invalid_configuration",
            "运行绑定缺少冻结模型连接；请通过 Agent 配置重新解析",
        ));
    };
    connection.validate(&binding.model, parameters)?;
    require(
        binding.model_profile_digest.as_deref()
            == Some(model_profile_digest(provider, connection, &binding.model)?.as_str()),
        "冻结模型 profile 摘要不一致",
    )?;
    require(
        binding
            .agent_configuration
            .as_ref()
            .is_none_or(|a| a.model_provider == connection.provider),
        "Agent 服务商与模型连接不一致",
    )?;
    Ok(connection.clone())
}

pub fn model_profile_digest(
    provider: HarnessProvider,
    connection: &ModelConnection,
    model: &str,
) -> Result<String> {
    let patch = match provider {
        HarnessProvider::Dsh => dsh_model_patch(connection, model)?,
        HarnessProvider::Pi => pi_model_patch(connection, model)?,
        HarnessProvider::Opencode | HarnessProvider::Mcode | HarnessProvider::Zcode => {
            crate::harness::acp_setup::model_config(
                provider,
                connection,
                model,
                &connection.worker_endpoint,
            )?
            .0
            .to_string()
        }
        HarnessProvider::Codex => {
            return Err(err("invalid_configuration", "Codex 使用自身模型路由"));
        }
    };
    configuration_digest(&json!(patch))
}

pub fn pi_model_patch(connection: &ModelConnection, model: &str) -> Result<String> {
    pi_model_patch_at(connection, model, &connection.worker_endpoint)
}

pub(crate) fn pi_model_patch_at(
    connection: &ModelConnection,
    model: &str,
    worker_endpoint: &str,
) -> Result<String> {
    connection.validate(model, &Default::default())?;
    require(!connection.native, "pi 需要可核验的 Host 模型端点")?;
    let key = if connection.credential_account.is_empty() {
        "ollama".to_owned()
    } else {
        format!("${}", connection.api_key_env)
    };
    let mut route = json!({
        "baseUrl": worker_endpoint,
        "api": connection.protocol,
        "apiKey": key,
        "models": [{"id":model,"name":model,"contextWindow":connection.context_window,"maxTokens":connection.max_output_tokens}]
    });
    if connection.kind == ProviderKind::LocalServer {
        route["compat"] = json!({"supportsStore":false,"supportsDeveloperRole":false,"maxTokensField":"max_tokens","supportsStrictMode":false});
    }
    serde_json::to_string(&json!({"providers":{connection.route.clone():route}})).map_err(storage)
}

pub fn dsh_model_patch(connection: &ModelConnection, model: &str) -> Result<String> {
    dsh_model_patch_at(connection, model, &connection.worker_endpoint)
}

pub(crate) fn dsh_model_patch_at(
    connection: &ModelConnection,
    model: &str,
    worker_endpoint: &str,
) -> Result<String> {
    connection.validate(model, &Default::default())?;
    if connection.native {
        return Ok("\n- id: llm-pi-ai\n  disabled: true\n".into());
    }
    let mut route = json!({"api":connection.protocol,"baseURL":worker_endpoint,
        "models":[{"id":model,"contextWindow":connection.context_window,"maxTokens":connection.max_output_tokens}]});
    if !connection.api_key_env.is_empty() {
        route["apiKeyEnv"] = json!(connection.api_key_env);
    }
    if connection.kind == ProviderKind::LocalServer {
        // The OpenAI-compatible client requires an auth header even for an
        // unauthenticated local server. This is a public placeholder, not a
        // credential reference (an empty apiKeyEnv prevents DSH registration).
        if connection.api_key_env.is_empty() {
            route["headers"] = json!({"Authorization":"Bearer ollama"});
        }
        route["compat"] = json!({"supportsStore":false,"supportsDeveloperRole":false,"maxTokensField":"max_tokens","supportsStrictMode":false});
        route["models"][0]["reasoningEfforts"] = json!(false);
    }
    let config = json!({"providers":{connection.route.clone():route}});
    Ok(format!(
        "\n- id: llm-deepseek\n  disabled: true\n- id: llm-deepseek-account\n  disabled: true\n- id: llm-pi-ai\n  disabled: false\n  config: {}\n",
        serde_json::to_string(&config).map_err(storage)?
    ))
}

/// Read the local Ollama server without starting a model or requesting inference.
pub fn discover_ollama_models(endpoint: &str) -> Result<Value> {
    let (url, _, _) = ollama_endpoint(endpoint)?;
    let result = process::capture(
        "curl",
        &[
            "--silent".into(),
            "--show-error".into(),
            "--fail".into(),
            "--max-time".into(),
            "10".into(),
            "--max-redirs".into(),
            "0".into(),
            "--proto".into(),
            "=http,https".into(),
            "--noproxy".into(),
            "*".into(),
            "--url".into(),
            format!("{url}/models"),
        ],
        std::time::Duration::from_secs(12),
    )?;
    require(
        result.code == 0 && !result.truncated,
        "Ollama 模型目录不可达，请检查服务地址；此检查未验证容器访问或推理",
    )?;
    let body: Value = serde_json::from_slice(&result.stdout)
        .map_err(|_| err("model_catalog_invalid", "Ollama 返回了无效模型目录"))?;
    let models = body["data"]
        .as_array()
        .ok_or_else(|| err("model_catalog_invalid", "Ollama 目录缺少 data 数组"))?;
    require(models.len() <= 4096, "模型目录过大")?;
    let models: Vec<Value> = models
        .iter()
        .filter_map(|row| row["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= 160 && !id.chars().any(char::is_control))
        .map(|id| json!({"id":id}))
        .collect();
    Ok(
        json!({"provider":"ollama","source":"host_endpoint","inference_verified":false,"container_verified":false,"models":models}),
    )
}

/// Read the selected provider using the installed DSH catalog. The catalog
/// process has no project mounts and never creates a conversation or inference.
pub fn discover_dsh_models(
    store: &GlobalStore,
    facts: &ProviderFacts,
    route: &str,
    reference: Option<&str>,
) -> Result<Value> {
    let config = match route {
        "deepseek-official" => "",
        "zai-coding-cn" => {
            "\n- id: llm-pi-ai\n  disabled: false\n  config: {providers: {zai-coding-cn: {}}}\n"
        }
        "minimax-cn" => {
            "\n- id: llm-pi-ai\n  disabled: false\n  config: {providers: {minimax-cn: {}}}\n"
        }
        _ => return Err(err("unsupported_model_provider", "DSH 未提供此模型目录")),
    };
    let (_, recipe) = store.default_execution_recipe(HarnessProvider::Dsh)?;
    let digest = recipe.recipe_digest();
    let tag = recipe
        .image
        .clone()
        .unwrap_or_else(|| crate::runtime_images::recipe_tag(HarnessProvider::Dsh, &digest));
    let installed = match crate::runtime_registry::docker_image_info(&tag) {
        Ok(image) => image,
        Err(_) => {
            crate::docker::daemon_info("{{.ServerVersion}}", std::time::Duration::from_secs(10))?;
            return Err(err(
                "runtime_unavailable",
                "请先准备 DSH 运行时，再刷新模型目录",
            ));
        }
    };
    require(
        recipe.image.is_some() || installed["labels"]["devdesk.recipe"] == digest,
        "DSH 目录镜像与所选运行配方不符",
    )?;
    let image = installed["id"]
        .as_str()
        .filter(|id| {
            id.strip_prefix("sha256:").is_some_and(|suffix| {
                suffix.len() == 64 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        })
        .ok_or_else(|| err("runtime_unavailable", "DSH 目录镜像没有可核对的身份"))?;
    let root = PathBuf::from(store.root());
    let files = tempfile::Builder::new()
        .prefix("dsh-model-catalog-")
        .tempdir_in(&root)
        .map_err(storage)?;
    let plugin = files.path().join("catalog.mjs");
    let patch = files.path().join("catalog.yml");
    std::fs::write(
        &plugin,
        include_bytes!("../../runtime/dsh-model-catalog.mjs"),
    )
    .map_err(storage)?;
    std::fs::write(
        &patch,
        format!(
            "- id: sdk-jsonrpc-server\n  disabled: true\n- id: schedule\n  disabled: true\n- id: session-telemetry-otel\n  disabled: true\n- id: session-log-deepseek\n  disabled: true\n- insert:\n  - id: devdesk-model-catalog\n    name: /run/devdesk/catalog.mjs\n{config}"
        ),
    )
    .map_err(storage)?;
    let mut command = std::process::Command::new("docker");
    let name = format!("devdesk-model-catalog-{}", id());
    command.args([
        "run",
        "--rm",
        "--pull",
        "never",
        "--name",
        &name,
        "-i",
        "--read-only",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--memory",
        "768m",
        "--pids-limit",
        "96",
        "--tmpfs",
        "/scratch:rw,nosuid,nodev,mode=1777",
        "--env",
        "DSH_HOME=/scratch/dsh",
        "--env",
        &format!("DEVDESK_CATALOG_ROUTE={route}"),
    ]);
    if reference.is_none() {
        command.args(["--network", "none"]);
    }
    for (source, destination) in [(&plugin, "catalog.mjs"), (&patch, "catalog.yml")] {
        let path = source
            .to_str()
            .ok_or_else(|| err("invalid_params", "DSH 目录路径无效"))?;
        require(
            !path.contains([',', '\n', '\r']),
            "DSH 目录挂载路径不受支持",
        )?;
        command.args([
            "--mount",
            &format!("type=bind,src={path},dst=/run/devdesk/{destination},readonly"),
        ]);
    }
    command.args([
        "--entrypoint", "/bin/sh", image, "-c",
        "IFS= read -r DEEPSEEK_API_KEY; export DEEPSEEK_API_KEY; exec dsh --profile sdk --patch /run/devdesk/catalog.yml",
    ]);
    let mut input = match reference {
        Some(reference) => crate::credentials::CredentialVault::new(&root)?
            .read_model_reference(facts, reference)?,
        None => Vec::new(),
    };
    require(
        input.is_ascii() && !input.iter().any(|byte| byte.is_ascii_control()),
        "模型凭据包含无效字符",
    )?;
    input.push(b'\n');
    let result =
        process::capture_command_split(command, std::time::Duration::from_secs(25), Some(input));
    if result.is_err() {
        let _ = process::capture(
            "docker",
            &["rm".into(), "-f".into(), name],
            std::time::Duration::from_secs(5),
        );
    }
    let result = result?;
    require(
        result.code == 0 && !result.truncated,
        "DSH 模型目录读取失败，请检查所选服务商连接",
    )?;
    let body = std::str::from_utf8(&result.stdout).map_err(storage)?;
    let payload = body
        .lines()
        .find_map(|line| line.strip_prefix("DEVDESK_DSH_MODELS="))
        .ok_or_else(|| err("model_catalog_invalid", "DSH 没有返回模型目录"))?;
    let mut models: Vec<Value> = serde_json::from_str(payload)
        .map_err(|_| err("model_catalog_invalid", "DSH 模型目录格式无效"))?;
    require(
        models.len() <= 256
            && models.iter().all(|model| {
                model["id"].as_str().is_some_and(|id| {
                    !id.is_empty() && id.len() <= 160 && !id.chars().any(char::is_control)
                })
            }),
        "DSH 模型目录包含无效标识",
    )?;
    // Published model definitions can fill metadata gaps for returned IDs.
    // The set of available IDs always comes from the live DSH catalog.
    let catalog = store.configuration_snapshot()?;
    for model in &mut models {
        let definition = catalog.state.governance.iter().find(|row| {
            row.r#type == "model"
                && row.data["provider"] == facts.model_family()
                && row.data["model"] == model["id"]
                && template_record_current(&catalog.state, row)
                && !configuration_retired(&catalog.state, row)
        });
        let published = facts
            .models
            .iter()
            .find(|capacity| model["id"] == capacity.id);
        for (field, capacity) in [
            (
                "context_window",
                published.map(|entry| entry.context_window),
            ),
            (
                "max_output_tokens",
                published.map(|entry| entry.max_output_tokens),
            ),
        ] {
            if model[field].is_null()
                && let Some(value) =
                    capacity.or_else(|| definition.and_then(|row| row.data[field].as_u64()))
            {
                model[field] = json!(value);
            }
        }
    }
    Ok(
        json!({"provider":facts.id,"source":"dsh_runtime","inference_verified":false,"models":models}),
    )
}
