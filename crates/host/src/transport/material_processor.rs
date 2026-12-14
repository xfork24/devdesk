//! Project-local material processing. No user-controlled executable, path or credentials.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_core::Engine;
use devdesk_domain::{
    ExecutionFailureDisposition, ExecutionFailureEffect, ExecutionFailureKind, MaterialRef, Result,
    configuration_hash, err, require,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Only the managed, deterministic report writer can resume an interrupted
/// invocation. Inspection, plugin handlers and Agent tools cannot opt in.
fn local_render(request: &devdesk_core::PlatformToolRequest) -> bool {
    if request.definition_ref.as_deref() != Some("builtin-tool-material-process:1")
        || request.definition.qualified_name != "material.process"
        || request.definition.implementation != "platform"
        || request.definition.handler.is_some()
        || request.caller.is_some()
        || request.runtime.is_some()
        || request.arguments["operation"] != "render"
        || !request.arguments["day"].is_string()
        || !request.arguments["plan"].is_object()
    {
        return false;
    }
    let Ok(pins) =
        serde_json::from_value::<Vec<MaterialRef>>(request.arguments["materials"].clone())
    else {
        return false;
    };
    (2..=3).contains(&pins.len())
        && pins
            .iter()
            .all(|m| m.project_id == request.project_id && !m.purpose.starts_with("holdout:"))
}

pub(crate) fn recovery_fingerprint(request: &devdesk_core::PlatformToolRequest) -> Option<String> {
    if !local_render(request) {
        return None;
    }
    let root = sdk_root().ok()?;
    let executable = python(&root);
    if !executable.is_absolute() {
        return None;
    }
    let mut runtime = vec![MaterialRef::digest(&std::fs::read(&executable).ok()?)];
    for name in [
        "inputs.py",
        "run.py",
        "report.py",
        "verify.py",
        "plan.schema.json",
        "requirements.txt",
    ] {
        runtime.push(MaterialRef::digest(
            &std::fs::read(root.join("lib/materials").join(name)).ok()?,
        ));
    }
    Some(configuration_hash(&(
        "material-render/v1",
        executable,
        runtime,
    )))
}

fn render_pin(project: &str, params: &Value, result: &Value) -> Result<MaterialRef> {
    let reference: MaterialRef = serde_json::from_value(result["output"].clone())
        .map_err(|_| err("storage", "原成品引用损坏"))?;
    let plan = params["plan"].get("spec").unwrap_or(&params["plan"]);
    require(
        reference.project_id == project
            && reference.purpose == "result"
            && reference.name
                == format!("report-{}.xlsx", params["day"].as_str().unwrap_or_default())
            && result["verified"] == true
            && result["day"] == params["day"]
            && result["row_count"].as_u64().is_some_and(|n| n > 0)
            && result["plan_digest"] == configuration_hash(plan)
            && result["sha256"] == reference.sha256,
        "原制表回执与项目、输入、规则或成品不符",
    )?;
    Ok(reference)
}

pub(crate) fn sdk_root() -> Result<PathBuf> {
    let root = std::env::var_os("DEVDESK_SDK")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()?
                .parent()
                .map(|dir| dir.join("sdk"))
                .filter(|d| d.join("cli/devdesk-domain.mjs").is_file())
        })
        .or_else(|| {
            cfg!(debug_assertions)
                .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../sdk/domain"))
        })
        .ok_or_else(|| {
            err(
                "extension_unavailable",
                "请配置受管领域 SDK 目录 DEVDESK_SDK",
            )
        })?;
    root.canonicalize()
        .map_err(|_| err("extension_unavailable", "找不到已配置的 SDK 目录"))
}

pub(crate) fn python(root: &std::path::Path) -> PathBuf {
    std::env::var_os("DEVDESK_PYTHON")
        .map(PathBuf::from)
        .or_else(|| {
            cfg!(debug_assertions)
                .then(|| root.join("../../.venv/bin/python"))
                .filter(|p| p.is_file())
        })
        .unwrap_or_else(|| "python3".into())
}

pub(crate) fn execute(command: Command, input: Vec<u8>, limit: u64) -> Result<Vec<u8>> {
    execute_with_timeout(command, input, limit, Duration::from_secs(90))
}

pub(crate) fn execute_with_timeout(
    mut command: Command,
    input: Vec<u8>,
    limit: u64,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| err("extension_unavailable", format!("启动受管处理器失败 {e}")))?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let read = |pipe: Box<dyn Read + Send>, cap: u64| {
        std::thread::spawn(move || {
            let mut out = vec![];
            pipe.take(cap + 1).read_to_end(&mut out).map(|_| out)
        })
    };
    let out = read(Box::new(stdout), limit);
    let diagnostic = read(Box::new(stderr), 4096);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err("timeout", "材料处理超时或运行端失联"));
            }
        }
    };
    let _ = writer.join();
    let bytes = out
        .join()
        .ok()
        .and_then(|v| v.ok())
        .ok_or_else(|| err("storage", "处理器输出不可读"))?;
    let details = diagnostic
        .join()
        .ok()
        .and_then(|v| v.ok())
        .unwrap_or_default();
    require(bytes.len() as u64 <= limit, "处理器输出超过限额")?;
    if !status.success() && bytes.is_empty() {
        return Err(err(
            "extension_unavailable",
            format!("处理器退出 {status} {}", String::from_utf8_lossy(&details)),
        ));
    }
    Ok(bytes)
}

