//! Signed out-of-process L1 extension host protocol (`ExternalProcessExtension`).
//!
//! Enables external third parties to deliver native L1 extensions as standalone executables
//! without recompiling `devdesk-host`. Every external extension goes through:
//! 1. Manifest + executable SHA-256 verification (symlink/traversal rejected).
//! 2. Offline RFC 8032 Ed25519 signature verification against `domain_trusted_keys`.
//! 3. Pre-registration permission review with TOCTOU `review_digest` guard.
//! 4. `extension.describe` JSON-RPC 2.0 handshake over bounded NDJSON stdin/stdout.
//! 5. Dynamic registration into `devdesk_core::register_platform_extension(...)`.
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalHandlerSpec {
    pub name: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub requires_network: bool,
    /// The step needs a frozen execution runtime (harness and sandbox) in the workflow plan.
    #[serde(default)]
    pub requires_runtime_lease: bool,
    /// How the engine recovers a call whose outcome is unknown.
    #[serde(default)]
    pub reconciliation: tool_records::ExternalReconciliation,
    /// `[input port, field]`: the step is skipped when that workflow input field is `null`.
    #[serde(default)]
    pub optional_when_input_field_null: Option<[String; 2]>,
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
    #[serde(default)]
    pub tools: Vec<tool_records::ExternalToolSpec>,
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
    exec_path: PathBuf,
    exec_bytes: Vec<u8>,
    review: Value,
    review_digest: String,
    sig_status: String,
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
        exec_bytes,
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
    sandbox_profile: SandboxProfile,
    requires_network: bool,
    expected_sha256: String,
    execution_revision: String,
    workspace_leases: bool,
    tick_stage: bool,
    on_entity_purge: bool,
    bundle: Option<devdesk_core::ConfigurationBundle>,
    bridge: Mutex<BridgeSlot>,
    available: Condvar,
}

struct BridgeSlot {
    active: bool,
    stopping: bool,
    process: Option<ProcessBridge>,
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

impl ExternalProcessExtension {
    fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        state: StateContext<'_>,
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        let slot = self
            .bridge
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let (mut slot, _) = self
            .available
            .wait_timeout_while(slot, remaining(deadline)?, |slot| {
                slot.active && !slot.stopping
            })
            .unwrap_or_else(|error| error.into_inner());
        if slot.stopping {
            return Err(err("extension_unavailable", "外部扩展正在退出"));
        }
        if slot.active {
            return Err(err("extension_timeout", "等待外部扩展执行槽超时"));
        }
        slot.active = true;
        let mut process = slot.process.take();
        drop(slot);
        let result = (|| {
            if process.is_none() {
                process = Some(self.launch_with_deadline(None, deadline)?);
            }
            process.as_ref().expect("bridge initialized").rpc(
                method,
                params,
                remaining(deadline)?,
                |method, params| self.host_callback(state, method, params),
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
        {
            slot.process = process.take();
        }
        drop(process);
        slot.active = false;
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
        remaining(deadline)?;
        let bridge = ProcessBridge::spawn(
            executable_name(&self.exec_path)?,
            &exec_bytes,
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

    fn host_callback(
        &self,
        state: StateContext<'_>,
        method: &str,
        params: &Value,
    ) -> Result<Value> {
        let (context, access) =
            state.ok_or_else(|| err("permission_denied", "该扩展调用没有状态权限"))?;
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
                reader.extension_enabled(project, &self.descriptor.reference())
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
            .wait_while(slot, |slot| slot.active)
            .unwrap_or_else(|error| error.into_inner());
        slot.process = None;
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
            Some((ctx, StateAccess::ReadOnly)),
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
            Some((ctx, access)),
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
    };

    let bridge = ProcessBridge::spawn(
        executable_name(&verified.exec_path)?,
        &verified.exec_bytes,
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
        bridge: Mutex::new(BridgeSlot {
            active: false,
            stopping: false,
            process: Some(bridge),
        }),
        available: Condvar::new(),
    });
    Ok(ext)
}

pub use registry::{
    list_external_extensions, register_external_extension, shutdown_external_extensions,
};
