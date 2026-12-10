//! Signed out-of-process L1 extension host protocol (`ExternalProcessExtension`).
//!
//! Enables external third parties to deliver native L1 extensions as standalone executables
//! without recompiling `devdesk-host`. Every external extension goes through:
//! 1. Manifest + executable SHA-256 verification (symlink/traversal rejected).
//! 2. Offline RFC 8032 Ed25519 signature verification against `domain_trusted_keys`.
//! 3. Pre-registration permission review with TOCTOU `review_digest` guard.
//! 4. `extension.describe` JSON-RPC 2.0 handshake over bounded NDJSON stdin/stdout.
//! 5. Dynamic registration into `devdesk_core::register_platform_extension(...)`.
use super::*;
use crate::domain_packages::signature::{self, TrustedKey};
use base64::Engine as _;
use devdesk_core::{
    ExtensionContext, ExtensionDescriptor, ExtensionReconcileOutcome, ExtensionToolPlan,
    ExtensionToolResult, PlatformExtension, PlatformToolRequest, RegisteredHandler, ToolSemantics,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Write},
    path::{Component, Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::Duration,
};
use uuid::Uuid;

pub const EXTERNAL_EXTENSION_SIGNING_DOMAIN: &[u8] = b"devdesk-external-extension-v1\n";
pub const MAX_EXTERNAL_EXTENSIONS: usize = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalHandlerSpec {
    pub name: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub requires_network: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalExtensionManifest {
    pub format: u32,
    pub id: String,
    pub version: u32,
    #[serde(default = "default_privileged")]
    pub privileged: bool,
    pub executable: String,
    pub executable_sha256: String,
    #[serde(default)]
    pub handlers: Vec<ExternalHandlerSpec>,
    #[serde(default)]
    pub rpc_methods: Vec<String>,
    #[serde(default)]
    pub core_inputs: Vec<String>,
}

fn default_privileged() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalExtensionSignature {
    pub algorithm: String,
    pub key_id: String,
    pub publisher: String,
    pub public_key: String,
    pub payload_digest: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalSignatureReport {
    pub status: String,
    pub payload_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn is_ext_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && s.as_bytes()[0].is_ascii_alphanumeric()
}

fn safe_relative_exec_path(root: &Path, rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    require(
        !rel.is_empty() && !p.is_absolute(),
        "扩展可执行路径必须为相对路径",
    )?;
    for comp in p.components() {
        require(
            matches!(comp, Component::Normal(_)),
            "扩展可执行路径不允许 .. 或根目录穿越",
        )?;
    }
    let full = root.join(p);
    reject_symlink(&full)?;
    require(full.is_file(), "扩展声明的可执行文件不存在")?;
    Ok(full)
}

pub fn canonical_extension_digest(manifest_bytes: &[u8], executable_sha256: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"manifest.json\0");
    hasher.update(sha256_hex(manifest_bytes).as_bytes());
    hasher.update(b"\nexecutable\0");
    hasher.update(executable_sha256.as_bytes());
    hasher.update(b"\n");
    let mut out = String::with_capacity(64);
    for b in hasher.finalize() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

struct VerifiedBundle {
    manifest: ExternalExtensionManifest,
    exec_path: PathBuf,
    review: Value,
    review_digest: String,
    sig_status: String,
}

fn verify_bundle(dir: &Path, trusted_keys: &[TrustedKey]) -> Result<VerifiedBundle> {
    reject_symlink(dir)?;
    require(dir.is_dir(), "外部扩展目录不存在")?;
    let manifest_path = dir.join("extension.json");
    reject_symlink(&manifest_path)?;
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|_| err("invalid_params", "外部扩展缺少 extension.json 清单"))?;
    let manifest: ExternalExtensionManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| err("invalid_params", format!("外部扩展清单无效：{e}")))?;
    require(
        manifest.format == 1,
        "外部扩展清单格式版本不受支持（仅支持 format=1）",
    )?;
    require(
        is_ext_ident(&manifest.id) && manifest.version >= 1 && !manifest.id.starts_with("core."),
        "外部扩展 id 或 version 无效",
    )?;
    require(
        manifest.handlers.len() <= 32
            && manifest.rpc_methods.len() <= 32
            && manifest.core_inputs.len() <= 16,
        "外部扩展声明的处理器或 RPC 数量超出上限",
    )?;
    let prefix = format!("{}.", manifest.id);
    for h in &manifest.handlers {
        require(
            is_ext_ident(&h.name) && h.name.starts_with(&prefix),
            format!(
                "外部扩展处理器 {} 必须位于 {} 命名空间下",
                h.name, manifest.id
            ),
        )?;
    }
    for rpc in &manifest.rpc_methods {
        require(
            is_ext_ident(rpc) && rpc.starts_with(&prefix),
            format!("外部扩展 RPC {} 必须位于 {} 命名空间下", rpc, manifest.id),
        )?;
    }
    let exec_path = safe_relative_exec_path(dir, &manifest.executable)?;
    let exec_bytes = fs::read(&exec_path).map_err(storage)?;
    let actual_exec_sha = sha256_hex(&exec_bytes);
    if actual_exec_sha != manifest.executable_sha256 {
        return Err(err(
            "extension_executable_tampered",
            "外部扩展可执行文件 SHA-256 与清单声明不符（文件可能被篡改）",
        ));
    }

    let payload_digest = canonical_extension_digest(&manifest_bytes, &actual_exec_sha);
    let sig_path = dir.join("extension.sig.json");
    let sig_report = if sig_path.exists() {
        reject_symlink(&sig_path)?;
        let sig_bytes = fs::read(&sig_path).map_err(storage)?;
        let sig: ExternalExtensionSignature = serde_json::from_slice(&sig_bytes).map_err(|e| {
            err(
                "extension_signature_invalid",
                format!("外部扩展签名文件无效：{e}"),
            )
        })?;
        if sig.algorithm != "ed25519" || sig.payload_digest != payload_digest {
            return Err(err(
                "extension_signature_invalid",
                "外部扩展签名算法或内容摘要不匹配",
            ));
        }
        let pk_raw = base64::engine::general_purpose::STANDARD
            .decode(sig.public_key.trim())
            .map_err(|_| err("extension_signature_invalid", "签名公钥 Base64 无效"))?;
        let sig_raw = base64::engine::general_purpose::STANDARD
            .decode(sig.signature.trim())
            .map_err(|_| err("extension_signature_invalid", "签名 Base64 无效"))?;
        if pk_raw.len() != 32 || sig_raw.len() != 64 {
            return Err(err(
                "extension_signature_invalid",
                "Ed25519 公钥或签名长度无效",
            ));
        }
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&pk_raw);
        let mut sig_arr = [0u8; 64];
        sig_arr.copy_from_slice(&sig_raw);
        let mut msg =
            Vec::with_capacity(EXTERNAL_EXTENSION_SIGNING_DOMAIN.len() + payload_digest.len());
        msg.extend_from_slice(EXTERNAL_EXTENSION_SIGNING_DOMAIN);
        msg.extend_from_slice(payload_digest.as_bytes());
        if !signature::ed25519_verify(&pk, &msg, &sig_arr) {
            return Err(err(
                "extension_signature_invalid",
                "外部扩展 Ed25519 签名校验失败",
            ));
        }
        let trusted_match = trusted_keys
            .iter()
            .find(|k| k.public_key.trim() == sig.public_key.trim());
        let (status, publisher, key_id) = match trusted_match {
            Some(t) => ("trusted".to_owned(), t.publisher.clone(), t.key_id.clone()),
            None => ("self_signed".to_owned(), sig.publisher, sig.key_id),
        };
        ExternalSignatureReport {
            status,
            payload_digest: payload_digest.clone(),
            key_id: Some(key_id),
            publisher: Some(publisher),
            public_key: Some(sig.public_key),
        }
    } else {
        ExternalSignatureReport {
            status: "unsigned".into(),
            payload_digest: payload_digest.clone(),
            key_id: None,
            publisher: None,
            public_key: None,
        }
    };

    let mut risk_flags = BTreeSet::<&'static str>::new();
    risk_flags.insert("external_process_execution");
    if manifest.privileged {
        risk_flags.insert("privileged_extension");
    }
    if manifest.handlers.iter().any(|h| h.requires_network) {
        risk_flags.insert("network_handler");
    }
    match sig_report.status.as_str() {
        "unsigned" => {
            risk_flags.insert("unsigned_extension");
        }
        "self_signed" => {
            risk_flags.insert("untrusted_signer");
        }
        _ => {}
    }

    let body = json!({
        "extension": {
            "id": manifest.id,
            "version": manifest.version,
            "privileged": manifest.privileged,
            "executable": manifest.executable,
            "executable_sha256": actual_exec_sha,
        },
        "signature": sig_report,
        "handlers": manifest.handlers,
        "rpc_methods": manifest.rpc_methods,
        "core_inputs": manifest.core_inputs,
        "risk_flags": risk_flags.into_iter().collect::<Vec<_>>(),
    });
    let review_digest = sha256_hex(body.to_string().as_bytes());
    let mut review = body;
    review["review_digest"] = json!(review_digest);
    let sig_status = review["signature"]["status"]
        .as_str()
        .unwrap_or("unsigned")
        .to_owned();
    Ok(VerifiedBundle {
        manifest,
        exec_path,
        review,
        review_digest,
        sig_status,
    })
}

