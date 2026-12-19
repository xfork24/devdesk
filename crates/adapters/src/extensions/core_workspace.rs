//! Built-in domain-agnostic file workspace extension (`core.workspace/1`).
//!
//! Provides isolated per-project/per-owner local file workspaces for non-Git
//! domains (documents, spreadsheets, design assets, outbound manifests) via
//! the standard L1 `PlatformExtension`, `WorkspaceLeaseProvider`, and
//! `CoreInputProvider` SPIs.
use super::*;
use devdesk_core::{
    ConfigurationBundle, CoreInputProvider, ExtensionContext, ExtensionDescriptor,
    ExtensionReconcileOutcome, ExtensionToolPlan, ExtensionToolResult, PlatformExtension,
    PlatformToolRequest, RegisteredHandler, ToolSemantics, WorkspaceLeaseProvider,
    ports::FrozenResourceLease,
};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const EXTENSION_ID: &str = "core.workspace";
pub const EXTENSION_REF: &str = "core.workspace/1";
pub const SNAPSHOT_INPUT: &str = "core.workspace.snapshot";

const MAX_FILES_PER_OP: usize = 64;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;

pub struct CoreWorkspaceExtension;
pub struct CoreWorkspaceLeaseProvider;
struct CoreWorkspaceSnapshotProvider;

/// Registers `core.workspace/1` (idempotent across calls).
pub fn register() {
    let _ = devdesk_core::register_platform_extension(Arc::new(CoreWorkspaceExtension));
    devdesk_core::register_workspace_lease_provider(Arc::new(CoreWorkspaceLeaseProvider));
    devdesk_core::register_core_input_provider(
        SNAPSHOT_INPUT,
        Arc::new(CoreWorkspaceSnapshotProvider),
    );
}

fn validate_workspace_id(value: &str) -> Result<&str> {
    require(
        !value.is_empty()
            && value.len() <= 96
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && value.as_bytes()[0].is_ascii_alphanumeric(),
        "工作区标识只能包含字母、数字、点、下划线和连字符，最多 96 字符",
    )?;
    Ok(value)
}

fn validate_relative_path(path: &str) -> Result<PathBuf> {
    require(
        !path.is_empty()
            && path.len() <= 256
            && !path.starts_with('/')
            && !path.contains('\\')
            && !path.contains('\0'),
        "工作区相对路径无效",
    )?;
    let mut out = PathBuf::new();
    for segment in path.split('/') {
        require(
            !segment.is_empty() && segment != "." && segment != "..",
            "工作区路径不能包含空段或越界段",
        )?;
        out.push(segment);
    }
    Ok(out)
}

fn workspace_root(project_root: &Path, workspace_id: &str) -> Result<PathBuf> {
    let id = validate_workspace_id(workspace_id)?;
    let base = project_root.join("workspaces");
    reject_symlink(&base)?;
    let dir = base.join(id);
    reject_symlink(&dir)?;
    Ok(dir)
}

fn collect_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    if !root.exists() {
        return Ok(files);
    }
    fn walk(base: &Path, current: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(current)
            .map_err(storage)?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(storage)?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(storage)?;
            require(!meta.file_type().is_symlink(), "工作区不允许符号链接")?;
            if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .map_err(storage)?
                    .to_str()
                    .ok_or_else(|| err("invalid_params", "工作区文件名需要有效 UTF-8"))?
                    .replace('\\', "/");
                let bytes = fs::read(&path).map_err(storage)?;
                out.insert(rel, bytes);
            }
        }
        Ok(())
    }
    walk(root, root, &mut files)?;
    Ok(files)
}

