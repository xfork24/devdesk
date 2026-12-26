//! Private project OCR grants. The only selector crossing the package boundary
//! is a profile id pinned to the current revision. Neither an endpoint nor an
//! API key can be selected by a plugin, uploaded document or Agent.
use super::*;
#[path = "ocr_policy/portable.rs"]
mod portable;
pub(crate) use portable::portable;
#[path = "ocr_policy/selection.rs"]
mod selection;
pub(crate) use selection::select_provider;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

/// Requests that may be charged, announced before they are sent.
pub(crate) const INTENTS: &str = "devdesk.ocr.intent.v1";
/// The project's OCR places are all taken. Nothing was sent, so the caller may ask again.
pub(crate) const BUSY: &str = "ocr_busy";

static RUNNING: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

pub(crate) struct Permit(String);
impl Drop for Permit {
    fn drop(&mut self) {
        let mut runs = RUNNING.lock().unwrap();
        if let Some(n) = runs.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                runs.remove(&self.0);
            }
        }
    }
}

pub(crate) fn acquire(project: &str, context: &Value) -> Result<Permit> {
    let mut runs = RUNNING.lock().unwrap();
    let running = runs.entry(project.to_owned()).or_default();
    if *running >= context["concurrency"].as_u64().unwrap_or(1) {
        return Err(err(BUSY, "项目 OCR 已达并发上限，请稍后重试"));
    }
    *running += 1;
    Ok(Permit(project.to_owned()))
}

fn project_policy(project: &str) -> Result<Value> {
    let Some(path) = std::env::var_os("DEVDESK_OCR_CONFIG").map(PathBuf::from) else {
        return Ok(Value::Null);
    };
    let metadata = path
        .symlink_metadata()
        .map_err(|_| err("blocked", "无法读取 Host OCR 配置"))?;
    require(
        path.is_absolute() && metadata.is_file() && metadata.len() <= 1024 * 1024,
        "请使用私有的 OCR 配置文件",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        require(
            metadata.permissions().mode() & 0o077 == 0,
            "OCR 配置文件必须仅允许当前用户访问",
        )?;
    }
    let document: Value = serde_json::from_slice(
        &std::fs::read(path).map_err(|_| err("blocked", "无法读取 Host OCR 配置"))?,
    )
    .map_err(|_| err("invalid_params", "OCR 配置 JSON 无效"))?;
    require(document["projects"].is_object(), "OCR 配置缺少 projects")?;
    Ok(document["projects"][project].clone())
}

fn member(list: &Value, id: &str) -> bool {
    list.as_array()
        .is_some_and(|values| values.iter().any(|x| x == id))
}

fn grant(profile: &Value, refs: &[MaterialRef], params: &Value) -> Result<()> {
    require(profile["allow_external"] == true, "当前项目未授权 OCR 外发")?;
    require(
        profile["allowed_purposes"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
            && refs.iter().all(|item| {
                member(&profile["allowed_purposes"], &item.purpose)
                    && (profile.get("allowed_sha256").is_none()
                        || member(&profile["allowed_sha256"], &item.sha256))
            }),
        "当前材料不在 OCR 授权范围",
    )?;
    if profile["allow_full_image"] != true {
        let allowed = profile["allowed_rects"]
            .as_array()
            .filter(|r| !r.is_empty())
            .ok_or_else(|| err("blocked", "需先授权可发送的图片区域"))?;
        if !refs.is_empty() {
            require(
                params["regions"].as_array().is_some_and(|regions| {
                    !regions.is_empty() && regions.iter().all(|r| allowed.contains(&r["rect"]))
                }),
                "所选 OCR 区域超出项目授权范围",
            )?;
        }
    }
    Ok(())
}

fn field<'a>(item: &'a Value, key: &str) -> Result<&'a str> {
    item[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(|| err("invalid_params", format!("OCR 配置需要有效的 {key}")))
}