pub(crate) fn run(input: &Value) -> Result<Value> {
    let root = sdk_root()?;
    let script = root.join("lib/materials/run.py");
    require(script.is_file(), "当前 SDK 缺少材料处理器")?;
    let mut cmd = Command::new(python(&root));
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("LANG", "en_US.UTF-8")
        .args(["-E", "-B"])
        .arg(script)
        .current_dir(&root);
    // Permit a Host-managed OCR installation without inheriting credentials
    // or accepting search paths from documents and tool arguments.
    if let Some(path) = std::env::var_os("TESSDATA_PREFIX").map(PathBuf::from) {
        require(
            path.is_absolute() && path.is_dir(),
            "OCR 语言目录须为可用的绝对路径",
        )?;
        cmd.env("TESSDATA_PREFIX", path);
    }
    let bytes = execute(
        cmd,
        serde_json::to_vec(input).map_err(|_| err("invalid_params", "无法编码材料"))?,
        96 * 1024 * 1024,
    )?;
    let mut value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| err("invalid_response", "材料处理器响应格式错误"))?;
    if value["ok"] != true {
        let failure = &value["error"];
        return Err(err(
            "invalid_params",
            failure["message"].as_str().unwrap_or("材料处理失败"),
        )
        .with_context("material.process", failure.clone()));
    }
    require(value["result"].is_object(), "材料处理器没有返回结果")?;
    Ok(value["result"].take())
}

pub(crate) fn process(engine: &Engine, project: &str, params: &Value) -> Result<Value> {
    process_scoped(engine, project, params, None)
}

