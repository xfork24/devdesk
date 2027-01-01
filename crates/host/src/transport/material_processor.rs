//! Project-local material processing. No user-controlled executable, path or credentials.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_core::Engine;
use devdesk_domain::{
    Error, ExecutionFailureDisposition, ExecutionFailureEffect, ExecutionFailureKind, MaterialRef,
    Result, configuration_hash, err, require,
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[path = "material_delegate.rs"]
mod material_delegate;
#[path = "material_operations.rs"]
pub(crate) mod material_operations;
#[path = "material_v4.rs"]
mod material_v4;
#[path = "ocr_policy.rs"]
pub(crate) mod ocr_policy;
#[path = "recognition_batches.rs"]
mod recognition_batches;
pub(crate) use recognition_batches::DEPENDENCY_UNAVAILABLE;

/// Only the managed, deterministic report writer can resume an interrupted
/// invocation. Inspection, plugin handlers and Agent tools cannot opt in.
fn local_render(request: &devdesk_core::PlatformToolRequest) -> Result<bool> {
    if request.definition.handler_id() != "material.process"
        || request.definition.implementation != "platform"
        || request.definition.handler.is_some()
        || request.caller.is_some()
        || request.runtime.is_some()
        || request.arguments["operation"] != "render"
        || !request.arguments["day"].is_string()
        || !request.arguments["plan"].is_object()
    {
        return Ok(false);
    }
    let Ok(pins) =
        serde_json::from_value::<Vec<MaterialRef>>(request.arguments["materials"].clone())
    else {
        return Ok(false);
    };
    let reference = request.definition_ref.as_deref();
    let eligible = if devdesk_core::tool_selected("material.process.local_render", reference)? {
        (2..=3).contains(&pins.len()) && !material_v4::needed(&request.arguments)
    } else if devdesk_core::tool_selected("material.process.plan_render", reference)? {
        if material_v4::needed(&request.arguments) {
            material_v4::render_pins(&request.arguments["plan"], &pins)
        } else {
            (2..=3).contains(&pins.len())
        }
    } else {
        false
    };
    Ok(eligible
        && pins
            .iter()
            .all(|m| m.project_id == request.project_id && !m.purpose.starts_with("holdout:")))
}

pub(crate) fn recovery_fingerprint(request: &devdesk_core::PlatformToolRequest) -> Option<String> {
    // Without the factory catalog (never the case once a store is open) no revision is known
    // to render locally, so there is nothing to resume: the call is not recoverable here.
    if !local_render(request).ok()? {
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
        "documents.py",
        "office.py",
        "office_documents.py",
        "ocr_engines.py",
        "recognize.swift",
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
    let tag = if material_v4::needed(&request.arguments) {
        for name in material_v4::FILES {
            runtime.push(MaterialRef::digest(
                &std::fs::read(root.join("lib/materials").join(name)).ok()?,
            ));
        }
        "material-render/v2"
    } else {
        "material-render/v1"
    };
    Some(configuration_hash(&(tag, executable, runtime)))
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
            && result["sha256"] == reference.sha256
            && (plan["version"] != 2
                || (result["projection_digest"]
                    .as_str()
                    .is_some_and(devdesk_adapters::domain_packages::is_digest)
                    && params
                        .get("expected_projection")
                        .is_none_or(|v| *v == result["projection_digest"]))),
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

/// The local Docker daemon this Host uses, as a `unix:///` endpoint, so that an
/// isolated child (a trial Host with its own `HOME`) reaches the same daemon.
/// `DOCKER_HOST` wins; otherwise the current Docker context is asked (Docker
/// Desktop keeps its socket under the user's home, not `/var/run`). Remote
/// endpoints are never handed on.
pub(crate) fn docker_endpoint() -> Option<String> {
    let endpoint = std::env::var("DOCKER_HOST").ok().or_else(|| {
        let output = std::process::Command::new("docker")
            .args([
                "context",
                "inspect",
                "--format",
                "{{.Endpoints.docker.Host}}",
            ])
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    })?;
    local_docker_endpoint(endpoint)
}

/// Only a local Unix socket is handed to a child process.
fn local_docker_endpoint(endpoint: String) -> Option<String> {
    endpoint.starts_with("unix:///").then_some(endpoint)
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    fn shell(script: &str) -> Result<Vec<u8>> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        execute_with_timeout(command, vec![], 64, Duration::from_millis(1500))
    }

    #[test]
    fn a_run_that_reports_progress_may_outlast_the_limit_and_a_silent_one_may_not() {
        let working = "for i in 1 2 3 4; do echo devdesk-progress >&2; sleep 0.7; done; echo done";
        assert_eq!(shell(working).unwrap(), b"done\n");
        let error = shell("echo other >&2; sleep 6; echo late").unwrap_err();
        assert_eq!(error.code, "timeout");
    }

    #[test]
    fn a_failed_start_still_reports_its_first_diagnostic_bytes() {
        let error = shell("echo broken >&2; exit 3").unwrap_err();
        assert!(error.message.contains("broken"), "{}", error.message);
    }
}

#[cfg(test)]
mod docker_endpoint_tests {
    use super::local_docker_endpoint;

    #[test]
    fn only_a_local_socket_is_handed_to_a_trial_host() {
        let desktop = "unix:///Users/someone/.docker/run/docker.sock".to_owned();
        assert_eq!(local_docker_endpoint(desktop.clone()), Some(desktop));
        assert_eq!(local_docker_endpoint("tcp://10.0.0.2:2376".into()), None);
        assert_eq!(local_docker_endpoint("ssh://builder".into()), None);
    }
}

pub(crate) fn execute(command: Command, input: Vec<u8>, limit: u64) -> Result<Vec<u8>> {
    execute_with_timeout(command, input, limit, Duration::from_secs(90))
}

/// A long managed run writes this line to stderr each time it got further (progress.py in the
/// SDK). The time limit then only ends a run that has stopped, however much work it was given.
const PROGRESS: &[u8] = b"devdesk-progress\n";

/// Keeps the first bytes of stderr for a diagnosis and notes when progress was reported.
fn read_diagnostic(mut pipe: impl Read, last: &Mutex<Instant>) -> Vec<u8> {
    let (mut kept, mut chunk) = (Vec::new(), [0u8; 4096]);
    while let Ok(count @ 1..) = pipe.read(&mut chunk) {
        let part = &chunk[..count];
        if part.windows(PROGRESS.len()).any(|w| w == PROGRESS) {
            *last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
        let room = 4096usize.saturating_sub(kept.len());
        kept.extend_from_slice(&part[..count.min(room)]);
    }
    kept
}

/// Runs a managed process. `timeout` counts from its start or its last reported progress.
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
    let out = std::thread::spawn(move || {
        let mut out = vec![];
        stdout
            .take(limit.saturating_add(1))
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let progress = Arc::new(Mutex::new(Instant::now()));
    let diagnostic = {
        let progress = progress.clone();
        std::thread::spawn(move || read_diagnostic(stderr, &progress))
    };
    let expired = || {
        let last = *progress.lock().unwrap_or_else(|e| e.into_inner());
        last.elapsed() >= timeout
    };
    let status = loop {
        if STOP.with_borrow(|v| {
            v.as_ref()
                .is_some_and(|b| b.load(std::sync::atomic::Ordering::Acquire))
        }) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = writer.join();
            let _ = out.join();
            let _ = diagnostic.join();
            return Err(err("cancelled", "材料执行已停止"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !expired() => std::thread::sleep(Duration::from_millis(20)),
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
    let details = diagnostic.join().unwrap_or_default();
    require(bytes.len() as u64 <= limit, "处理器输出超过限额")?;
    if !status.success() && bytes.is_empty() {
        return Err(err(
            "extension_unavailable",
            format!("处理器退出 {status} {}", String::from_utf8_lossy(&details)),
        ));
    }
    Ok(bytes)
}

/// One operation ready to run. The Host has already decided who may run it, on which
/// materials and under which policy; an executor only computes the result.
pub(crate) struct Operation<'a> {
    pub name: &'a str,
    /// The processor input: `operation`, the materials (name, digest, base64 content) and
    /// the whitelisted parameters.
    pub input: Value,
    /// The resolved OCR policy, for the operations that use one.
    pub context: Option<&'a Value>,
}

/// Computes a material operation. The managed SDK is the only implementation today.
pub(crate) trait OperationExecutor: Send + Sync {
    fn run(&self, operation: &Operation<'_>) -> Result<Value>;
}

struct SdkProcessor;
impl OperationExecutor for SdkProcessor {
    fn run(&self, operation: &Operation<'_>) -> Result<Value> {
        debug_assert_eq!(operation.input["operation"], operation.name);
        run_with_context(&operation.input, operation.context)
    }
}

#[cfg(test)]
type SharedExecutor = Arc<dyn OperationExecutor>;

#[cfg(test)]
thread_local! {
    static TEST_EXECUTOR: std::cell::RefCell<Option<SharedExecutor>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `body` with `executor` in place of the SDK on this thread, so the Host's policy
/// (validation, replay, receipts, sealing) can be tested without a Python installation.
#[cfg(test)]
pub(crate) fn with_executor<R>(executor: SharedExecutor, body: impl FnOnce() -> R) -> R {
    struct Restore(Option<SharedExecutor>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_EXECUTOR.replace(self.0.take());
        }
    }
    let _registry = material_delegate::REGISTRY
        .read()
        .unwrap_or_else(|error| error.into_inner());
    let _restore = Restore(TEST_EXECUTOR.replace(Some(executor)));
    body()
}

/// Serves the operation from an extension when one is registered for it, else from the SDK.
fn serve(
    engine: &Engine,
    project: &str,
    key: &str,
    delegate: Option<&material_delegate::Delegate>,
    operation: &Operation<'_>,
) -> Result<Value> {
    match delegate {
        Some(delegate) => material_delegate::run(engine, project, key, delegate, operation),
        None => run_operation(operation),
    }
}

fn run_operation(operation: &Operation<'_>) -> Result<Value> {
    #[cfg(test)]
    if let Some(executor) = TEST_EXECUTOR.with_borrow(Clone::clone) {
        return executor.run(operation);
    }
    SdkProcessor.run(operation)
}

fn run_with_context(input: &Value, context: Option<&Value>) -> Result<Value> {
    let root = sdk_root()?;
    let script = root.join(if material_v4::needed(input) {
        "lib/materials/run_v4.py"
    } else {
        "lib/materials/run.py"
    });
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
    if let Some(context) = context {
        // The managed SDK consumes this before starting any subprocess.
        // Never forward credentials in the tool request, audit or response.
        cmd.env("DEVDESK_OCR_CONTEXT", context.to_string());
        // Private CA bundle for an enterprise OCR gateway. The Host operator
        // supplies it independently of the package, request, and policy API.
        if let Some(path) = std::env::var_os("DEVDESK_OCR_CA_FILE").map(PathBuf::from) {
            require(path.is_absolute() && path.is_file(), "OCR 信任根配置无效")?;
            cmd.env("SSL_CERT_FILE", path);
        }
    }
    let recognizing = input["operation"] == "recognize";
    let timeout = if recognizing {
        recognition_batches::process_timeout(input)
    } else {
        Duration::from_secs(90)
    };
    let bytes = execute_with_timeout(
        cmd,
        serde_json::to_vec(input).map_err(|_| err("invalid_params", "无法编码材料"))?,
        96 * 1024 * 1024,
        timeout,
    )
    .map_err(|error| match error.code.as_str() {
        "timeout" if recognizing => err(
            DEPENDENCY_UNAVAILABLE,
            "识别引擎没有在限定时间内返回，本次识别未产生任何结果。请确认识别引擎正常后重试",
        ),
        _ => error,
    })?;
    let mut value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| err("invalid_response", "材料处理器响应格式错误"))?;
    if value["ok"] != true {
        let failure = &value["error"];
        // A tool or engine that is missing or silent says nothing about the material.
        let code = match failure["code"].as_str() {
            Some("dependency_unavailable" | "missing_dependency") => DEPENDENCY_UNAVAILABLE,
            _ => "invalid_params",
        };
        return Err(
            err(code, failure["message"].as_str().unwrap_or("材料处理失败"))
                .with_context("material.process", failure.clone()),
        );
    }
    require(value["result"].is_object(), "材料处理器没有返回结果")?;
    let mut result = value["result"].take();
    if matches!(
        input["operation"].as_str(),
        Some("document_capabilities" | "ocr_options")
    ) {
        let ready = material_v4::installed(&root);
        result["material_version"] = json!(if ready { 4 } else { 3 });
        if ready {
            result["report_versions"] = json!([1, 2]);
            if let Some(ops) = result["operations"].as_array_mut() {
                ops.extend([json!("layout"), json!("extract")]);
            }
            if let Some(version) = context.and_then(|c| c.get("calibration_version")) {
                result["calibration_version"] = version.clone();
            }
        }
    }
    Ok(result)
}

/// Discover the public local runtime only. No project policy, images, paths,
/// network checks, or metered calls are needed to open the global catalog.
pub(crate) fn catalog(include_runtime: bool) -> Value {
    // The static inventory is usable before the local Python probe finishes.
    // Distinguish an omitted probe from an attempted but unavailable runtime.
    let runtime = include_runtime.then(|| {
        run_operation(&Operation {
            name: "document_capabilities",
            input: json!({"operation":"document_capabilities","materials":[]}),
            context: None,
        })
        .ok()
    });
    let services = [
        (
            "inspect",
            "Document Inspection",
            "Extract structured fields, line items, and source references from text, images, and office documents with missing-item and pagination markers.",
            &["inspect", "document_capabilities", "extract"][..],
        ),
        (
            "ocr",
            "OCR Recognition",
            "Extract regional source text, candidates, raw confidence scores, and optional calibrated scores via dedicated OCR models, vision LLMs, Apple Vision, or Tesseract. External dispatch requires project authorization.",
            &["ocr_options", "recognize"],
        ),
        (
            "pdf",
            "PDF Processing",
            "Read per-page text and scanned image layers, render selected regions, or merge PDF documents.",
            &["pdf_read", "pdf_render", "pdf_merge"],
        ),
        (
            "word",
            "Word Documents",
            "Read DOCX body text, tables, headers, footers, and image indexes; create documents or populate templates.",
            &["word_read", "word_write"],
        ),
        (
            "excel",
            "Excel Workbooks",
            "Read multi-sheet XLSX workbooks and cached formula values; populate template regions and verify via read-back.",
            &["sheet_read", "sheet_write", "workbook", "workbook_read"],
        ),
        (
            "image",
            "Image Processing",
            "Inspect image dimensions and orientation, select frames, detect anchor layouts, crop, apply perspective correction, and export PNG.",
            &["image_info", "image_transform", "layout"],
        ),
        (
            "report",
            "Report Generation",
            "Group records independently by business date, reconcile across tables, preview calculations, and verify rendered output via read-back.",
            &["preview", "render"],
        ),
    ];
    let mut result = json!({"handler":"material.process","version":4,
        "services":services.iter().map(|(id,name,description,operations)|json!({
            "id":id,"name":name,"description":description,"operations":operations
        })).collect::<Vec<_>>()});
    if let Some(probe) = runtime {
        result["runtime"] = json!(probe);
    }
    result
}

thread_local! {
    static STOP: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) };
}
/// Runs `work` on this thread so that raising `stop` ends the managed process it is waiting for.
pub(crate) fn stoppable<T>(
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    work: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            STOP.replace(None);
        }
    }
    let _reset = Reset;
    STOP.replace(Some(stop));
    work()
}
pub(crate) fn interruptible(
    engine: &Engine,
    project: &str,
    params: &Value,
    request_id: &str,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value> {
    stoppable(stop, || {
        process_scoped(engine, project, params, None, request_id)
    })
}
pub(crate) fn process(engine: &Engine, project: &str, params: &Value) -> Result<Value> {
    process_scoped(engine, project, params, None, "tool")
}

pub(crate) fn workflow_process(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<Value> {
    let mut input = request.arguments.clone();
    if material_v4::needed(&input) {
        let reference = request
            .caller
            .as_ref()
            .map(|c| c.tool_ref.as_str())
            .or(request.definition_ref.as_deref());
        require(
            devdesk_core::tool_selected("material.process.plan_render", reference)?,
            "此材料能力需要支持渲染计划的工具修订",
        )
        .map_err(Error::technical_not_applied)?;
    }
    input["command_id"] = json!(command_of(request));
    let issuer = match input["operation"].as_str() {
        Some("render") => Some(configuration_hash(request)),
        Some("workbook") => request.caller.as_ref().map(|caller| {
            format!(
                "{}:{}",
                request.instance_id,
                configuration_hash(&(&request.execution_id, &caller.tool_ref))
            )
        }),
        _ => None,
    };
    let mut result = process_scoped(
        engine,
        &request.project_id,
        &input,
        issuer,
        &request.execution_id,
    )?;
    if matches!(
        input["operation"].as_str(),
        Some("layout" | "recognize" | "pdf_render")
    ) && (devdesk_core::tool_selected(
        "material.process.plan_render",
        request.definition_ref.as_deref(),
    )? || devdesk_core::tool_selected(
        "material.process.plan_render",
        request.caller.as_ref().map(|c| c.tool_ref.as_str()),
    )?) {
        result["command_id"] = input["command_id"].clone();
    }
    if input["operation"] == "workbook" {
        result["command_id"] = input["command_id"].clone();
    }
    Ok(result)
}

/// Read the exact, project-scoped workbook result without running a material operation.
pub(crate) fn workbook_receipt(
    engine: &Engine,
    project: &str,
    instance: &str,
    command: &str,
    filename: &Value,
    workbook: &Value,
) -> Result<(MaterialRef, String)> {
    let entry = engine
        .store
        .extension_state_get(RECEIPTS, &receipt_key(project, command))?
        .ok_or_else(|| err("invalid_params", "工作簿生成回执不可追溯，请补取本项目回执"))?;
    let empty: Vec<MaterialRef> = Vec::new();
    let digest = configuration_hash(&(
        "workbook",
        &empty,
        &Value::Null,
        workbook,
        filename,
        &Value::Null,
    ));
    require(
        entry.value["digest"] == digest,
        "工作簿命令参数不符，请重新生成",
    )?;
    let issuer = entry.value["issuer"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "缺少授权步骤的工作簿生成回执，请补取"))?;
    require(
        issuer
            .rsplit_once(':')
            .is_some_and(|(owner, _)| owner == instance),
        "工作簿回执不属于本次接入流程，请由已获授权的步骤重新生成",
    )?;
    require(
        entry.value["operation"] == "workbook"
            && entry.value["result_digest"] == configuration_hash(&entry.value["result"]),
        "工作簿生成回执不符，请补取",
    )?;
    let output: MaterialRef = serde_json::from_value(entry.value["result"]["output"].clone())
        .map_err(|_| err("invalid_params", "工作簿回执缺少封存成品，请补取"))?;
    require(
        output.project_id == project && filename == &json!(output.name),
        "工作簿封存材料归属或文件名不符，请补取",
    )?;
    output.verify(&engine.read_material(&output)?)?;
    Ok((output, issuer.to_owned()))
}

const RECEIPTS: &str = "devdesk.material.process.v1";

/// The processor owns the intent/receipt pair. Its callers only need to
/// know whether they can safely settle a cancellation or retry.
pub(crate) fn awaiting_receipt(engine: &Engine, project: &str, command: &str) -> Result<bool> {
    let key = receipt_key(project, command);
    Ok(engine
        .store
        .extension_state_get(ocr_policy::INTENTS, &key)?
        .is_some()
        && engine.store.extension_state_get(RECEIPTS, &key)?.is_none())
}

fn command_of(request: &devdesk_core::PlatformToolRequest) -> String {
    if request.arguments["operation"] == "workbook"
        && let Some(caller) = &request.caller
    {
        // Retrying the same tool call keeps its identity. A second call from the
        // same authorized step deliberately generates the workbook again.
        let generation_id = (&caller.session_id, &caller.turn_id, &caller.call_id);
        return configuration_hash(&(&request.execution_id, generation_id, &request.arguments));
    }
    configuration_hash(&(&request.execution_id, &request.arguments))
}

/// Whether a call that ended with an error is known to have done nothing. Recognition writes
/// no file; what it can leave is a receipt, or a request that may be charged and is
/// announced before it is sent. The other operations either only read or write a file.
pub(crate) fn left_nothing(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<bool> {
    if request.arguments["operation"] != "recognize" {
        return Ok(false);
    }
    let key = receipt_key(&request.project_id, &command_of(request));
    for namespace in [RECEIPTS, ocr_policy::INTENTS] {
        if engine.store.extension_state_get(namespace, &key)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn receipt_key(project: &str, command: &str) -> String {
    configuration_hash(&(project, command))
}

fn process_scoped(
    engine: &Engine,
    project: &str,
    params: &Value,
    issuer: Option<String>,
    isolation: &str,
) -> Result<Value> {
    let began = Cell::new(false);
    process_from(engine, project, params, issuer, isolation, &began).map_err(|mut error| {
        // Refused before anything ran. An error that leaves this open would keep the
        // calling step from ever ending.
        if !began.get() && error.execution_failure.is_none() {
            error.execution_failure = Some(ExecutionFailureDisposition {
                kind: if error.code == "invalid_params" {
                    ExecutionFailureKind::Business
                } else {
                    ExecutionFailureKind::Technical
                },
                effect: ExecutionFailureEffect::NotApplied,
            });
        }
        error
    })
}

/// `began` turns true once this command has, or may have, done something: from there on an
/// error says itself what it left behind.
fn process_from(
    engine: &Engine,
    project: &str,
    params: &Value,
    issuer: Option<String>,
    isolation: &str,
    began: &Cell<bool>,
) -> Result<Value> {
    let id = params["command_id"]
        .as_str()
        .filter(|v| !v.trim().is_empty() && v.len() <= 256)
        .ok_or_else(|| err("invalid_params", "需要材料处理命令身份"))?;
    let operation = params["operation"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "需要材料操作"))?;
    material_operations::admit(operation, params)?;
    let extension = material_operations::produces(operation);
    let raw = params["materials"].as_array().into_iter().flatten();
    require(
        params.get("ocr").is_none() || operation == "recognize",
        "仅识别操作可选择 OCR 配置",
    )?;
    require(
        params.get("document").is_none_or(Value::is_object),
        "文档参数须为对象",
    )?;
    require(
        params.get("calibration").is_none()
            || (operation == "recognize"
                && params["ocr"].is_object()
                && params["calibration"].is_object()),
        "校准须指定 OCR 方案",
    )?;
    require(params.get("_evidence").is_none(), "不可直接传入识别回执")?;
    let refs = raw
        .enumerate()
        .map(|(index, item)| {
            if operation == "render" {
                return serde_json::from_value::<MaterialRef>(item.clone()).map_err(|_| {
                    err(
                        "invalid_params",
                        format!("materials[{index}] 渲染要求完整的封存材料引用"),
                    )
                });
            }
            let fields = item.as_object().ok_or_else(|| {
                err(
                    "invalid_params",
                    format!("materials[{index}] 应为材料引用对象"),
                )
            })?;
            let id = item["material_id"].as_str().ok_or_else(|| {
                err(
                    "invalid_params",
                    format!("缺少 materials[{index}].material_id"),
                )
            })?;
            let sha = item["sha256"]
                .as_str()
                .ok_or_else(|| err("invalid_params", format!("缺少 materials[{index}].sha256")))?;
            require(
                uuid::Uuid::parse_str(id).is_ok()
                    && devdesk_adapters::domain_packages::is_digest(sha),
                "需要材料编号和完整 SHA-256",
            )?;
            let reference = engine.describe_material(project, id)?;
            require(
                !reference.purpose.starts_with("holdout:"),
                "该材料不可用于当前操作",
            )?;
            require(reference.sha256 == sha, "材料摘要与封存原件不符")?;
            let canonical = json!(reference);
            require(
                fields
                    .iter()
                    .all(|(key, value)| canonical.get(key) == Some(value)),
                "材料元数据与封存原件不符，请原样复制引用或仅传材料编号和摘要",
            )?;
            Ok(reference)
        })
        .collect::<Result<Vec<_>>>()?;
    for item in &refs {
        require(item.project_id == project, "请使用当前项目的材料引用")?;
        require(
            !item.purpose.starts_with("holdout:"),
            "独立留验材料不可作为普通分析输入",
        )?;
        engine.validate_material(item)?;
    }
    let key = receipt_key(project, id);
    let context = match operation {
        "recognize" | "ocr_options" => {
            Some(ocr_policy::resolve(engine, project, params, &refs, &key)?)
        }
        _ => None,
    };
    // Resolved once: one command is served by one engine from here to the receipt.
    let delegate = material_delegate::delegate_for(operation);
    // Discovery must reflect the current installation and current grants.
    if matches!(operation, "ocr_options" | "document_capabilities") {
        return serve(
            engine,
            project,
            &key,
            delegate.as_ref(),
            &Operation {
                name: operation,
                input: json!({"operation":operation,"materials":[]}),
                context: context.as_ref(),
            },
        )
        .map_err(|error| unapplied(error, false));
    }
    let evidence = if matches!(operation, "layout" | "extract") {
        Some(material_v4::evidence(
            engine,
            &refs[0],
            &params["document"],
        )?)
    } else {
        None
    };
    if let Some(expected) = params.get("expected_projection") {
        require(
            operation == "render"
                && params["plan"]["version"] == 2
                && expected
                    .as_str()
                    .is_some_and(devdesk_adapters::domain_packages::is_digest),
            "试算摘要只适用于报表规则 v2 的制表请求",
        )?;
    }
    let align_form = operation == "recognize" && params["document"].get("form_frame").is_some();
    // Never expand a crop authorized for a remote OCR provider. Form alignment
    // is available only with engines of this machine, which hold no external grants.
    let own_engines = params.get("ocr").is_some_and(ocr_policy::on_device);
    if align_form {
        require(
            (params.get("ocr").is_none() || own_engines) && params.get("calibration").is_none(),
            "表格边框定位只支持本机识别引擎",
        )?;
    }
    let digest = match operation {
        "recognize" if align_form && own_engines => configuration_hash(&(
            "recognize/form-frame/2",
            &refs,
            &params["regions"],
            &params["document"]["form_frame"],
            &params["ocr"],
        )),
        "recognize" if align_form => configuration_hash(&(
            "recognize/form-frame/1",
            &refs,
            &params["regions"],
            &params["document"]["form_frame"],
        )),
        "render" if params.get("expected_projection").is_some() => configuration_hash(&(
            operation,
            &refs,
            &params["plan"],
            &params["day"],
            &params["expected_projection"],
        )),
        "recognize" if params.get("calibration").is_some() => configuration_hash(&(
            operation,
            &refs,
            &params["regions"],
            &params["ocr"],
            &params["calibration"],
        )),
        "inspect" | "preview" | "render" => {
            configuration_hash(&(operation, &refs, &params["plan"], &params["day"]))
        }
        "recognize" if params.get("ocr").is_some() => {
            configuration_hash(&(operation, &refs, &params["regions"], &params["ocr"]))
        }
        // Preserve earlier receipts for existing packages.
        "recognize" | "workbook" | "workbook_read" => configuration_hash(&(
            operation,
            &refs,
            &params["regions"],
            &params["workbook"],
            &params["filename"],
            &params["range"],
        )),
        _ => configuration_hash(&(operation, &refs, &params["document"], &params["filename"])),
    };
    let output_name = if let Some(ext) = extension {
        Some(
            params["filename"]
                .as_str()
                .filter(|name| {
                    name.ends_with(ext)
                        && name.len() > ext.len()
                        && name.len() <= 128
                        && !name.contains(['/', '\\'])
                        && !name.chars().any(char::is_control)
                })
                .ok_or_else(|| err("invalid_params", format!("参数 filename 须是以 {ext} 结尾的文件名，不超过 128 字节，不含路径和控制字符")))?,
        )
    } else {
        None
    };
    let namespace = RECEIPTS;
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
        if prior.get("result_digest").is_some()
            || (operation == "recognize" && params.get("ocr").is_some())
        {
            require(
                prior["result_digest"] == configuration_hash(&prior["result"]),
                "材料回执已损坏",
            )?;
        }
        if let Some(value) = prior["result"].get("output") {
            let reference: MaterialRef = serde_json::from_value(value.clone())
                .map_err(|_| err("storage", "原成品引用损坏"))?;
            engine.validate_material(&reference)?;
        }
        Ok(prior["result"].clone())
    };
    if let Some(prior) = engine.store.extension_state_get(namespace, &key)? {
        began.set(true);
        return replay(prior.value);
    }
    // An extension is handed the pinned references and reads what it needs through the Host;
    // the SDK is handed the bytes. Reading before any billable intent is persisted keeps a
    // damaged original from blocking a retry.
    let materials = if delegate.is_some() {
        refs.iter()
            .map(|item| Ok(json!(item)))
            .collect::<Result<Vec<_>>>()?
    } else {
        refs.iter().map(|item| {
            let bytes=engine.read_material(item)?;
            item.verify(&bytes)?;
            Ok(json!({"name":item.name,"sha256":item.sha256,"content_base64":STANDARD.encode(bytes)}))
        }).collect::<Result<Vec<_>>>()?
    };
    let mut input = json!({"operation":operation,"materials":materials});
    if let Some(value) = evidence {
        input["_evidence"] = value;
    }
    for k in [
        "calibration",
        "expected_projection",
        "plan",
        "day",
        "regions",
        "workbook",
        "range",
        "document",
        "filename",
    ] {
        if let Some(v) = params.get(k) {
            input[k] = v.clone()
        }
    }
    // Persist intent before the first potentially billable request. Unknown
    // outcomes require reconciliation, never an automatic second request.
    began.set(true);
    let metered = context.as_ref().is_some_and(|c| c["metered"] == true);
    let _permit = if metered {
        let permit = ocr_policy::acquire(project, context.as_ref().unwrap())?;
        engine
            .store
            .extension_state_put(
                ocr_policy::INTENTS,
                &key,
                Some(0),
                &json!({"digest":digest,"ocr":params["ocr"],"project":project,"binding":context.as_ref().and_then(|ctx|ctx.get("binding")),"images":refs.len(),"regions":params["regions"].as_array().map_or(1,Vec::len)}),
            )
            .map_err(|e| {
                if e.retryable_conflict() {
                    err("blocked", "OCR 请求已发起，需先核对原回执，避免重复计费")
                } else {
                    e
                }
            })?;
        Some(permit)
    } else {
        None
    };
    // The isolated processor has no access to project storage. A rejected
    // input cannot have produced a project artifact. Do not extend this
    // classification past seal_material or to an unknown storage failure.
    let call = |input: Value| {
        // Each SDK batch can disclose another set of crops. Recheck before
        // dispatch. A later revocation cannot retract already-sent batches.
        if metered {
            ocr_policy::validate_revision(project, &params["ocr"]).map_err(|_| {
                err(DEPENDENCY_UNAVAILABLE, "OCR 授权已变更，本批次未派发")
                    .with_context("material.process", json!({"sent":false}))
            })?;
        }
        serve(
            engine,
            project,
            &key,
            delegate.as_ref(),
            &Operation {
                name: operation,
                input,
                context: context.as_ref(),
            },
        )
    };
    let served = if operation == "recognize" {
        let sizes: Vec<u64> = refs.iter().map(|item| item.size).collect();
        recognition_batches::run(&input, &sizes, call)
    } else {
        call(input).map_err(|error| Box::new((error, false)))
    };
    let result = match served {
        Ok(result) => result,
        Err(failure) => {
            let (error, earlier) = *failure;
            let billable = metered && (earlier || may_have_been_sent(&error));
            if metered && !billable {
                ocr_policy::withdraw_intent(engine, &key)?;
            }
            return Err(unapplied(error, billable));
        }
    };
    let result = seal_result(
        engine,
        project,
        isolation,
        params,
        operation,
        &refs,
        (output_name, extension),
        delegate.is_some(),
        result,
    )?;
    let mut record = json!({"digest":digest,"result":result});
    if matches!(operation, "recognize" | "layout" | "extract" | "pdf_render") {
        record["sources"] = json!(refs);
        record["operation"] = json!(operation);
        if operation == "pdf_render" {
            record["whole_page"] = json!(
                params["document"].get("rect").is_none()
                    && params["document"].get("quad").is_none()
            );
        }
        if let Some(binding) = context.as_ref().and_then(|ctx| ctx.get("binding")) {
            record["binding"] = binding.clone();
        }
        if let Some(selector) = params.get("ocr") {
            record["ocr"] = selector.clone();
        }
    }
    if operation == "workbook" && issuer.is_some() {
        record["operation"] = json!(operation);
    }
    if operation == "render" || record.get("operation").is_some() {
        record["result_digest"] = json!(configuration_hash(&result));
    }
    if operation == "render" || (operation == "workbook" && issuer.is_some()) {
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

/// Whether a metered provider may have received a request. Only the processor can rule it out.
fn may_have_been_sent(error: &Error) -> bool {
    error.code != DEPENDENCY_UNAVAILABLE
        || !error
            .context
            .iter()
            .any(|item| item.operation == "material.process" && item.details["sent"] == false)
}

/// States that a failed operation left nothing behind, and whose failure it was: the input's
/// (business) or something outside the platform's (technical, worth retrying). A request a
/// provider may charge for keeps an unknown effect until its receipt is reconciled.
fn unapplied(mut error: Error, billable: bool) -> Error {
    if billable {
        return if error.code == DEPENDENCY_UNAVAILABLE {
            error.technical_unknown()
        } else {
            error
        };
    }
    if error.execution_failure.is_some() {
        return error;
    }
    let kind = match error.code.as_str() {
        "invalid_params" => ExecutionFailureKind::Business,
        DEPENDENCY_UNAVAILABLE | "extension_unavailable" | "timeout" => {
            ExecutionFailureKind::Technical
        }
        _ => return error,
    };
    error.execution_failure = Some(ExecutionFailureDisposition {
        kind,
        effect: ExecutionFailureEffect::NotApplied,
    });
    error
}

/// What the Host requires of an executor's result before it becomes a receipt: the report
/// product is read back and sealed, OCR receipts must cover exactly the inputs, and a produced
/// document must have the container its name promises. Only then is it bounded and returned.
#[allow(clippy::too_many_arguments)]
fn seal_result(
    engine: &Engine,
    project: &str,
    isolation: &str,
    params: &Value,
    operation: &str,
    refs: &[MaterialRef],
    (output_name, extension): (Option<&str>, Option<&str>),
    delegated: bool,
    mut result: Value,
) -> Result<Value> {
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
        for file in refs {
            engine.validate_material(file)?;
        }
        let name = format!("report-{}.xlsx", params["day"].as_str().unwrap_or("output"));
        result["output"] =
            json!(engine.seal_scoped_material(project, &name, "result", isolation, &bytes)?);
        render_pin(project, params, &result)?;
    }
    if operation == "recognize" {
        let outputs = result["materials"]
            .as_array_mut()
            .ok_or_else(|| err("invalid_response", "缺少 OCR 材料回执"))?;
        require(outputs.len() == refs.len(), "OCR 材料回执数量不一致")?;
        for (out, source) in outputs.iter_mut().zip(refs) {
            require(out["sha256"] == source.sha256, "OCR 材料摘要不一致")?;
            out["material_id"] = json!(source.material_id);
            out["revision"] = json!(source.revision);
        }
    }
    if let Some(name) = output_name {
        let output = if delegated {
            delegated_product(engine, project, refs, name, extension, &result)?
        } else {
            sdk_product(
                engine,
                project,
                isolation,
                refs,
                name,
                extension,
                &mut result,
            )?
        };
        result["output"] = json!(output);
    }
    require(result.get("output_base64").is_none(), "意外的二进制输出")?;
    // Recognition is not bounded here: its size follows the images and regions that were asked
    // for, and each engine call already bounds what it returns.
    require(
        operation == "recognize"
            || serde_json::to_vec(&result).is_ok_and(|v| v.len() <= 1024 * 1024),
        "分析结果超过限额，请拆分材料",
    )?;
    Ok(result)
}

/// Whether `bytes` have the container the output name promises.
fn container_matches(extension: Option<&str>, bytes: &[u8]) -> bool {
    match extension {
        Some(".xlsx" | ".docx") => bytes.starts_with(b"PK\x03\x04"),
        Some(".pdf") => bytes.starts_with(b"%PDF-"),
        Some(".png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        _ => false,
    }
}

/// The SDK returns the bytes; the Host checks and seals them.
fn sdk_product(
    engine: &Engine,
    project: &str,
    isolation: &str,
    refs: &[MaterialRef],
    name: &str,
    extension: Option<&str>,
    result: &mut Value,
) -> Result<MaterialRef> {
    let encoded = result["output_base64"]
        .as_str()
        .ok_or_else(|| err("invalid_response", "处理器未返回文档"))?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| err("invalid_response", "文档编码无效"))?;
    require(
        result["sha256"] == MaterialRef::digest(&bytes)
            && result["verified"] == true
            && container_matches(extension, &bytes),
        "文档格式、回读或摘要校验失败",
    )?;
    result.as_object_mut().unwrap().remove("output_base64");
    for file in refs {
        engine.validate_material(file)?;
    }
    engine.seal_scoped_material(project, name, "result", isolation, &bytes)
}

/// An extension has already written the product through `host.material.put`. Whatever it
/// claims, the Host reads the file back through the current grant and applies the same
/// checks as for the SDK, and the reference must be exactly the file this command asked for.
fn delegated_product(
    engine: &Engine,
    project: &str,
    refs: &[MaterialRef],
    name: &str,
    extension: Option<&str>,
    result: &Value,
) -> Result<MaterialRef> {
    require(
        result.get("output_base64").is_none(),
        "扩展应通过 host.material.put 写出文档，而不是内联返回",
    )?;
    let output: MaterialRef = serde_json::from_value(result["output"].clone())
        .map_err(|_| err("invalid_response", "扩展未返回成品材料引用"))?;
    require(
        output.project_id == project && output.purpose == "result" && output.name == name,
        "成品引用必须是本次命令要求的结果文件",
    )?;
    let bytes = engine.read_material(&output)?;
    output.verify(&bytes)?;
    require(
        result["sha256"] == output.sha256
            && result["verified"] == true
            && container_matches(extension, &bytes),
        "文档格式、回读或摘要校验失败",
    )?;
    for file in refs {
        engine.validate_material(file)?;
    }
    Ok(output)
}

#[cfg(test)]
#[path = "material_chain_tests.rs"]
mod material_chain;
#[cfg(test)]
#[path = "material_package_tests.rs"]
mod material_package;
#[cfg(test)]
#[path = "material_recovery_tests.rs"]
mod material_recovery;
#[cfg(test)]
#[path = "material_seam_tests.rs"]
mod material_seam;
#[cfg(test)]
#[path = "recognition_tests.rs"]
mod recognition_tests;