pub(crate) fn validate_endpoint(item: &Value) -> Result<bool> {
    let endpoint = url::Url::parse(field(item, "endpoint")?)
        .map_err(|_| err("invalid_params", "OCR 服务地址无效"))?;
    require(
        endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none()
            && endpoint.has_host(),
        "OCR 服务地址不能包含凭据或参数",
    )?;
    let local = matches!(endpoint.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(endpoint.host(),Some(url::Host::Ipv6(ip)) if ip.is_loopback());
    require(
        endpoint.scheme() == "https" || (local && endpoint.scheme() == "http"),
        "远程 OCR 服务必须使用 HTTPS",
    )?;
    require(
        item["deployment"] == if local { "local" } else { "external" },
        "OCR 部署位置与地址不符",
    )?;
    Ok(!local)
}

// A managed model can reuse the Host model/harness catalog and a vault
// reference. A standalone service instead uses a dedicated Host variable.
fn credential(engine: &Engine, item: &Value) -> Result<Option<String>> {
    if item.get("model_ref").is_some() || item.get("credential_ref").is_some() {
        let catalog = engine.store.configuration_snapshot()?;
        let state = &catalog.state;
        let model_record = state.configuration(field(item, "model_ref")?)?;
        let harness = state.configuration(field(item, "harness_ref")?)?;
        require(
            model_record.r#type == "model"
                && harness.r#type == "harness"
                && !devdesk_core::configuration_retired(state, model_record)
                && !devdesk_core::configuration_retired(state, harness),
            "OCR 模型或 Harness 不可用",
        )?;
        let model: devdesk_domain::ModelDefinition = model_record.decode()?;
        require(
            item["model"] == model.model && item["provider"] == model.provider,
            "OCR 模型与目录修订不符",
        )?;
        if item["kind"] == "vision_llm" {
            require(
                model
                    .capabilities
                    .iter()
                    .any(|v| matches!(v.as_str(), "vision" | "image-input"))
                    && model.capabilities.iter().any(|v| v == "structured-output"),
                "目录模型须支持图像和结构化输出",
            )?;
        }
        let connection = state
            .resolve_model_connection(&model, harness)?
            .ok_or_else(|| err("blocked", "OCR 需要可用的模型连接"))?;
        let root = connection.endpoint.trim_end_matches('/');
        require(
            !root.is_empty()
                && field(item, "endpoint")?.starts_with(&format!("{root}/"))
                && !field(item, "endpoint")?.contains(".."),
            "OCR 服务地址与模型目录不符",
        )?;
        if !connection.credential_account.is_empty() {
            let dataset = PathBuf::from(engine.store.root());
            let dataset = dataset
                .ancestors()
                .find(|p| p.join("global.sqlite3").is_file())
                .ok_or_else(|| err("blocked", "未找到 OCR 凭据所属数据集"))?;
            let vault = devdesk_adapters::credentials::CredentialVault::new(dataset)?;
            let token =
                vault.read_connection_reference(&connection, field(item, "credential_ref")?)?;
            return String::from_utf8(token)
                .map(Some)
                .map_err(|_| err("blocked", "OCR 凭据格式无效"));
        }
    }
    if item.get("credential_env").is_none() {
        return Ok(None);
    }
    let name = field(item, "credential_env")?;
    require(
        name.starts_with("DEVDESK_OCR_KEY_")
            && name
                .chars()
                .all(|ch| ch == '_' || ch.is_ascii_uppercase() || ch.is_ascii_digit()),
        "OCR 需要专用凭据引用",
    )?;
    Ok(Some(
        std::env::var(name).map_err(|_| err("blocked", "请配置 OCR 模型凭据"))?,
    ))
}

fn prepare(
    engine: &Engine,
    profile: &Value,
    refs: &[MaterialRef],
    params: &Value,
    selected: bool,
) -> Result<Value> {
    let engines = profile["engines"]
        .as_array()
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or_else(|| err("invalid_params", "OCR 配置需要 1 至 4 个引擎"))?;
    let budget = profile["budget_micros"]
        .as_u64()
        .filter(|v| *v <= 1_000_000_000)
        .ok_or_else(|| err("invalid_params", "需要指定单次 OCR 预算"))?;
    let max = profile["max_attempts"]
        .as_u64()
        .filter(|v| (1..=engines.len() as u64).contains(v))
        .ok_or_else(|| err("invalid_params", "需要指定 OCR 最大尝试次数"))?;
    let mut config = profile_metadata(profile, budget)?;
    let mut safe = vec![];
    for item in engines.iter().take(max as usize) {
        let kind = field(item, "kind")?;
        if matches!(kind, "apple_vision" | "tesseract") {
            safe.push(json!({"kind":kind}));
            continue;
        }
        require(matches!(kind, "ocr_model" | "vision_llm"), "未知 OCR 引擎")?;
        let external = validate_endpoint(item)?;
        if external {
            grant(profile, refs, params)?;
        }
        require(
            member(&item["capabilities"], "image-input")
                && (kind != "vision_llm" || member(&item["capabilities"], "structured-output")),
            "OCR 服务未声明所需的图像输入和输出能力",
        )?;
        let cost = item["cost_micros"]
            .as_u64()
            .filter(|v| *v <= budget)
            .ok_or_else(|| err("blocked", "OCR 单个区域费用上界缺失或超出预算"))?;
        let mut config = json!({"kind":kind,"model":field(item,"model")?,"provider":field(item,"provider")?,
            "revision":field(item,"revision")?, "deployment":item["deployment"],"cost_micros":cost,
            "capabilities":item["capabilities"],"model_ref":item["model_ref"],"harness_ref":item["harness_ref"]});
        let token = credential(engine, item)?;
        require(
            token.as_ref().is_none_or(|s| {
                !s.trim().is_empty() && s.len() < 8192 && !s.chars().any(char::is_control)
            }),
            "OCR 凭据无效",
        )?;
        if selected {
            config["endpoint"] = item["endpoint"].clone();
            config["token"] = json!(token);
        }
        safe.push(config);
    }
    config["engines"] = json!(safe);
    Ok(config)
}

fn profile_metadata(profile: &Value, budget: u64) -> Result<Value> {
    let threshold = profile["min_confidence"].as_f64().unwrap_or(0.);
    require((0.0..=1.0).contains(&threshold), "OCR 置信度下限无效")?;
    Ok(
        json!({"id":field(profile,"id")?,"label":field(profile,"label")?,
        "budget_micros":budget,"min_confidence":threshold,
        "review_missing_confidence":profile["review_missing_confidence"]==true}),
    )
}

/// Whether the selector names engines of this machine (`{"engines": [..]}`), as a
/// service call does. They hold no grant, so there is no policy to pin.
pub(super) fn on_device(selector: &Value) -> bool {
    selector.get("engines").is_some()
}

/// The profile a service's contract chose: only its engines, in its order.
fn chosen(selector: &Value, offered: &[Value]) -> Result<Value> {
    let names = selector["engines"]
        .as_array()
        .filter(|names| !names.is_empty() && selector.as_object().is_some_and(|o| o.len() == 1))
        .ok_or_else(|| err("invalid_params", "OCR 引擎列表无效"))?;
    // An engine this Host failed to register is an unavailable one: the next listed
    // engine reads. With none left the call fails, never on an engine not listed.
    let engines: Vec<_> = names
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|name| devdesk_adapters::local_ocr::offered_engine(name, offered))
        .collect();
    if engines.is_empty() {
        return Err(err(
            "extension_unavailable",
            format!(
                "本 Host 没有提供服务契约选择的 OCR 引擎 {}",
                selector["engines"]
            ),
        ));
    }
    Ok(json!({"id":"service","label":"服务契约选择的引擎","engines":engines}))
}