fn tree_revision(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    for (name, body) in files {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(Sha256::digest(body));
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn apply_file_writes(dir: &Path, writes: &serde_json::Map<String, Value>) -> Result<()> {
    require(
        writes.len() <= MAX_FILES_PER_OP,
        "单次工作区文件操作最多处理 64 个文件",
    )?;
    fs::create_dir_all(dir).map_err(storage)?;
    for (rel, body) in writes {
        let rel_path = validate_relative_path(rel)?;
        let full = dir.join(&rel_path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).map_err(storage)?;
        }
        reject_symlink(&full)?;
        match body {
            Value::Null => {
                if full.is_file() {
                    fs::remove_file(&full).map_err(storage)?;
                }
            }
            Value::String(text) => {
                require(text.len() <= MAX_FILE_BYTES, "工作区单文件大小超过 512 KiB")?;
                fs::write(&full, text.as_bytes()).map_err(storage)?;
            }
            other => {
                let encoded = serde_json::to_vec_pretty(other).map_err(storage)?;
                require(
                    encoded.len() <= MAX_FILE_BYTES,
                    "工作区单文件大小超过 512 KiB",
                )?;
                fs::write(&full, encoded).map_err(storage)?;
            }
        }
    }
    Ok(())
}

fn workspace_summary(workspace_id: &str, dir: &Path) -> Result<(String, Value)> {
    let files = collect_files(dir)?;
    let revision = tree_revision(&files);
    let listing: Vec<Value> = files
        .iter()
        .map(|(path, body)| {
            json!({
                "path": path,
                "size": body.len(),
                "sha256": format!("{:x}", Sha256::digest(body)),
            })
        })
        .collect();
    Ok((
        revision.clone(),
        json!({
            "workspace_id": workspace_id,
            "path": dir.to_string_lossy(),
            "revision": revision,
            "files": listing,
        }),
    ))
}

fn tool_record(
    identity: &str,
    qualified_name: &str,
    name: &str,
    input_schema: Value,
    output_schema: Value,
) -> ConfigurationRecord {
    SourceDefinition {
        r#type: "tool".into(),
        identity: identity.into(),
        revision: 1,
        name: name.into(),
        scope: Scope::global(),
        refs: References::new(),
        data: json!({
            "qualified_name": qualified_name,
            "implementation": "platform",
            "input_schema": input_schema,
            "output_schema": output_schema,
            "capabilities": [],
        }),
    }
    .into_record()
    .expect("valid core.workspace tool definition")
}

impl PlatformExtension for CoreWorkspaceExtension {
    fn id(&self) -> &str {
        EXTENSION_ID
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![ExtensionDescriptor {
            id: EXTENSION_ID.into(),
            version: 1,
            handlers: vec![
                RegisteredHandler {
                    name: "core.workspace.prepare".into(),
                    semantics: ToolSemantics::standard(),
                },
                RegisteredHandler {
                    name: "core.workspace.write".into(),
                    semantics: ToolSemantics::standard(),
                },
                RegisteredHandler {
                    name: "core.workspace.snapshot".into(),
                    semantics: ToolSemantics {
                        read_only_agent_call: true,
                        produces_workspace_snapshot: true,
                        ..ToolSemantics::standard()
                    },
                },
                RegisteredHandler {
                    name: "core.workspace.export".into(),
                    semantics: ToolSemantics::read_only(),
                },
            ],
            core_inputs: vec![SNAPSHOT_INPUT.into()],
            core_input_selections: vec![SNAPSHOT_INPUT.into()],
            hooks: Vec::new(),
            resources: Vec::new(),
            provided_inputs: Vec::new(),
            protected_workspace_paths: Vec::new(),
            privileged: false,
            satisfies: Vec::new(),
        }]
    }

    fn configuration_bundle(&self) -> Option<ConfigurationBundle> {
        let entries = vec![
            tool_record(
                "core-workspace-prepare",
                "core.workspace.prepare",
                "Prepare File Workspace",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "workspace_id": { "type": "string", "minLength": 1, "maxLength": 96 },
                        "files": { "type": "object" }
                    }
                }),
                json!({
                    "type": "object",
                    "required": ["workspace_id", "path", "revision", "files"]
                }),
            ),
            tool_record(
                "core-workspace-write",
                "core.workspace.write",
                "Write Workspace Files",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["workspace_id", "files"],
                    "properties": {
                        "workspace_id": { "type": "string", "minLength": 1, "maxLength": 96 },
                        "files": { "type": "object", "minProperties": 1 }
                    }
                }),
                json!({
                    "type": "object",
                    "required": ["workspace_id", "path", "revision", "files"]
                }),
            ),
            tool_record(
                "core-workspace-snapshot",
                "core.workspace.snapshot",
                "Snapshot File Workspace",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["workspace_id"],
                    "properties": {
                        "workspace_id": { "type": "string", "minLength": 1, "maxLength": 96 },
                        "files": { "type": "array", "items": { "type": "string" } }
                    }
                }),
                json!({
                    "type": "object",
                    "required": ["workspace_id", "path", "revision", "files", "contents"]
                }),
            ),
            tool_record(
                "core-workspace-export",
                "core.workspace.export",
                "Export Workspace File Artifact",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["workspace_id", "path"],
                    "properties": {
                        "workspace_id": { "type": "string", "minLength": 1, "maxLength": 96 },
                        "path": { "type": "string", "minLength": 1, "maxLength": 256 },
                        "category": { "type": "string", "minLength": 1, "maxLength": 64 }
                    }
                }),
                json!({
                    "type": "object",
                    "required": ["artifact_id", "sha256", "media_type", "size"]
                }),
            ),
        ];
        let usage_index = configuration_usage_index(&entries).ok()?;
        Some(ConfigurationBundle {
            bundle_version: "core-workspace-v1".into(),
            types: BTreeMap::new(),
            usage_index,
            entries,
            archived_sources: Default::default(),
            defaults: json!({}),
            hash: String::new(),
        })
    }

    fn prepare_tool(
        &self,
        _ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
    ) -> Result<ExtensionToolPlan> {
        let workspace_id = request.arguments["workspace_id"]
            .as_str()
            .unwrap_or(&request.owner_id);
        validate_workspace_id(workspace_id)?;
        let mut plan = request.arguments.clone();
        if let Some(obj) = plan.as_object_mut() {
            obj.entry("workspace_id".to_owned())
                .or_insert_with(|| json!(workspace_id));
        }
        Ok(ExtensionToolPlan {
            plan,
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
        let project_root = PathBuf::from(ctx.store.root());
        let workspace_id = plan["workspace_id"].as_str().unwrap_or(&request.owner_id);
        let dir = workspace_root(&project_root, workspace_id)?;
        match request.definition.qualified_name.as_str() {
            "core.workspace.prepare" => {
                fs::create_dir_all(&dir).map_err(storage)?;
                if let Some(files) = plan.get("files").and_then(Value::as_object) {
                    apply_file_writes(&dir, files)?;
                }
                let (_, summary) = workspace_summary(workspace_id, &dir)?;
                Ok(ExtensionToolResult::Completed(summary))
            }
            "core.workspace.write" => {
                let files = plan
                    .get("files")
                    .and_then(Value::as_object)
                    .ok_or_else(|| err("invalid_params", "files 需要是 JSON 对象"))?;
                apply_file_writes(&dir, files)?;
                let (_, summary) = workspace_summary(workspace_id, &dir)?;
                Ok(ExtensionToolResult::Completed(summary))
            }
            "core.workspace.snapshot" => {
                require(dir.is_dir(), "工作区尚未初始化")?;
                let all_files = collect_files(&dir)?;
                let revision = tree_revision(&all_files);
                let requested: Option<Vec<&str>> = plan
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect());
                let mut contents = serde_json::Map::new();
                let mut total_bytes = 0usize;
                for (path, bytes) in &all_files {
                    if let Some(filter) = &requested
                        && !filter.contains(&path.as_str())
                    {
                        continue;
                    }
                    if total_bytes + bytes.len() > MAX_SNAPSHOT_BYTES {
                        break;
                    }
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        total_bytes += bytes.len();
                        contents.insert(path.clone(), json!(text));
                    }
                }
                let listing: Vec<Value> = all_files
                    .iter()
                    .map(|(path, body)| {
                        json!({
                            "path": path,
                            "size": body.len(),
                            "sha256": format!("{:x}", Sha256::digest(body)),
                        })
                    })
                    .collect();
                Ok(ExtensionToolResult::Completed(json!({
                    "workspace_id": workspace_id,
                    "path": dir.to_string_lossy(),
                    "revision": revision,
                    "files": listing,
                    "contents": contents,
                })))
            }
            "core.workspace.export" => {
                let rel = plan["path"]
                    .as_str()
                    .ok_or_else(|| err("invalid_params", "缺少要导出的工作区文件路径"))?;
                let rel_path = validate_relative_path(rel)?;
                let full = dir.join(rel_path);
                reject_symlink(&full)?;
                require(full.is_file(), "要导出的工作区文件不存在")?;
                let bytes = fs::read(&full).map_err(storage)?;
                require(bytes.len() <= MAX_FILE_BYTES, "导出文件超过 512 KiB 限制")?;
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| err("invalid_params", "导出文件需要有效 UTF-8 文本"))?;
                let category = plan["category"].as_str().unwrap_or("core-workspace");
                let artifact = ctx.artifacts.seal_scoped(
                    &MaterialOwner::Project {
                        id: request.project_id.clone(),
                    },
                    category,
                    text,
                )?;
                Ok(ExtensionToolResult::Completed(json!({
                    "artifact_id": artifact.id,
                    "sha256": artifact.sha256,
                    "media_type": artifact.media_type,
                    "size": bytes.len(),
                })))
            }
            other => Err(err(
                "unsupported",
                format!("core.workspace 未知处理器 {other}"),
            )),
        }
    }

    fn reconcile_tool(
        &self,
        ctx: &ExtensionContext<'_>,
        request: &PlatformToolRequest,
        plan: &Value,
    ) -> Result<ExtensionReconcileOutcome> {
        let project_root = PathBuf::from(ctx.store.root());
        let workspace_id = plan["workspace_id"].as_str().unwrap_or(&request.owner_id);
        let dir = workspace_root(&project_root, workspace_id)?;
        if dir.is_dir() {
            let (_, summary) = workspace_summary(workspace_id, &dir)?;
            Ok(ExtensionReconcileOutcome::Completed(summary))
        } else {
            Ok(ExtensionReconcileOutcome::Unknown(
                "工作区目录尚未创建，无法确认先前操作是否完成".into(),
            ))
        }
    }
}