struct ProcessBridge {
    child: Child,
    stdin: Option<ChildStdin>,
    responses: mpsc::Receiver<std::io::Result<String>>,
}

impl Drop for ProcessBridge {
    fn drop(&mut self) {
        let _ = self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl ProcessBridge {
    fn spawn(exec_path: &Path) -> Result<Self> {
        let mut cmd = Command::new(exec_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| {
            err(
                "extension_unavailable",
                format!("无法启动外部扩展进程 {}：{e}", exec_path.display()),
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| err("extension_failed", "外部扩展缺少标准输入"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| err("extension_failed", "外部扩展缺少标准输出"))?;
        let (tx, rx) = mpsc::sync_channel::<std::io::Result<String>>(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if line.len() > MAX_RESPONSE_BYTES {
                            let _ = tx.send(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "response exceeded 2 MiB limit",
                            )));
                            break;
                        }
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin: Some(stdin),
            responses: rx,
        })
    }

    fn rpc(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = Uuid::new_v4().to_string();
        let bytes =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
                .map_err(storage)?;
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| err("extension_failed", "外部扩展输入通道已关闭"))?;
        stdin
            .write_all(&bytes)
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .map_err(|e| err("extension_failed", format!("写入外部扩展失败：{e}")))?;
        let line = self
            .responses
            .recv_timeout(timeout)
            .map_err(|_| err("extension_timeout", format!("外部扩展调用 {method} 超时")))?
            .map_err(|e| err("extension_failed", format!("读取外部扩展响应失败：{e}")))?;
        let reply: Value = serde_json::from_str(&line)
            .map_err(|_| err("extension_failed", "外部扩展响应不是有效 JSON-RPC"))?;
        if reply["id"] != id || reply["jsonrpc"] != "2.0" {
            return Err(err("extension_failed", "外部扩展响应请求 ID 不匹配"));
        }
        if let Some(error) = reply.get("error") {
            let code = error["data"]["code"].as_str().unwrap_or("extension_failed");
            let msg = error["message"].as_str().unwrap_or("外部扩展执行拒绝");
            return Err(err(code, msg));
        }
        reply
            .get("result")
            .cloned()
            .ok_or_else(|| err("extension_failed", "外部扩展缺少 result 字段"))
    }
}

/// Out-of-process L1 extension implementing the standard `devdesk_core::PlatformExtension` SPI.
pub struct ExternalProcessExtension {
    id: &'static str,
    descriptor: ExtensionDescriptor,
    rpc_methods: &'static [&'static str],
    exec_path: PathBuf,
    expected_sha256: String,
    bridge: Mutex<Option<ProcessBridge>>,
}