pub(super) fn validate_revision(project: &str, selector: &Value) -> Result<()> {
    if on_device(selector) {
        return Ok(());
    }
    let policy = project_policy(project)?;
    require(
        selector["policy_revision"] == configuration_hash(&("ocr/1", project, &policy)),
        "原 OCR 授权已变更，请核对识别回执",
    )
}

fn on_device_models() -> Vec<Value> {
    devdesk_core::registered_text_recognition()
        .into_iter()
        .filter(|model| {
            model["endpoint"]
                .as_str()
                .is_some_and(|e| devdesk_adapters::local_ocr::loopback_endpoint(e).is_ok())
        })
        .collect::<Vec<_>>()
}

pub(super) fn resolve(
    engine: &Engine,
    project: &str,
    params: &Value,
    refs: &[MaterialRef],
    key: &str,
) -> Result<Value> {
    let own = params.get("ocr").filter(|selector| on_device(selector));
    let legacy =
        params["operation"] == "recognize" && (params.get("ocr").is_none() || own.is_some());
    let policy = if legacy {
        Value::Null
    } else {
        project_policy(project)?
    };
    let revision = configuration_hash(&("ocr/1", project, &policy));
    let selected = if own.is_some() {
        None
    } else if let Some(selector) = params.get("ocr") {
        require(
            selector.as_object().is_some_and(|o| o.len() == 2)
                && selector["policy_revision"] == revision,
            "OCR 配置或授权已变更，请重新选择",
        )?;
        Some(field(selector, "profile")?)
    } else {
        None
    };
    // The Host offers its local OCR models as L1 extensions (`ocr.local/1`,
    // `ocr.lighton/1`). A service names the ones it wants; the `local` chain tries
    // them first, and each also offers a profile of its own id. Loopback only, so
    // crops never leave the machine.
    let local_models = on_device_models();
    let mut profiles = vec![];
    let mut names = BTreeSet::from(["local", "apple_vision", "tesseract"]);
    for id in devdesk_adapters::local_ocr::profile_ids(&local_models) {
        require(names.insert(id), "OCR 配置名称重复")?;
    }
    let mut metered = false;
    if !policy.is_null() {
        let configured = policy["profiles"]
            .as_array()
            .filter(|p| p.len() <= 16)
            .ok_or_else(|| err("invalid_params", "OCR 配置的 profiles 无效"))?;
        for profile in configured {
            let id = field(profile, "id")?;
            require(names.insert(id), "OCR 配置名称重复")?;
            if let Some(target) = selected
                && target != id
            {
                continue;
            }
            match selection::resolve_profile(engine,profile,refs,params,selected.is_some(),&local_models){
                Ok(value)=>{
                    metered=selected.is_some() && value["engines"].as_array().unwrap().iter().any(|v|v.get("endpoint").is_some());
                    profiles.push(value);
                }
                Err(error) if selected.is_some()=>return Err(error),
                Err(_)=>profiles.push(json!({"id":id,"label":field(profile,"label")?,"engines":[],"reason":"请检查项目授权、部署、模型、凭据和预算"})),
            }
        }
    }
    if let Some(id) = selected.filter(|id| !names.contains(id)) {
        let offered: Vec<_> = names.into_iter().collect();
        return Err(err(
            "invalid_params",
            format!(
                "没有名为 {id} 的 OCR 配置。ocr.profile 填配置名，不填引擎编号。可用的有：{}",
                offered.join("、")
            ),
        ));
    }
    let concurrency = policy["concurrency"].as_u64().unwrap_or(1);
    require((1..=8).contains(&concurrency), "OCR 并发数须为 1 至 8")?;
    let mut context = json!({"profiles":profiles,"selected":selected.unwrap_or("local"),
        "metered":metered,"concurrency":concurrency,"policy_revision":revision,"batch_id":key});
    if selected.is_some()
        && let Some(binding) = context["profiles"][0].get("binding")
    {
        context["binding"] = binding.clone();
    }
    if let Some(selector) = own {
        let profile = chosen(selector, &local_models)?;
        context["selected"] = profile["id"].clone();
        context["profiles"] = json!([profile]);
    }
    context["local_models"] = json!(local_models);
    if let Some(version) = policy["calibration"]["version"].as_str() {
        context["calibration_version"] = json!(version);
    }
    if let Some(selection) = params.get("calibration") {
        require(
            selected.is_some()
                && selection["version"].is_string()
                && selection["version"] == context["calibration_version"],
            "校准版本或项目授权不匹配",
        )?;
        context["calibration"] = policy["calibration"].clone();
    }
    Ok(context)
}

