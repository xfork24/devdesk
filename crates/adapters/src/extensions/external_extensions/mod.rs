//! Signed out-of-process L1 extension host protocol (`ExternalProcessExtension`).
//!
//! Enables external third parties to deliver native L1 extensions as standalone executables
//! without recompiling `devdesk-host`. Every external extension goes through:
//! 1. Manifest + executable SHA-256 verification (symlink/traversal rejected).
//! 2. Offline RFC 8032 Ed25519 signature verification against `domain_trusted_keys`.
//! 3. Pre-registration permission review with TOCTOU `review_digest` guard.
//! 4. `extension.describe` JSON-RPC 2.0 handshake over bounded NDJSON stdin/stdout.
//! 5. Dynamic registration into `devdesk_core::register_platform_extension(...)`.
pub(crate) mod builtin;
mod process_bridge;
mod providers;
pub(crate) mod registry;
mod tool_records;
use super::*;
use crate::domain_packages::signature::{self, TrustedKey};
use base64::Engine as _;
use devdesk_core::{
    ExtensionContext, ExtensionDescriptor, ExtensionReconcileOutcome, ExtensionToolPlan,
    ExtensionToolResult, PlatformExtension, PlatformToolRequest, RegisteredHandler, ToolSemantics,
};
use process_bridge::ProcessBridge;
pub(crate) use registry::SCHEMA as EXTERNAL_EXTENSION_SCHEMA;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
    sync::{Arc, Condvar, LazyLock, Mutex},
    time::{Duration, Instant},
};

pub const EXTERNAL_EXTENSION_SIGNING_DOMAIN: &[u8] = b"devdesk-external-extension-v1\n";
pub const MAX_EXTERNAL_EXTENSIONS: usize = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_CONCURRENCY: u32 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalHandlerSpec {
    pub name: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub requires_network: bool,
    // The fields below are skipped while default, so the review digest of a manifest written
    // before they existed does not change.
    /// The step needs a frozen execution runtime (harness and sandbox) in the workflow plan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_runtime_lease: bool,
    /// How the engine recovers a call whose outcome is unknown.
    #[serde(
        default,
        skip_serializing_if = "tool_records::ExternalReconciliation::is_none"
    )]
    pub reconciliation: tool_records::ExternalReconciliation,
    /// `[input port, field]`: the step is skipped when that workflow input field is `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional_when_input_field_null: Option<[String; 2]>,
    /// The handler may seal files it produces as project materials (`host.material.put`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes_materials: bool,
    /// Seconds one call of this handler may take, 1 to 600. The default is 30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxProfile {
    #[default]
    Restricted,
    Unsandboxed,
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
    pub sandbox_profile: SandboxProfile,
    #[serde(default)]
    pub requires_network: bool,
    #[serde(default)]
    pub handlers: Vec<ExternalHandlerSpec>,
    #[serde(default)]
    pub rpc_methods: Vec<String>,
    #[serde(default)]
    pub core_inputs: Vec<String>,
    #[serde(default)]
    pub core_input_selections: Vec<String>,
    #[serde(default)]
    pub workspace_leases: bool,
    #[serde(default)]
    pub tick_stage: bool,
    #[serde(default)]
    pub on_entity_purge: bool,
    /// Tool records published for the handlers, so packages and Agents can call them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<tool_records::ExternalToolSpec>,
    /// Further files the executable needs next to it (libraries, models, scripts), as
    /// bundle-relative path to SHA-256. The signed manifest pins every one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, String>,
    /// How many calls may run at once, each in its own process. One by default: an extension
    /// that keeps state in memory sees every call. More processes cost memory and start-up time,
    /// so the signed manifest asks for them and the review shows it.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub concurrency: u32,
    /// Earlier versions this one can stand in for, so packages that require them keep working
    /// after an upgrade. Each must be lower than `version`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub satisfies: Vec<u32>,
}