impl ExternalProcessExtension {
    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let mut guard = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            // Re-verify executable SHA-256 on every fresh spawn.
            let exec_bytes = fs::read(&self.exec_path).map_err(storage)?;
            if sha256_hex(&exec_bytes) != self.expected_sha256 {
                return Err(err(
                    "extension_executable_tampered",
                    "外部扩展可执行文件在运行期间被修改",
                ));
            }
            *guard = Some(ProcessBridge::spawn(&self.exec_path)?);
        }
        let bridge = guard.as_mut().expect("bridge initialized");
        let res = bridge.rpc(method, params, timeout);
        if let Err(ref e) = res
            && matches!(e.code.as_str(), "extension_timeout" | "extension_failed")
        {
            // Kill tainted/hung subprocess so next call starts cleanly.
            *guard = None;
        }
        res
    }

    pub fn shutdown(&self) {
        let mut guard = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

impl PlatformExtension for ExternalProcessExtension {
    fn id(&self) -> &'static str {
        self.id
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![self.descriptor.clone()]
    }

    fn owns_rpc(&self, method: &str) -> bool {
        self.rpc_methods.contains(&method)
    }

    fn prepare_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
    ) -> Result<ExtensionToolPlan> {
        let out = self.call(
            "extension.prepare_tool",
            json!({
                "project_id": ctx.project_id,
                "handler": request.definition.qualified_name,
                "execution_id": request.execution_id,
                "owner_id": request.owner_id,
                "arguments": request.arguments,
            }),
            CALL_TIMEOUT,
        )?;
        Ok(ExtensionToolPlan {
            plan: out.get("plan").cloned().unwrap_or(out),
            read_set: devdesk_core::concurrency::ReadSet::default(),
            changes: Vec::new(),
        })
    }

    fn execute_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
        plan: &Value,
    ) -> Result<ExtensionToolResult> {
        let out = self.call(
            "extension.execute_tool",
            json!({
                "project_id": ctx.project_id,
                "handler": request.definition.qualified_name,
                "execution_id": request.execution_id,
                "owner_id": request.owner_id,
                "arguments": request.arguments,
                "plan": plan,
            }),
            CALL_TIMEOUT,
        )?;
        match out["status"].as_str().unwrap_or("completed") {
            "completed" => Ok(ExtensionToolResult::Completed(
                out.get("output").cloned().unwrap_or(Value::Null),
            )),
            "pending" => Ok(ExtensionToolResult::Pending),
            "failed" => Err(err(
                out["code"].as_str().unwrap_or("extension_failed"),
                out["message"].as_str().unwrap_or("外部扩展执行失败"),
            )),
            other => Err(err(
                "extension_failed",
                format!("外部扩展返回未知执行状态：{other}"),
            )),
        }
    }

    fn reconcile_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
        plan: &Value,
    ) -> Result<ExtensionReconcileOutcome> {
        let out = self.call(
            "extension.reconcile_tool",
            json!({
                "project_id": ctx.project_id,
                "handler": request.definition.qualified_name,
                "execution_id": request.execution_id,
                "plan": plan,
            }),
            CALL_TIMEOUT,
        )?;
        match out["verdict"].as_str().unwrap_or("unknown") {
            "completed" | "applied" => Ok(ExtensionReconcileOutcome::Completed(
                out.get("output").cloned().unwrap_or(Value::Null),
            )),
            "pending" => Ok(ExtensionReconcileOutcome::Pending),
            _ => Ok(ExtensionReconcileOutcome::Unknown(
                out["reason"]
                    .as_str()
                    .unwrap_or("外部扩展尚未确认外部副作用状态")
                    .to_owned(),
            )),
        }
    }

    fn dispatch_rpc(
        &self,
        ctx: &ExtensionContext<'_>,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        if !self.rpc_methods.contains(&method) {
            return Ok(None);
        }
        let out = self.call(
            "extension.dispatch_rpc",
            json!({
                "project_id": ctx.project_id,
                "method": method,
                "params": params,
            }),
            CALL_TIMEOUT,
        )?;
        Ok(Some(out))
    }
}