/// The processor proved that no request left this machine, so nothing can be charged and the
/// same command may be tried again.
pub(super) fn withdraw_intent(engine: &Engine, key: &str) -> Result<()> {
    engine
        .store
        .extension_state_delete(INTENTS, key, None)
        .map(|_| ())
}

// An interrupted, metered call may already have been accepted by the provider.
// Reconciliation reads detached, provider-signed receipts. It never repeats OCR,
// trusts a service-supplied charge, or manufactures a material.process result.
pub(crate) fn reconcile(engine: &Engine, project: &str, command: &str) -> Result<Option<Value>> {
    let key = configuration_hash(&(project, command));
    let Some(record) = engine.store.extension_state_get(INTENTS, &key)? else {
        return Ok(None);
    };
    let intent = record.value;
    let Ok(policy) = project_policy(project) else {
        return Ok(None);
    };
    let Some((usage, proofs)) = verified_charges(&policy, &intent, project, &key) else {
        return Ok(None);
    };
    let ns = "devdesk.ocr.reconciliation.v1";
    let evidence = json!({"command_id":command,"intent":intent,"usage":usage,"proofs":proofs});
    match engine
        .store
        .extension_state_put(ns, &key, Some(0), &evidence)
    {
        Ok(_) => Ok(Some(usage)),
        Err(error) if error.retryable_conflict() => Ok(engine
            .store
            .extension_state_get(ns, &key)?
            .filter(|saved| saved.value == evidence)
            .map(|_| usage)),
        Err(error) => Err(error),
    }
}