fn one() -> u32 {
    1
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

impl ExternalExtensionManifest {
    fn network_enabled(&self) -> bool {
        self.requires_network || self.handlers.iter().any(|handler| handler.requires_network)
    }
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
    let mut full = root.to_path_buf();
    for component in p.components() {
        full.push(component.as_os_str());
        reject_symlink(&full)?;
    }
    require(full.is_file(), "扩展声明的可执行文件不存在")?;
    full.canonicalize().map_err(storage)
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
    root: PathBuf,
    exec_path: PathBuf,
    exec_bytes: Vec<u8>,
    files: Vec<BundleFile>,
    review: Value,
    review_digest: String,
    sig_status: String,
}

/// One extra file of a bundle, as found on disk when it was verified.
struct BundleFile {
    relative: String,
    bytes: Vec<u8>,
}

const MAX_BUNDLE_FILES: usize = 256;
const MAX_BUNDLE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BUNDLE_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

/// Reads and checks every extra file the manifest pins. Called at registration and again at
/// each process launch, so a file changed on disk in between is never executed.
fn verify_files(
    root: &Path,
    executable: &str,
    declared: &BTreeMap<String, String>,
) -> Result<Vec<BundleFile>> {
    require(
        declared.len() <= MAX_BUNDLE_FILES,
        "外部扩展声明的附加文件数量超出上限",
    )?;
    let mut total = 0u64;
    let mut files = Vec::with_capacity(declared.len());
    for (relative, expected) in declared {
        require(
            relative != executable
                && relative != "extension.json"
                && relative != "extension.sig.json"
                && expected.len() == 64
                && expected.bytes().all(|b| b.is_ascii_hexdigit()),
            format!("外部扩展附加文件 {relative} 声明无效"),
        )?;
        let path = safe_relative_exec_path(root, relative)?;
        let bytes = read_bundle_file(&path, MAX_BUNDLE_FILE_BYTES)?;
        total += bytes.len() as u64;
        require(
            total <= MAX_BUNDLE_TOTAL_BYTES,
            "外部扩展附加文件总量超出上限",
        )?;
        if sha256_hex(&bytes) != expected.to_ascii_lowercase() {
            return Err(err(
                "extension_executable_tampered",
                format!("外部扩展附加文件 {relative} 的 SHA-256 与清单声明不符"),
            ));
        }
        files.push(BundleFile {
            relative: relative.clone(),
            bytes,
        });
    }
    Ok(files)
}

fn verify_bundle(dir: &Path, trusted_keys: &[TrustedKey]) -> Result<VerifiedBundle> {
    reject_symlink(dir)?;
    require(dir.is_dir(), "外部扩展目录不存在")?;
    let dir = dir.canonicalize().map_err(storage)?;
    let manifest_path = dir.join("extension.json");
    let manifest_bytes = read_bundle_file(&manifest_path, 128 * 1024)?;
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
        (1..=MAX_CONCURRENCY).contains(&manifest.concurrency),
        "外部扩展的并发数须在 1 到 8 之间",
    )?;
    require(
        manifest.satisfies.len() <= 8
            && manifest
                .satisfies
                .iter()
                .all(|older| (1..manifest.version).contains(older))
            && manifest.satisfies.iter().collect::<BTreeSet<_>>().len() == manifest.satisfies.len(),
        "外部扩展声明的兼容版本须互不相同，且低于本版本",
    )?;
    // Ticks, workspace leases and entity purges address one running instance.
    require(
        manifest.concurrency == 1
            || !(manifest.tick_stage || manifest.workspace_leases || manifest.on_entity_purge),
        "声明并发的扩展不能同时使用周期任务、工作区租约或实体清理",
    )?;
    require(
        manifest.handlers.len() <= 32
            && manifest.rpc_methods.len() <= 32
            && manifest.core_inputs.len() <= 16,
        "外部扩展声明的处理器或 RPC 数量超出上限",
    )?;
    tool_records::validate(&manifest)?;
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
    for name in &manifest.core_inputs {
        require(
            is_ext_ident(name) && name.starts_with(&prefix),
            "外部扩展输入必须位于自己的命名空间",
        )?;
    }
    require(
        manifest
            .core_input_selections
            .iter()
            .all(|name| manifest.core_inputs.contains(name)),
        "外部扩展只能为已声明的内核输入要求选择参数",
    )?;
    let exec_path = safe_relative_exec_path(&dir, &manifest.executable)?;
    let exec_bytes = read_bundle_file(&exec_path, MAX_EXECUTABLE_BYTES)?;
    let actual_exec_sha = sha256_hex(&exec_bytes);
    if actual_exec_sha != manifest.executable_sha256 {
        return Err(err(
            "extension_executable_tampered",
            "外部扩展可执行文件 SHA-256 与清单声明不符（文件可能被篡改）",
        ));
    }

    let files = verify_files(&dir, &manifest.executable, &manifest.files)?;
    let payload_digest = canonical_extension_digest(&manifest_bytes, &actual_exec_sha);
    let sig_path = dir.join("extension.sig.json");
    let sig_report = if sig_path.exists() {
        let sig_bytes = read_bundle_file(&sig_path, 16 * 1024)?;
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
    if manifest.network_enabled() {
        risk_flags.insert("network_handler");
    }
    if manifest.handlers.iter().any(|h| h.writes_materials) {
        risk_flags.insert("writes_project_materials");
    }
    if manifest.sandbox_profile == SandboxProfile::Unsandboxed {
        risk_flags.insert("sandbox_disabled");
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
            "sandbox_profile":manifest.sandbox_profile,
            "requires_network":manifest.network_enabled(),
        },
        "signature": sig_report,
        "handlers": manifest.handlers,
        "rpc_methods": manifest.rpc_methods,
        "core_inputs": manifest.core_inputs,
        "core_input_selections": manifest.core_input_selections,
        "workspace_leases": manifest.workspace_leases,
        "tick_stage": manifest.tick_stage,
        "on_entity_purge": manifest.on_entity_purge,
        "risk_flags": risk_flags.into_iter().collect::<Vec<_>>(),
    });
    let mut body = body;
    // Only present when declared, so the review digest of an older manifest is unchanged.
    if !manifest.files.is_empty() {
        body["files"] = json!(manifest.files);
    }
    if !manifest.tools.is_empty() {
        body["tools"] = json!(manifest.tools);
    }
    if manifest.concurrency > 1 {
        body["concurrency"] = json!(manifest.concurrency);
    }
    if !manifest.satisfies.is_empty() {
        body["satisfies"] = json!(manifest.satisfies);
    }
    let review_digest = sha256_hex(body.to_string().as_bytes());
    let mut review = body;
    review["review_digest"] = json!(review_digest);
    let sig_status = review["signature"]["status"]
        .as_str()
        .unwrap_or("unsigned")
        .to_owned();
    Ok(VerifiedBundle {
        manifest,
        root: dir,
        exec_path,
        exec_bytes,
        files,
        review,
        review_digest,
        sig_status,
    })
}