struct RegisteredExternalMeta {
    id: String,
    version: u32,
    review: Value,
    instance: Arc<ExternalProcessExtension>,
}

static EXTERNAL_REGISTRY: LazyLock<Mutex<BTreeMap<String, RegisteredExternalMeta>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn intern_static(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Pre-registration read-only verification & permission review of an external L1 extension directory.
pub fn review_external_extension(dir: &Path, trusted_keys: &[TrustedKey]) -> Result<Value> {
    Ok(verify_bundle(dir, trusted_keys)?.review)
}

/// Verifies signature + SHA-256 + TOCTOU `approved_review_digest`, handshakes with the external
/// executable, and dynamically registers it into `devdesk_core::register_platform_extension`.
pub fn register_external_extension(
    dir: &Path,
    trusted_keys: &[TrustedKey],
    approved_review_digest: Option<&str>,
    require_trusted_signature: bool,
) -> Result<Value> {
    let verified = verify_bundle(dir, trusted_keys)?;
    if require_trusted_signature {
        if verified.sig_status == "unsigned" {
            return Err(err(
                "extension_signature_required",
                "当前策略要求外部 L1 扩展必须携带受信任的 Ed25519 签名",
            ));
        }
        if verified.sig_status != "trusted" {
            return Err(err(
                "extension_signature_untrusted",
                "外部 L1 扩展签名公钥不在受信任发布者列表中",
            ));
        }
    }
    if let Some(expected) = approved_review_digest
        && expected != verified.review_digest
    {
        return Err(err(
            "extension_review_mismatch",
            "外部 L1 扩展权限审阅摘要与已确认摘要不符",
        ));
    }

    let mut reg = EXTERNAL_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = reg.get(&verified.manifest.id) {
        if existing.version == verified.manifest.version {
            return Ok(existing.review.clone());
        }
        return Err(err(
            "conflict",
            format!("外部 L1 扩展 {} 已注册", verified.manifest.id),
        ));
    }
    require(
        reg.len() < MAX_EXTERNAL_EXTENSIONS,
        "动态外部 L1 扩展数量已达上限（32）",
    )?;

    // Handshake BEFORE leaking descriptors or mutating global registry.
    let mut bridge = ProcessBridge::spawn(&verified.exec_path)?;
    let described = bridge.rpc("extension.describe", json!({}), HANDSHAKE_TIMEOUT)?;
    let expected_handlers: BTreeSet<&str> = verified
        .manifest
        .handlers
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    let advertised_handlers: BTreeSet<&str> = described["handlers"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let expected_rpcs: BTreeSet<&str> = verified
        .manifest
        .rpc_methods
        .iter()
        .map(String::as_str)
        .collect();
    let advertised_rpcs: BTreeSet<&str> = described["rpc_methods"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    require(
        described["id"].as_str() == Some(verified.manifest.id.as_str())
            && described["version"].as_u64() == Some(u64::from(verified.manifest.version))
            && advertised_handlers == expected_handlers
            && advertised_rpcs == expected_rpcs,
        "外部 L1 扩展握手声明与签名清单不符",
    )?;

    let ext_id = intern_static(verified.manifest.id.clone());
    let handlers: Vec<RegisteredHandler> = verified
        .manifest
        .handlers
        .iter()
        .map(|h| {
            let mut semantics = if h.read_only {
                ToolSemantics::read_only()
            } else {
                ToolSemantics::standard()
            };
            semantics.requires_network = h.requires_network;
            RegisteredHandler {
                name: intern_static(h.name.clone()),
                semantics,
            }
        })
        .collect();
    let core_inputs: Vec<&'static str> = verified
        .manifest
        .core_inputs
        .iter()
        .map(|c| intern_static(c.clone()))
        .collect();
    let rpc_methods: &'static [&'static str] = Box::leak(
        verified
            .manifest
            .rpc_methods
            .iter()
            .map(|r| intern_static(r.clone()))
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let descriptor = ExtensionDescriptor {
        id: ext_id,
        version: verified.manifest.version,
        handlers,
        core_inputs,
        core_input_selections: Vec::new(),
        hooks: Vec::new(),
        resources: Vec::new(),
        provided_inputs: Vec::new(),
        protected_workspace_paths: Vec::new(),
        privileged: verified.manifest.privileged,
    };

    let ext = Arc::new(ExternalProcessExtension {
        id: ext_id,
        descriptor,
        rpc_methods,
        exec_path: verified.exec_path,
        expected_sha256: verified.manifest.executable_sha256,
        bridge: Mutex::new(Some(bridge)),
    });
    devdesk_core::register_platform_extension(ext.clone())?;
    let review = verified.review.clone();
    reg.insert(
        verified.manifest.id.clone(),
        RegisteredExternalMeta {
            id: verified.manifest.id,
            version: verified.manifest.version,
            review: review.clone(),
            instance: ext,
        },
    );
    Ok(review)
}

pub fn list_external_extensions() -> Value {
    let reg = EXTERNAL_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let items: Vec<Value> = reg
        .values()
        .map(|m| {
            json!({
                "id": m.id,
                "version": m.version,
                "review": m.review,
            })
        })
        .collect();
    json!({ "extensions": items })
}

pub fn shutdown_external_extensions() {
    let reg = EXTERNAL_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    for meta in reg.values() {
        meta.instance.shutdown();
    }
}