impl WorkspaceLeaseProvider for CoreWorkspaceLeaseProvider {
    fn extension_id(&self) -> &str {
        EXTENSION_REF
    }

    fn mount_read_only(
        &self,
        root: &Path,
        _lease: &FrozenResourceLease,
        payload: &Value,
        metadata_dir: &Path,
    ) -> Result<PathBuf> {
        let workspace_id = payload["workspace_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "工作区租约缺少 workspace_id"))?;
        let source = workspace_root(root, workspace_id)?;
        require(source.is_dir(), "只读挂载目标工作区不存在")?;
        let files = collect_files(&source)?;
        if let Some(expected_rev) = payload["revision"].as_str() {
            require(
                tree_revision(&files) == expected_rev,
                "只读工作区内容摘要与冻结版本不符",
            )?;
        }
        let mount = metadata_dir.join("core-workspace-ro");
        if mount.exists() {
            fs::remove_dir_all(&mount).map_err(storage)?;
        }
        fs::create_dir_all(&mount).map_err(storage)?;
        for (rel, body) in files {
            let target = mount.join(validate_relative_path(&rel)?);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(storage)?;
            }
            fs::write(&target, body).map_err(storage)?;
        }
        Ok(mount)
    }

    fn mount_writable(
        &self,
        root: &Path,
        _lease: &FrozenResourceLease,
        payload: &Value,
    ) -> Result<PathBuf> {
        let workspace_id = payload["workspace_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "可写工作区租约缺少 workspace_id"))?;
        let dir = workspace_root(root, workspace_id)?;
        fs::create_dir_all(&dir).map_err(storage)?;
        let canonical = dir.canonicalize().map_err(storage)?;
        let base = root.join("workspaces").canonicalize().map_err(storage)?;
        require(canonical.starts_with(&base), "可写工作区路径越界")?;
        Ok(canonical)
    }
}

impl CoreInputProvider for CoreWorkspaceSnapshotProvider {
    fn validate_selection(&self, selection: &Value) -> Result<()> {
        let obj = selection.as_object().ok_or_else(|| {
            err(
                "invalid_domain_package",
                "core.workspace.snapshot 选择需要是对象",
            )
        })?;
        if let Some(files) = obj.get("files") {
            let list = files
                .as_array()
                .ok_or_else(|| err("invalid_domain_package", "files 必须是字符串数组"))?;
            require(list.len() <= 64, "files 最多声明 64 个路径")?;
            for item in list {
                let path = item
                    .as_str()
                    .ok_or_else(|| err("invalid_domain_package", "files 元素必须是字符串"))?;
                validate_relative_path(path)?;
            }
        }
        Ok(())
    }

    fn provide(&self, input: &Value, selection: Option<&Value>) -> Result<Value> {
        let path_str = input["workspace_path"]
            .as_str()
            .or_else(|| input["path"].as_str())
            .ok_or_else(|| {
                err(
                    "invalid_params",
                    "core.workspace.snapshot 需要 workspace_path 或 path",
                )
            })?;
        let dir = PathBuf::from(path_str);
        require(dir.is_dir(), "工作区路径不存在")?;
        let files = collect_files(&dir)?;
        let revision = tree_revision(&files);
        let filter: Option<Vec<&str>> = selection
            .and_then(|s| s.get("files"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).collect());
        let mut contents = serde_json::Map::new();
        let mut total = 0usize;
        for (name, bytes) in &files {
            if let Some(allowed) = &filter
                && !allowed.contains(&name.as_str())
            {
                continue;
            }
            if total + bytes.len() > MAX_SNAPSHOT_BYTES {
                break;
            }
            if let Ok(text) = std::str::from_utf8(bytes) {
                total += bytes.len();
                contents.insert(name.clone(), json!(text));
            }
        }
        Ok(json!({
            "revision": revision,
            "files": files.keys().collect::<Vec<_>>(),
            "contents": contents,
        }))
    }
}