/// Out-of-process L1 extension implementing the standard `devdesk_core::PlatformExtension` SPI.
pub struct ExternalProcessExtension {
    id: String,
    descriptor: ExtensionDescriptor,
    rpc_methods: Vec<String>,
    exec_path: PathBuf,
    bundle_root: PathBuf,
    executable: String,
    declared_files: BTreeMap<String, String>,
    timeouts: BTreeMap<String, Duration>,
    writers: BTreeSet<String>,
    sandbox_profile: SandboxProfile,
    requires_network: bool,
    expected_sha256: String,
    execution_revision: String,
    workspace_leases: bool,
    tick_stage: bool,
    on_entity_purge: bool,
    bundle: Option<devdesk_core::ConfigurationBundle>,
    concurrency: usize,
    bridge: Mutex<BridgeSlot>,
    available: Condvar,
}

/// The processes of one extension. Up to `concurrency` calls run at once, each owning a process
/// while it runs; a finished call returns its process to `idle` unless it failed or timed out.
struct BridgeSlot {
    running: usize,
    stopping: bool,
    idle: Vec<ProcessBridge>,
}

#[derive(Clone, Copy)]
enum StateAccess {
    ReadOnly,
    ReadWrite,
}

type StateContext<'a> = Option<(&'a ExtensionContext<'a>, StateAccess)>;

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| err("extension_timeout", "外部扩展调用超时"))
}

fn field_base64(params: &Value) -> Result<&str> {
    params["content_base64"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "写出材料需要 content_base64"))
}