fn verified_charges(
    policy: &Value,
    intent: &Value,
    project: &str,
    key: &str,
) -> Option<(Value, Vec<Value>)> {
    if intent["project"] != project
        || intent["ocr"]["policy_revision"] != configuration_hash(&("ocr/1", project, policy))
    {
        return None;
    }
    let directory = PathBuf::from(policy["receipt_directory"].as_str()?);
    let meta = directory.symlink_metadata().ok()?;
    if !directory.is_absolute() || !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let profile = policy["profiles"]
        .as_array()?
        .iter()
        .find(|v| v["id"] == intent["ocr"]["profile"])?;
    let images = intent["images"].as_u64()?;
    let regions = intent["regions"].as_u64()?;
    let attempts = profile["max_attempts"].as_u64()?;
    let candidates = profile["engines"].as_array()?;
    let engines = if profile.get("selection").is_some() {
        // Reconciliation uses the dispatched engine and its original SDK seq=0.
        // Re-running selection here could change the payer after health/price changes.
        let binding = &intent["binding"];
        let chosen = candidates.get(binding["index"].as_u64()? as usize)?;
        if attempts != 1
            || ["provider", "model", "revision", "deployment", "region"]
                .iter()
                .any(|key| chosen[*key] != binding[*key])
        {
            return None;
        }
        std::slice::from_ref(chosen)
    } else {
        candidates.get(..attempts as usize)?
    };
    if images == 0 || regions == 0 || !(1..=4).contains(&attempts) {
        return None;
    }
    let mut proofs = vec![];
    let mut charged = 0u64;
    // Derivation matches sdk/domain/lib/materials/ocr_engines.py. For a fallback
    // path the provider must also attest to any unbilled or unattempted crops.
    for (seq, engine) in engines.iter().enumerate() {
        if matches!(engine["kind"].as_str(), Some("tesseract" | "apple_vision")) {
            continue;
        }
        let public_key = STANDARD
            .decode(engine["receipt_public_key"].as_str()?)
            .ok()?
            .try_into()
            .ok()?;
        for page in 0..images {
            for crop in 0..regions {
                let id = MaterialRef::digest(format!("{key}/{page}/{seq}/{crop}").as_bytes());
                let file = directory.join(format!("{id}.json"));
                let meta = file.symlink_metadata().ok()?;
                if !meta.is_file() || meta.len() > 8192 {
                    return None;
                }
                let bytes = std::fs::read(file).ok()?;
                let proof: Value = serde_json::from_slice(&bytes).ok()?;
                let amount = verify_receipt(&proof, &public_key, engine, &id)?;
                charged = charged.checked_add(amount)?;
                proofs.push(proof);
            }
        }
    }
    if proofs.is_empty() || charged > profile["budget_micros"].as_u64()? {
        return None;
    }
    let usage = json!({"charged_micros":charged,"receipt_count":proofs.len(),
        "receipt_digest":configuration_hash(&proofs),"reconciled":true});
    Some((usage, proofs))
}