pub(crate) fn workflow_process(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<Value> {
    let mut input = request.arguments.clone();
    input["command_id"] = json!(configuration_hash(&(
        &request.execution_id,
        &request.arguments
    )));
    let issuer = (input["operation"] == "render").then(|| configuration_hash(request));
    process_scoped(engine, &request.project_id, &input, issuer)
}

fn process_scoped(
    engine: &Engine,
    project: &str,
    params: &Value,
    issuer: Option<String>,
) -> Result<Value> {
    let id = params["command_id"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(|| err("invalid_params", "需要材料处理命令身份"))?;
    let operation = params["operation"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "inspect" | "preview" | "render" | "recognize" | "workbook" | "workbook_read"
            )
        })
        .ok_or_else(|| err("invalid_params", "未知材料操作"))?;
    let minimum = usize::from(operation != "workbook");
    let raw = params["materials"]
        .as_array()
        .filter(|items| (minimum..=8).contains(&items.len()))
        .ok_or_else(|| err("invalid_params", "材料数量超出此操作的范围"))?;
    let refs = raw.iter().map(|item| {
        // For inspection a model can use the exact immutable identity without
        // transcribing media types, purposes and sizes from an earlier turn.
        // Never silently repair conflicting fields in a supplied full pin.
        if operation!="render" && item.as_object().is_some_and(|o|o.len()<8)
            && let (Some(id),Some(sha))=(item["material_id"].as_str(),item["sha256"].as_str()) {
            require(uuid::Uuid::parse_str(id).is_ok() && devdesk_adapters::domain_packages::is_digest(sha),"需要材料编号和完整 SHA-256")?;
            let reference=engine.describe_material(project,id)?;
            require(reference.sha256==sha,"材料摘要与封存原件不符")?;
            let canonical=json!(reference);
            require(item.as_object().is_some_and(|o|o.iter().all(|(key,value)|canonical.get(key)==Some(value))),
                "材料元数据与封存原件不符，请原样复制引用或仅传材料编号和摘要")?;
            return Ok(reference);
        }
        serde_json::from_value::<MaterialRef>(item.clone())
            .map_err(|_|err("invalid_params","材料引用无效，请按原件复制完整引用，或仅在检查和试算中传 material_id 与 sha256"))
    }).collect::<Result<Vec<_>>>()?;
    require(
        refs.iter()
            .try_fold(0u64, |n, item| n.checked_add(item.size))
            .is_some_and(|n| n <= MaterialRef::MAX_BYTES as u64),
        "每批材料总量不超过 64 MiB",
    )?;
    for item in &refs {
        require(item.project_id == project, "请使用当前项目的材料引用")?;
        require(
            !item.purpose.starts_with("holdout:"),
            "独立留验材料不可作为普通分析输入",
        )?;
        engine.validate_material(item)?;
    }
    let key = configuration_hash(&(project, id));
    let digest = if matches!(operation, "recognize" | "workbook" | "workbook_read") {
        configuration_hash(&(
            operation,
            &refs,
            &params["regions"],
            &params["workbook"],
            &params["filename"],
            &params["range"],
        ))
    } else {
        configuration_hash(&(operation, &refs, &params["plan"], &params["day"]))
    };
    let workbook_name = if operation == "workbook" {
        Some(
            params["filename"]
                .as_str()
                .filter(|name| {
                    name.ends_with(".xlsx")
                        && (6..=128).contains(&name.len())
                        && !name.contains(['/', '\\'])
                        && !name.chars().any(char::is_control)
                })
                .ok_or_else(|| err("invalid_params", "工作簿需要安全的 .xlsx 文件名"))?,
        )
    } else {
        None
    };
    let namespace = "devdesk.material.process.v1";
    let replay = |prior: Value| -> Result<Value> {
        require(prior["digest"] == digest, "同一处理命令的输入不可更改")?;
        if operation == "render" {
            let result = &prior["result"];
            require(prior["issuer"] == json!(issuer), "制表回执不属于本次调用者")?;
            let output = render_pin(project, params, result)?;
            if issuer.is_some() || prior.get("result_digest").is_some() {
                require(
                    prior["result_digest"] == configuration_hash(result),
                    "原制表回执已损坏",
                )?;
            }
            for file in &refs {
                engine.read_material(file)?;
            }
            engine.read_material(&output)?;
            return Ok(result.clone());
        }
        if let Some(value) = prior["result"].get("output") {
            let reference: MaterialRef = serde_json::from_value(value.clone())
                .map_err(|_| err("storage", "原成品引用损坏"))?;
            engine.validate_material(&reference)?;
        }
        Ok(prior["result"].clone())
    };
    if let Some(prior) = engine.store.extension_state_get(namespace, &key)? {
        return replay(prior.value);
    }
    let materials=refs.iter().map(|item| {
        let bytes=engine.read_material(item)?;
        item.verify(&bytes)?;
        Ok(json!({"name":item.name,"sha256":item.sha256,"content_base64":STANDARD.encode(bytes)}))
    }).collect::<Result<Vec<_>>>()?;
    let mut input = json!({"operation":operation,"materials":materials});
    for k in ["plan", "day", "regions", "workbook", "range"] {
        if let Some(v) = params.get(k) {
            input[k] = v.clone()
        }
    }
    // The isolated processor has no access to project storage. A rejected
    // input cannot have produced a project artifact. Do not extend this
    // classification past seal_material or to an unknown storage failure.
    let mut result = run(&input).map_err(|mut error| {
        if error.code == "invalid_params" && error.execution_failure.is_none() {
            error.execution_failure = Some(ExecutionFailureDisposition {
                kind: ExecutionFailureKind::Business,
                effect: ExecutionFailureEffect::NotApplied,
            });
        }
        error
    })?;
    if operation == "render" {
        let bytes = STANDARD
            .decode(
                result["output_base64"]
                    .as_str()
                    .ok_or_else(|| err("invalid_response", "处理器未返回成品"))?,
            )
            .map_err(|_| err("invalid_response", "成品编码无效"))?;
        require(
            result["sha256"] == MaterialRef::digest(&bytes) && bytes.starts_with(b"PK"),
            "成品校验失败",
        )?;
        result.as_object_mut().unwrap().remove("output_base64");
        for file in &refs {
            engine.validate_material(file)?;
        }
        let name = format!("report-{}.xlsx", params["day"].as_str().unwrap_or("output"));
        result["output"] = json!(engine.seal_material(project, &name, "result", &bytes)?);
        render_pin(project, params, &result)?;
    }
    if let Some(name) = workbook_name {
        let encoded = result["output_base64"]
            .as_str()
            .ok_or_else(|| err("invalid_response", "处理器未返回工作簿"))?;
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| err("invalid_response", "工作簿编码无效"))?;
        require(
            result["sha256"] == MaterialRef::digest(&bytes)
                && result["verified"] == true
                && bytes.starts_with(b"PK"),
            "工作簿回读或摘要校验失败",
        )?;
        result.as_object_mut().unwrap().remove("output_base64");
        result["output"] = json!(engine.seal_material(project, name, "result", &bytes)?);
    }
    require(
        serde_json::to_vec(&result).is_ok_and(|v| v.len() <= 1024 * 1024),
        "分析结果超过限额，请拆分材料",
    )?;
    let mut record = json!({"digest":digest,"result":result});
    if operation == "render" {
        record["result_digest"] = json!(configuration_hash(&result));
        record["issuer"] = json!(issuer);
    }
    match engine
        .store
        .extension_state_put(namespace, &key, Some(0), &record)
    {
        Ok(_) => Ok(result),
        Err(error) if error.retryable_conflict() => replay(
            engine
                .store
                .extension_state_get(namespace, &key)?
                .ok_or(error)?
                .value,
        ),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "material_recovery_tests.rs"]
mod material_recovery;