/// The materials a tool call names in its arguments, which is all the call may read.
fn material_grants(arguments: &Value) -> Vec<MaterialRef> {
    fn collect(value: &Value, depth: usize, found: &mut Vec<MaterialRef>) {
        if depth > 8 || found.len() >= 64 {
            return;
        }
        match value {
            Value::Object(map) => {
                if let Ok(reference) = serde_json::from_value::<MaterialRef>(value.clone()) {
                    found.push(reference);
                } else {
                    map.values()
                        .for_each(|item| collect(item, depth + 1, found));
                }
            }
            Value::Array(items) => items
                .iter()
                .for_each(|item| collect(item, depth + 1, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    collect(arguments, 0, &mut found);
    found
}

const MATERIAL_CHUNK_BYTES: usize = 1024 * 1024;
const MAX_UPLOADS: usize = 8;

/// What one call may do with materials: read those its arguments name, and write only when its
/// handler is declared a writer and runs with write access.
#[derive(Default)]
struct MaterialScope {
    grants: Vec<MaterialRef>,
    may_write: bool,
}

struct Upload {
    name: String,
    purpose: String,
    bytes: Vec<u8>,
}

/// Per-call material state: the bytes most recently read, so chunked reads do not re-open the
/// file, and the files being written. Dropped with the call, so nothing half-written is sealed.
#[derive(Default)]
struct MaterialState {
    cache: Mutex<Option<(String, Arc<Vec<u8>>)>>,
    uploads: Mutex<BTreeMap<String, Upload>>,
}

impl ExternalProcessExtension {
    fn timeout_for(&self, handler: &str) -> Duration {
        self.timeouts.get(handler).copied().unwrap_or(CALL_TIMEOUT)
    }

    fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        state: StateContext<'_>,
    ) -> Result<Value> {
        self.call_with_scope(method, params, timeout, state, &MaterialScope::default())
    }

    fn call_with_scope(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        state: StateContext<'_>,
        scope: &MaterialScope,
    ) -> Result<Value> {
        let materials = MaterialState::default();
        // Waiting for a free process does not use the call's own time: a call that queued behind
        // others would otherwise time out before it ran. The wait is bounded by the same budget.
        let queued_until = Instant::now() + timeout;
        let mut process = {
            let slot = self
                .bridge
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let (mut slot, _) = self
                .available
                .wait_timeout_while(slot, remaining(queued_until)?, |slot| {
                    slot.running >= self.concurrency && !slot.stopping
                })
                .unwrap_or_else(|error| error.into_inner());
            if slot.stopping {
                return Err(err("extension_unavailable", "外部扩展正在退出"));
            }
            if slot.running >= self.concurrency {
                return Err(err("extension_timeout", "等待外部扩展执行槽超时"));
            }
            slot.running += 1;
            slot.idle.pop()
        };
        let deadline = Instant::now() + timeout;
        let result = (|| {
            if process.is_none() {
                process = Some(self.launch_with_deadline(None, deadline)?);
            }
            process.as_ref().expect("bridge initialized").rpc(
                method,
                params,
                remaining(deadline)?,
                |method, params| self.host_callback(state, scope, &materials, method, params),
            )
        })();
        let mut slot = self
            .bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !slot.stopping
            && !result.as_ref().is_err_and(|error| {
                matches!(
                    error.code.as_str(),
                    "extension_timeout" | "extension_failed"
                )
            })
            && let Some(process) = process.take()
        {
            slot.idle.push(process);
        }
        drop(process);
        slot.running -= 1;
        self.available.notify_all();
        result
    }

    fn launch(&self, workspace: Option<&Path>) -> Result<ProcessBridge> {
        self.launch_with_deadline(workspace, Instant::now() + HANDSHAKE_TIMEOUT)
    }

    fn launch_with_deadline(
        &self,
        workspace: Option<&Path>,
        deadline: Instant,
    ) -> Result<ProcessBridge> {
        let exec_bytes = read_bundle_file(&self.exec_path, MAX_EXECUTABLE_BYTES)?;
        if sha256_hex(&exec_bytes) != self.expected_sha256 {
            return Err(err(
                "extension_executable_tampered",
                "外部扩展可执行文件在运行期间被修改",
            ));
        }
        let files = verify_files(&self.bundle_root, &self.executable, &self.declared_files)?;
        remaining(deadline)?;
        let bridge = ProcessBridge::spawn(
            executable_name(&self.exec_path)?,
            &exec_bytes,
            &files,
            self.sandbox_profile,
            self.requires_network,
            workspace,
        )?;
        handshake(
            &bridge,
            &self.descriptor,
            &self.rpc_methods,
            remaining(deadline)?.min(HANDSHAKE_TIMEOUT),
        )?;
        Ok(bridge)
    }

    /// One bounded chunk of a sealed material the current call names in its arguments.
    fn read_material_chunk(
        &self,
        context: &ExtensionContext<'_>,
        scope: &MaterialScope,
        state: &MaterialState,
        params: &Value,
    ) -> Result<Value> {
        let (Some(id), Some(sha)) = (params["material_id"].as_str(), params["sha256"].as_str())
        else {
            return Err(err("invalid_params", "读取材料需要 material_id 与 sha256"));
        };
        let reference = scope
            .grants
            .iter()
            .find(|item| item.material_id == id && item.sha256 == sha)
            .filter(|item| Some(item.project_id.as_str()) == context.project_id)
            .ok_or_else(|| err("permission_denied", "本次调用的参数没有授权该材料"))?;
        let reader = context
            .materials
            .ok_or_else(|| err("permission_denied", "宿主没有提供材料读取"))?;
        let bytes = {
            let mut cached = state
                .cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            match cached.as_ref().filter(|(key, _)| key == sha) {
                Some((_, bytes)) => bytes.clone(),
                None => {
                    let bytes = Arc::new(reader.read_material(reference)?);
                    *cached = Some((sha.to_owned(), bytes.clone()));
                    bytes
                }
            }
        };
        let offset = params["offset"].as_u64().unwrap_or(0) as usize;
        let wanted = params["max_bytes"]
            .as_u64()
            .map_or(MATERIAL_CHUNK_BYTES, |n| {
                (n as usize).min(MATERIAL_CHUNK_BYTES)
            });
        require(wanted > 0 && offset <= bytes.len(), "材料读取范围无效")?;
        let end = (offset + wanted).min(bytes.len());
        Ok(json!({
            "name":reference.name,"media_type":reference.media_type,
            "size":bytes.len(),"sha256":reference.sha256,"offset":offset,
            "content_base64":base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]),
            "eof":end == bytes.len()
        }))
    }

    /// One sequential chunk of a file the extension produced. The last chunk seals it as a
    /// project material under this extension's isolation key and returns the reference.
    fn put_material_chunk(
        &self,
        context: &ExtensionContext<'_>,
        scope: &MaterialScope,
        state: &MaterialState,
        params: &Value,
    ) -> Result<Value> {
        if !scope.may_write {
            return Err(err(
                "permission_denied",
                "该处理器没有声明或没有获得写出材料的权限",
            ));
        }
        let project = context
            .project_id
            .ok_or_else(|| err("permission_denied", "写出材料需要项目作用域"))?;
        let access = context
            .materials
            .ok_or_else(|| err("permission_denied", "宿主没有提供材料封存"))?;
        let invalid = |message: &str| err("invalid_params", message.to_owned());
        let field = |name: &str| {
            params[name]
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= 255)
                .ok_or_else(|| invalid(&format!("写出材料需要 {name}")))
        };
        let (upload_id, name, purpose) = (field("upload_id")?, field("name")?, field("purpose")?);
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(field_base64(params)?)
            .map_err(|_| invalid("材料分块不是有效的 Base64"))?;
        if chunk.len() > MATERIAL_CHUNK_BYTES {
            return Err(invalid("材料分块超过 1 MiB"));
        }
        let offset = params["offset"]
            .as_u64()
            .ok_or_else(|| invalid("写出材料需要 offset"))? as usize;
        let mut uploads = state
            .uploads
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let held: usize = uploads.values().map(|upload| upload.bytes.len()).sum();
        if !uploads.contains_key(upload_id) && uploads.len() >= MAX_UPLOADS {
            return Err(invalid("一次调用最多同时写出 8 个材料"));
        }
        let upload = uploads
            .entry(upload_id.to_owned())
            .or_insert_with(|| Upload {
                name: name.to_owned(),
                purpose: purpose.to_owned(),
                bytes: Vec::new(),
            });
        if upload.name != name || upload.purpose != purpose || upload.bytes.len() != offset {
            return Err(invalid("材料分块必须按顺序写入同一个文件"));
        }
        if held + chunk.len() > MaterialRef::MAX_BYTES {
            return Err(invalid("一次调用写出的材料合计不超过 64 MiB"));
        }
        upload.bytes.extend_from_slice(&chunk);
        if params["last"] != true {
            return Ok(json!({"received":upload.bytes.len()}));
        }
        let upload = uploads.remove(upload_id).expect("upload in progress");
        drop(uploads);
        let isolation = format!("extension:{}", self.id);
        let sealed = access.seal_material(
            project,
            &upload.name,
            &upload.purpose,
            &isolation,
            &upload.bytes,
        )?;
        Ok(json!({"material":sealed}))
    }

    fn host_callback(
        &self,
        state: StateContext<'_>,
        scope: &MaterialScope,
        materials: &MaterialState,
        method: &str,
        params: &Value,
    ) -> Result<Value> {
        let (context, access) =
            state.ok_or_else(|| err("permission_denied", "该扩展调用没有状态权限"))?;
        match method {
            "host.material.read" => {
                return self.read_material_chunk(context, scope, materials, params);
            }
            "host.material.put" => {
                return self.put_material_chunk(context, scope, materials, params);
            }
            _ => {}
        }
        let store = context.state();
        let key = || {
            params["key"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "扩展状态需要 key"))
        };
        match method {
            "host.state.list" => {
                let prefix = params["prefix"].as_str();
                let limit = params["limit"].as_u64().unwrap_or(7).clamp(1, 7) as usize;
                serde_json::to_value(store.extension_state_list(&self.id, prefix, limit)?)
                    .map_err(storage)
            }
            "host.state.get" => {
                serde_json::to_value(store.extension_state_get(&self.id, key()?)?).map_err(storage)
            }
            "host.state.put" | "host.state.delete" => {
                if !matches!(access, StateAccess::ReadWrite) {
                    return Err(err("permission_denied", "该扩展调用只有状态读取权限"));
                }
                let key = key()?;
                let expected = params["expected_revision"].as_u64().ok_or_else(|| {
                    err("invalid_params", "修改扩展状态需要非负 expected_revision")
                })?;
                if method == "host.state.delete" {
                    return Ok(
                        json!({"deleted":store.extension_state_delete(&self.id, key, Some(expected))?}),
                    );
                }
                let value = params
                    .get("value")
                    .ok_or_else(|| err("invalid_params", "扩展状态需要 value"))?;
                require(
                    value.to_string().len() <= 256 * 1024,
                    "扩展状态超出大小上限",
                )?;
                serde_json::to_value(store.extension_state_put(
                    &self.id,
                    key,
                    Some(expected),
                    value,
                )?)
                .map_err(storage)
            }
            _ => Err(err("permission_denied", "外部扩展未获得该回调权限")),
        }
    }

    fn enabled_for_project(&self, context: &ExtensionContext<'_>) -> Result<bool> {
        match (context.project_id, context.domain_reader) {
            (Some(project), Some(reader)) => {
                // The package may name this version or an earlier one it satisfies.
                for reference in self.descriptor.references() {
                    if reader.extension_enabled(project, &reference)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            _ => Ok(true),
        }
    }

    pub fn shutdown(&self) {
        let mut slot = self
            .bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        slot.stopping = true;
        self.available.notify_all();
        let mut slot = self
            .available
            .wait_while(slot, |slot| slot.running > 0)
            .unwrap_or_else(|error| error.into_inner());
        slot.idle.clear();
    }
}

impl PlatformExtension for ExternalProcessExtension {
    fn id(&self) -> &str {
        &self.id
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![self.descriptor.clone()]
    }

    fn execution_revision(&self) -> Option<&str> {
        Some(&self.execution_revision)
    }

    fn configuration_bundle(&self) -> Option<devdesk_core::ConfigurationBundle> {
        self.bundle.clone()
    }

    fn core_input_provider(
        self: Arc<Self>,
        name: &str,
    ) -> Option<Arc<dyn devdesk_core::CoreInputProvider>> {
        Some(providers::input_provider(self, name))
    }

    fn workspace_provider(
        self: Arc<Self>,
        reference: &str,
    ) -> Option<Arc<dyn devdesk_core::WorkspaceLeaseProvider>> {
        self.workspace_leases
            .then(|| providers::workspace_provider(self, reference))
    }

    fn declared_rpc_methods(&self) -> &[String] {
        &self.rpc_methods
    }

    fn has_periodic_tick(&self) -> bool {
        self.tick_stage
    }

    fn owns_rpc(&self, method: &str) -> bool {
        self.rpc_methods.iter().any(|owned| owned == method)
    }

    fn prepare_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
    ) -> Result<ExtensionToolPlan> {
        let out = self.call_with_scope(
            "extension.prepare_tool",
            json!({
                "project_id": ctx.project_id,
                "handler": request.definition.qualified_name,
                "execution_id": request.execution_id,
                "owner_id": request.owner_id,
                "arguments": request.arguments,
            }),
            self.timeout_for(&request.definition.qualified_name),
            Some((ctx, StateAccess::ReadOnly)),
            &MaterialScope {
                grants: material_grants(&request.arguments),
                may_write: false,
            },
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
        let access = if self.descriptor.handlers.iter().any(|handler| {
            handler.name == request.definition.qualified_name
                && handler.semantics.read_only_agent_call
        }) {
            StateAccess::ReadOnly
        } else {
            StateAccess::ReadWrite
        };
        let out = self.call_with_scope(
            "extension.execute_tool",
            json!({
                "project_id": ctx.project_id,
                "handler": request.definition.qualified_name,
                "execution_id": request.execution_id,
                "owner_id": request.owner_id,
                "arguments": request.arguments,
                "plan": plan,
            }),
            self.timeout_for(&request.definition.qualified_name),
            Some((ctx, access)),
            &MaterialScope {
                grants: material_grants(&request.arguments),
                may_write: matches!(access, StateAccess::ReadWrite)
                    && self.writers.contains(&request.definition.qualified_name),
            },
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
            self.timeout_for(&request.definition.qualified_name),
            Some((ctx, StateAccess::ReadOnly)),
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

    fn tick_stage(&self, ctx: &ExtensionContext<'_>) -> Result<bool> {
        if !self.tick_stage || !self.enabled_for_project(ctx)? {
            return Ok(false);
        }
        let response = self.call(
            "extension.tick_stage",
            json!({"project_id":ctx.project_id}),
            CALL_TIMEOUT,
            Some((ctx, StateAccess::ReadWrite)),
        )?;
        response
            .as_bool()
            .ok_or_else(|| err("extension_failed", "外部扩展调度结果需要布尔值"))
    }

    fn on_entity_purge(&self, ctx: &ExtensionContext<'_>, request: &Value) -> Result<()> {
        if self.on_entity_purge && self.enabled_for_project(ctx)? {
            self.call(
                "extension.on_entity_purge",
                json!({"project_id":ctx.project_id,"request":request}),
                CALL_TIMEOUT,
                Some((ctx, StateAccess::ReadWrite)),
            )?;
        }
        Ok(())
    }

    fn dispatch_rpc(
        &self,
        ctx: &ExtensionContext<'_>,
        method: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        if !self.rpc_methods.iter().any(|owned| owned == method) {
            return Ok(None);
        }
        if !self.enabled_for_project(ctx)? {
            return Err(err(
                "extension_unavailable",
                "项目所属领域包没有声明此 RPC 所需的外部扩展",
            ));
        }
        let out = self.call(
            "extension.dispatch_rpc",
            json!({
                "project_id": ctx.project_id,
                "method": method,
                "params": params,
            }),
            CALL_TIMEOUT,
            Some((ctx, StateAccess::ReadWrite)),
        )?;
        Ok(Some(out))
    }
}

const MAX_EXECUTABLE_BYTES: u64 = 256 * 1024 * 1024;

fn read_bundle_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(storage)?;
    let metadata = file.metadata().map_err(storage)?;
    require(
        metadata.is_file() && metadata.len() <= max_bytes,
        "外部扩展文件类型或大小不受支持",
    )?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    require(bytes.len() as u64 <= max_bytes, "外部扩展文件超过大小上限")?;
    Ok(bytes)
}

pub fn review_external_extension(dir: &Path, trusted_keys: &[TrustedKey]) -> Result<Value> {
    Ok(verify_bundle(dir, trusted_keys)?.review)
}

fn authorize_bundle(
    verified: &VerifiedBundle,
    approved_review_digest: Option<&str>,
    require_trusted_signature: bool,
) -> Result<()> {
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

    if verified.manifest.sandbox_profile == SandboxProfile::Unsandboxed
        && approved_review_digest.is_none()
    {
        return Err(err(
            "extension_review_required",
            "无沙箱扩展需要确认权限审阅摘要",
        ));
    }
    Ok(())
}

fn executable_name(path: &Path) -> Result<&std::ffi::OsStr> {
    path.file_name()
        .ok_or_else(|| err("invalid_params", "缺少外部扩展可执行文件名"))
}

fn handshake(
    bridge: &ProcessBridge,
    descriptor: &ExtensionDescriptor,
    rpc_methods: &[String],
    timeout: Duration,
) -> Result<()> {
    let described = bridge.rpc("extension.describe", json!({}), timeout, |_, _| {
        Err(err("permission_denied", "扩展握手没有宿主回调权限"))
    })?;
    fn agrees(value: &Value, expected: impl Iterator<Item = String>) -> bool {
        let expected: BTreeSet<_> = expected.collect();
        let Some(advertised) = value.as_array() else {
            return expected.is_empty() && value.is_null();
        };
        let observed: BTreeSet<_> = advertised
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        observed.len() == advertised.len() && expected == observed
    }
    require(
        described["id"].as_str() == Some(descriptor.id.as_ref())
            && described["version"].as_u64() == Some(u64::from(descriptor.version))
            && agrees(
                &described["handlers"],
                descriptor.handlers.iter().map(|item| item.name.to_string()),
            )
            && agrees(&described["rpc_methods"], rpc_methods.iter().cloned()),
        "外部 L1 扩展握手声明与签名清单不符",
    )
}

fn build_instance(verified: &VerifiedBundle) -> Result<Arc<ExternalProcessExtension>> {
    let ext_id = verified.manifest.id.clone();
    let handlers: Vec<RegisteredHandler> = verified
        .manifest
        .handlers
        .iter()
        .map(|h| RegisteredHandler {
            name: h.name.clone().into(),
            semantics: tool_records::semantics(h, verified.manifest.network_enabled()),
        })
        .collect();
    let core_inputs = verified
        .manifest
        .core_inputs
        .iter()
        .cloned()
        .map(Into::into)
        .collect();
    let rpc_methods = verified.manifest.rpc_methods.clone();
    let descriptor = ExtensionDescriptor {
        id: ext_id.clone().into(),
        version: verified.manifest.version,
        handlers,
        core_inputs,
        core_input_selections: verified
            .manifest
            .core_input_selections
            .iter()
            .cloned()
            .map(Into::into)
            .collect(),
        hooks: Vec::new(),
        resources: Vec::new(),
        provided_inputs: Vec::new(),
        protected_workspace_paths: Vec::new(),
        privileged: verified.manifest.privileged,
        satisfies: verified.manifest.satisfies.clone(),
    };

    let bridge = ProcessBridge::spawn(
        executable_name(&verified.exec_path)?,
        &verified.exec_bytes,
        &verified.files,
        verified.manifest.sandbox_profile,
        verified.manifest.network_enabled(),
        None,
    )?;
    handshake(&bridge, &descriptor, &rpc_methods, HANDSHAKE_TIMEOUT)?;
    let ext = Arc::new(ExternalProcessExtension {
        id: ext_id,
        descriptor,
        rpc_methods,
        exec_path: verified.exec_path.clone(),
        bundle_root: verified.root.clone(),
        executable: verified.manifest.executable.clone(),
        declared_files: verified.manifest.files.clone(),
        timeouts: verified
            .manifest
            .handlers
            .iter()
            .filter_map(|h| Some((h.name.clone(), Duration::from_secs(h.timeout_secs?))))
            .collect(),
        writers: verified
            .manifest
            .handlers
            .iter()
            .filter(|h| h.writes_materials)
            .map(|h| h.name.clone())
            .collect(),
        sandbox_profile: verified.manifest.sandbox_profile,
        requires_network: verified.manifest.network_enabled(),
        expected_sha256: verified.manifest.executable_sha256.clone(),
        execution_revision: verified.review["signature"]["payload_digest"]
            .as_str()
            .expect("verified payload digest")
            .to_owned(),
        workspace_leases: verified.manifest.workspace_leases,
        tick_stage: verified.manifest.tick_stage,
        on_entity_purge: verified.manifest.on_entity_purge,
        bundle: tool_records::bundle(&verified.manifest)?,
        concurrency: verified.manifest.concurrency as usize,
        bridge: Mutex::new(BridgeSlot {
            running: 0,
            stopping: false,
            idle: vec![bridge],
        }),
        available: Condvar::new(),
    });
    Ok(ext)
}

pub use registry::{
    list_external_extensions, register_external_extension, shutdown_external_extensions,
};