pub(crate) fn verify_receipt(
    proof: &Value,
    public_key: &[u8; 32],
    engine: &Value,
    id: &str,
) -> Option<u64> {
    let payload = proof["payload"].as_str()?;
    let signature = STANDARD
        .decode(proof["signature"].as_str()?)
        .ok()?
        .try_into()
        .ok()?;
    let message = format!("devdesk-ocr-receipt-v1\n{payload}");
    if !devdesk_adapters::domain_packages::signature::ed25519_verify(
        public_key,
        message.as_bytes(),
        &signature,
    ) {
        return None;
    }
    let record: Value = serde_json::from_str(payload).ok()?;
    let amount = record["charged_micros"].as_u64()?;
    if record["request_id"] != id
        || ["provider", "model", "revision"]
            .iter()
            .any(|k| record[*k] != engine[*k])
        || amount > engine["cost_micros"].as_u64()?
    {
        return None;
    }
    match record["status"].as_str()? {
        "charged" if amount > 0 => Some(amount),
        "not_charged" if amount == 0 => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_signature_binds_attempt_identity_model_and_cost() {
        // Synthetic provider's public key and proof, without the signing key.
        let public = STANDARD
            .decode("UJN2RN366806caG34lyjMgYi5qJd0w8ZT+gpw170Pig=")
            .unwrap()
            .try_into()
            .unwrap();
        let mut proof = json!({
            "payload":r#"{"provider":"synthetic","model":"fixed-2","revision":"v2","request_id":"74121c0ff32212414b6cb21823f67583f79b63f27228bc46fa5df12747d0666b","status":"charged","charged_micros":5}"#,
            "signature":"MCkBaVfHcrKQmzIVzfiEpB8iigXdthAUL78b1U53M///w2cWvFyLXuw+ZAIZWxQTKMOT2MQ3qUKku+Uq3I7GCw=="
        });
        let id = MaterialRef::digest(b"intent/0/0/0");
        let engine =
            json!({"provider":"synthetic","model":"fixed-2","revision":"v2","cost_micros":5});
        assert_eq!(verify_receipt(&proof, &public, &engine, &id), Some(5));
        assert_eq!(verify_receipt(&proof, &public, &engine, "other"), None);
        for (field, value) in [
            ("revision", json!("v3")),
            ("model", json!("other")),
            ("cost_micros", json!(4)),
        ] {
            let mut different = engine.clone();
            different[field] = value;
            assert_eq!(verify_receipt(&proof, &public, &different, &id), None);
        }
        proof["payload"] = json!(proof["payload"].as_str().unwrap().replace(":5}", ":4}"));
        assert_eq!(verify_receipt(&proof, &public, &engine, &id), None);
    }

    #[test]
    fn a_service_gets_only_the_engines_it_chose_in_its_order() {
        let offered = [
            json!({"extension":"ocr.local/1","profile":"ocr.local"}),
            json!({"extension":"ocr.lighton/1","profile":"ocr.lighton"}),
        ];
        let engines = |names: Value| chosen(&json!({ "engines": names }), &offered);
        assert_eq!(
            engines(json!(["ocr.lighton/1", "tesseract"])).unwrap()["engines"],
            json!([{"kind":"local_model","profile":"ocr.lighton"},{"kind":"tesseract"}])
        );
        assert_eq!(
            engines(json!(["ocr.local/1"])).unwrap()["engines"],
            json!([{"kind":"local_model","profile":"ocr.local"}])
        );
        let missing = engines(json!(["ocr.other/1"])).unwrap_err();
        assert_eq!(missing.code, "extension_unavailable");
        assert_eq!(
            engines(json!(["ocr.other/1", "tesseract"])).unwrap()["engines"],
            json!([{"kind":"tesseract"}])
        );
        assert!(engines(json!([])).is_err());
        assert!(chosen(&json!({"engines":["tesseract"],"profile":"x"}), &offered).is_err());
    }

    #[test]
    fn deployment_cannot_downgrade_or_impersonate_loopback() {
        let endpoint = |url: &str, deployment: &str| {
            validate_endpoint(&json!({"endpoint":url,"deployment":deployment}))
        };
        assert!(!endpoint("http://127.0.0.1:8010/ocr", "local").unwrap());
        assert!(endpoint("https://example.invalid/ocr", "external").unwrap());
        for url in [
            "http://example.invalid",
            "https://example.invalid/ocr?token=test",
            "https://name@example.invalid",
            "file:///tmp/model",
        ] {
            assert!(endpoint(url, "external").is_err());
        }
        assert!(endpoint("https://example.invalid", "local").is_err());
    }

    #[test]
    fn all_sources_and_regions_must_be_in_scope() {
        let material = MaterialRef {
            project_id: "project".into(),
            material_id: "file".into(),
            revision: 1,
            sha256: MaterialRef::digest(b"photo"),
            name: "photo.png".into(),
            size: 5,
            media_type: "image/png".into(),
            purpose: "input".into(),
        };
        let policy = json!({"allow_external":true,"allowed_purposes":["input"],
            "allowed_sha256":[material.sha256],"allowed_rects":[[0,0,0.5,1]]});
        let source = std::slice::from_ref(&material);
        let request = json!({"regions":[{"rect":[0,0,0.5,1]}]});
        grant(&policy, source, &request).unwrap();
        assert!(grant(&policy, source, &json!({})).is_err());
        assert!(
            grant(
                &policy,
                source,
                &json!({"regions":[{"rect":[0,0,0.5,1]},{"rect":[0,0,1,1]}]})
            )
            .is_err()
        );
        let mut changed = material.clone();
        changed.sha256 = MaterialRef::digest(b"different");
        assert!(grant(&policy, &[material.clone(), changed], &request).is_err());
        changed = material.clone();
        changed.purpose = "private".into();
        assert!(grant(&policy, &[changed], &request).is_err());
    }
}
