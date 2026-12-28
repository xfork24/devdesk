//! Control messages carry only claims. Binary requests revalidate the session,
//! project, contribution and domain lease on every chunk.
use super::*;
use axum::body::Bytes;
use devdesk_core::{Engine, extension_runtime::now};
use devdesk_domain::{
    GLOBAL_DISCUSSION_NAMESPACE, MaterialRef, Result, configuration_hash, require,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path as FsPath,
    sync::Mutex,
};
use uuid::Uuid;

const CHUNK: usize = 1024 * 1024;
pub(crate) const MAX_FILE: u64 = 64 << 20;
static ASSEMBLING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Reservation for the buffer used by one upload commit. Applying it
/// before allocation also bounds parallel commits of different projects.
pub(crate) struct Assembly(u64);
impl Assembly {
    pub(crate) fn reserve(size: u64) -> Option<Self> {
        use std::sync::atomic::Ordering::Relaxed;
        if size > MAX_FILE {
            return None;
        }
        ASSEMBLING
            .try_update(Relaxed, Relaxed, |held| {
                (held + size <= 2 * MAX_FILE).then_some(held + size)
            })
            .ok()
            .map(|_| Self(size))
    }
}
impl Drop for Assembly {
    fn drop(&mut self) {
        ASSEMBLING.fetch_sub(self.0, std::sync::atomic::Ordering::Relaxed);
    }
}
const TTL: u64 = 60 * 60 * 1000;
fn staging_lock(project: &str) -> Result<std::sync::MutexGuard<'static, ()>> {
    // Isolate concurrent projects without retaining an unbounded lock map.
    static STAGING: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let bucket = configuration_hash(&project).as_bytes()[..8]
        .iter()
        .fold(0usize, |n, byte| {
            n.wrapping_mul(31).wrapping_add(*byte as usize)
        });
    STAGING[bucket % STAGING.len()].lock().map_err(storage)
}

fn invalid() -> Error {
    err("invalid_params", "材料请求缺少必要字段或类型不正确")
}
fn denied() -> Error {
    err("permission_denied", "当前身份或项目无法使用此材料")
}
fn storage(e: impl std::fmt::Display) -> Error {
    err("storage", format!("材料暂存失败 {e}"))
}
fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256)
        .ok_or_else(invalid)
}

#[derive(Serialize, Deserialize)]
struct Upload {
    owner: String,
    reference: MaterialRef,
    parent: Option<MaterialRef>,
    expires_at: u64,
    committed: Option<MaterialRef>,
}

fn engine_for(workspace: &Workspace, project: &str) -> Result<Arc<Engine>> {
    if project == GLOBAL_DISCUSSION_NAMESPACE {
        workspace.initialize_global_discussion()
    } else {
        workspace.open_registered_domain_project(project)
    }
}
fn public_scope(project: &str) -> Option<&str> {
    (project != GLOBAL_DISCUSSION_NAMESPACE).then_some(project)
}
fn verify_discussion(p: &Value, purpose: &str) -> Result<()> {
    if p.get("discussion_id").is_some()
        && purpose.strip_prefix("discussion:") != Some(text(p, "discussion_id")?)
    {
        return Err(denied());
    }
    Ok(())
}
fn managed_directory(dir: PathBuf) -> Result<PathBuf> {
    if let Err(e) = fs::create_dir(&dir)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(storage(e));
    }
    require(
        fs::symlink_metadata(&dir).map_err(storage)?.is_dir(),
        "材料暂存目录无效",
    )?;
    Ok(dir)
}
fn staging_dir(engine: &Engine) -> Result<PathBuf> {
    managed_directory(PathBuf::from(engine.store.root()).join("material-inbox"))
}

// The dataset lease excludes other Hosts. A project may be reopened within
// this process, so never sweep the current Host's live build directory.
static HOST: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| Uuid::new_v4().to_string());
pub(crate) fn scratch(engine: &Engine) -> Result<tempfile::TempDir> {
    let execution = managed_directory(PathBuf::from(engine.store.root()).join("execution"))?;
    let parent = managed_directory(execution.join("material-work"))?;
    let root = managed_directory(parent.join(HOST.as_str()))?;
    require(
        root.canonicalize().map_err(storage)? == root,
        "工作目录重定向",
    )?;
    tempfile::Builder::new()
        .prefix("build-")
        .tempdir_in(root)
        .map_err(storage)
}

fn validate_file(path: &FsPath) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        require(meta.is_file(), "暂存文件无效")?;
    }
    Ok(())
}
fn metadata(dir: &FsPath, id: &str, owner: &str, project: &str) -> Result<Upload> {
    require(Uuid::parse_str(id).is_ok(), "上传令牌无效")?;
    let path = dir.join(format!("{id}.json"));
    validate_file(&path)?;
    let value: Upload =
        serde_json::from_slice(&fs::read(path).map_err(|_| denied())?).map_err(storage)?;
    if value.owner != owner || value.reference.project_id != project || value.expires_at <= now() {
        return Err(denied());
    }
    Ok(value)
}
fn save(dir: &FsPath, id: &str, value: &Upload) -> Result<()> {
    let path = dir.join(format!("{id}.json"));
    let tmp = dir.join(format!("{}.pending", Uuid::new_v4()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(storage)?;
    f.write_all(&serde_json::to_vec(value).map_err(storage)?)
        .map_err(storage)?;
    f.sync_all().map_err(storage)?;
    fs::rename(tmp, path).map_err(storage)
}
fn forget(dir: &FsPath, id: &str) -> Result<()> {
    for ext in ["part", "json"] {
        if let Err(e) = fs::remove_file(dir.join(format!("{id}.{ext}")))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(storage(e));
        }
    }
    Ok(())
}
/// A staging token may already have expired or been reused. Never remove
/// a partial upload or a receipt that now belongs to a different material.
pub(crate) fn purge_uploads(root: &FsPath, project: &str, uploads: &[Value]) -> Result<()> {
    let _lock = staging_lock(project)?;
    let dir = root.join("material-inbox");
    if !dir.try_exists().map_err(storage)? {
        return Ok(());
    }
    let dir = managed_directory(dir)?;
    for pair in uploads {
        let id = pair[0].as_str().ok_or_else(invalid)?;
        let file = pair[1].as_str().ok_or_else(invalid)?;
        require(
            Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id),
            "上传令牌无效",
        )?;
        let path = dir.join(format!("{id}.json"));
        if !path.try_exists().map_err(storage)? {
            continue;
        }
        validate_file(&path)?;
        let upload: Upload =
            serde_json::from_slice(&fs::read(&path).map_err(storage)?).map_err(storage)?;
        if upload
            .committed
            .is_some_and(|m| m.project_id == project && m.material_id == file)
        {
            forget(&dir, id)?;
        }
    }
    Ok(())
}
fn sweep_uploads(dir: &FsPath) -> Result<usize> {
    let mut pending = 0;
    for entry in fs::read_dir(dir).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if !entry.file_type().map_err(storage)?.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| Uuid::parse_str(s).is_ok())
        else {
            continue;
        };
        match path.extension().and_then(|s| s.to_str()) {
            Some("json") => {
                let upload: Upload =
                    serde_json::from_slice(&fs::read(&path).map_err(storage)?).map_err(storage)?;
                if upload.expires_at <= now() {
                    forget(dir, id)?;
                } else if upload.committed.is_none() {
                    pending += 1;
                } else {
                    // Process may have stopped between recording the seal and unlinking the part.
                    remove_part(dir, id)?;
                }
            }
            Some("pending") => fs::remove_file(path).map_err(storage)?,
            Some("part") if !dir.join(format!("{id}.json")).exists() => remove_part(dir, id)?,
            _ => {}
        }
    }
    Ok(pending)
}

fn remove_part(dir: &FsPath, id: &str) -> Result<()> {
    match fs::remove_file(dir.join(format!("{id}.part"))) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage(error)),
    }
}

pub(crate) fn recover(engine: &Engine, project: &str) -> Result<()> {
    let root = PathBuf::from(engine.store.root());
    let execution = root.join("execution");
    devdesk_adapters::reject_symlink(&execution)?;
    let builds = execution.join("material-work");
    if builds.try_exists().map_err(storage)? {
        let builds = managed_directory(builds)?;
        for entry in fs::read_dir(builds).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let name = entry.file_name();
            let Some(id) = name.to_str() else { continue };
            if entry.file_type().map_err(storage)?.is_dir()
                && id != HOST.as_str()
                && Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
            {
                fs::remove_dir_all(entry.path()).map_err(storage)?;
            }
        }
    }
    let _lock = staging_lock(project)?;
    let dir = root.join("material-inbox");
    if dir.try_exists().map_err(storage)? {
        sweep_uploads(&managed_directory(dir)?)?;
    }
    Ok(())
}

pub(crate) fn begin(engine: &Engine, project: &str, owner: &str, p: &Value) -> Result<Value> {
    let command = text(p, "command_id")?;
    let name = text(p, "name")?;
    let purpose = text(p, "purpose")?;
    verify_discussion(p, purpose)?;
    MaterialRef::validate_name(name, purpose)?;
    let size = p["size"].as_u64().ok_or_else(invalid)?;
    require(size <= MAX_FILE, "单个文件最多 64 MiB")?;
    let sha256 = text(p, "sha256")?;
    require(
        sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "须提供 SHA-256",
    )?;
    let parent: Option<MaterialRef> =
        serde_json::from_value(p["parent"].clone()).map_err(|_| invalid())?;
    if let Some(prior) = &parent {
        verify_discussion(p, &prior.purpose)?;
        engine.validate_material(prior)?;
    }
    let key = configuration_hash(&("material-upload/v1", project, owner, command));
    let id = Uuid::parse_str(&key[..32]).map_err(storage)?.to_string();
    let value = Upload {
        owner: owner.into(),
        parent,
        expires_at: now() + TTL,
        committed: None,
        reference: MaterialRef {
            project_id: project.into(),
            material_id: id.clone(),
            revision: 1,
            sha256: sha256.into(),
            name: name.into(),
            size,
            media_type: String::new(),
            purpose: purpose.into(),
        },
    };
    let _lock = staging_lock(project)?;
    let dir = staging_dir(engine)?;
    sweep_uploads(&dir)?;
    let path = dir.join(format!("{id}.part"));
    validate_file(&path)?;
    let current = if dir.join(format!("{id}.json")).exists() {
        let original = metadata(&dir, &id, owner, project)?;
        require(
            original.reference == value.reference && original.parent == value.parent,
            "上传命令不能改用其他内容",
        )?;
        original
    } else {
        save(&dir, &id, &value)?;
        value
    };
    let offset = if current.committed.is_some() {
        size
    } else {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|f| f.metadata())
            .map_err(storage)?
            .len()
    };
    Ok(json!({"upload_id":id,"offset":offset,"chunk_size":CHUNK,"expires_at":current.expires_at}))
}
pub(crate) fn append(
    engine: &Engine,
    owner: &str,
    project: &str,
    p: &Value,
    bytes: &[u8],
) -> Result<Value> {
    let id = text(p, "upload_id")?;
    let offset = p["offset"].as_u64().ok_or_else(invalid)?;
    require(
        !bytes.is_empty()
            && bytes.len() <= CHUNK
            && MaterialRef::digest(bytes) == text(p, "sha256")?,
        "上传分块大小或摘要不正确",
    )?;
    let _lock = staging_lock(project)?;
    let dir = staging_dir(engine)?;
    let upload = metadata(&dir, id, owner, project)?;
    verify_discussion(p, &upload.reference.purpose)?;
    require(
        upload.committed.is_none()
            && offset.saturating_add(bytes.len() as u64) <= upload.reference.size,
        "超出原始文件大小或上传已完成",
    )?;
    let path = dir.join(format!("{id}.part"));
    validate_file(&path)?;
    let mut f = OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .map_err(storage)?;
    let length = f.metadata().map_err(storage)?.len();
    if offset == length {
        f.write_all(bytes)
            .and_then(|_| f.sync_data())
            .map_err(storage)?;
    } else {
        require(
            offset + bytes.len() as u64 <= length,
            "分块偏移错误，请按已收字节继续",
        )?;
        let mut current = vec![0u8; bytes.len()];
        f.seek(SeekFrom::Start(offset))
            .and_then(|_| f.read_exact(&mut current))
            .map_err(storage)?;
        require(current == bytes, "重复分块与已收内容不一致")?;
    }
    Ok(json!({"offset":length.max(offset+bytes.len() as u64)}))
}

pub(crate) fn finish(
    engine: &Engine,
    project: &str,
    owner: &str,
    p: &Value,
    cancel: bool,
) -> Result<Value> {
    let id = text(p, "upload_id")?;
    let _lock = staging_lock(project)?;
    let dir = staging_dir(engine)?;
    let mut upload = metadata(&dir, id, owner, project)?;
    verify_discussion(p, &upload.reference.purpose)?;
    if let Some(reference) = upload.committed {
        return Ok(json!(reference));
    }
    if cancel {
        forget(&dir, id)?;
        return Ok(json!({"cancelled":true}));
    }
    let path = dir.join(format!("{id}.part"));
    validate_file(&path)?;
    let mut body = File::open(&path).map_err(storage)?;
    require(
        body.metadata().map_err(storage)?.len() == upload.reference.size,
        "文件尚未上传完整",
    )?;
    require(upload.reference.size <= MAX_FILE, "单个文件最多 64 MiB")?;
    let _reservation = Assembly::reserve(upload.reference.size.min(CHUNK as u64))
        .ok_or_else(|| err("storage_busy", "同时封存的文件过多，请重试"))?;
    let material = match engine.upload_material_stream(
        id,
        owner,
        &upload.reference,
        upload.parent.as_ref(),
        &mut body,
    ) {
        Ok(pin) => pin,
        Err(error)
            if matches!(
                error.code.as_str(),
                "invalid_material" | "invalid_params" | "blocked"
            ) =>
        {
            forget(&dir, id)?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    upload.committed = Some(material);
    save(&dir, id, &upload)?;
    fs::remove_file(path).map_err(storage)?;
    Ok(json!(upload.committed))
}

const RECEIVED: &str = "devdesk.material.received.v1";

/// Session-bound ticket. An iframe can request the download through the
/// parent, but cannot forge a receipt from the public material digest.
fn ticket(session: Uuid, reference: &MaterialRef, expires_at: u64, nonce: &str) -> String {
    static SECRET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let key = SECRET.get_or_init(|| Uuid::new_v4().to_string());
    let mac = configuration_hash(&(
        "material-download/v1",
        key,
        session.to_string(),
        reference,
        expires_at,
        nonce,
    ));
    format!("{expires_at}.{nonce}.{mac}")
}
fn receive(e: &Engine, subject: &str, session: Uuid, p: &Value) -> Result<Value> {
    let reference: MaterialRef =
        serde_json::from_value(p["reference"].clone()).map_err(|_| invalid())?;
    verify_discussion(p, &reference.purpose)?;
    e.validate_material(&reference)?;
    let proof = text(p, "ticket")?;
    let mut parts = proof.split('.');
    let expires_at = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(denied)?;
    let nonce = parts.next().ok_or_else(denied)?;
    if now() >= expires_at || ticket(session, &reference, expires_at, nonce) != proof {
        return Err(denied());
    }
    let prior = e
        .store
        .extension_state_get(RECEIVED, &reference.material_id)?;
    if let Some(prior) = &prior
        && prior.value["transfer_id"] == nonce
    {
        return Ok(prior.value.clone());
    }
    let value = json!({"transfer_id":nonce,"material_id":reference.material_id,
        "project_id":reference.project_id,"sha256":reference.sha256,"size":reference.size,
        "revision":reference.revision,"subject":subject,"received_at":now()});
    Ok(e.store
        .extension_state_put(
            RECEIVED,
            &reference.material_id,
            Some(prior.map_or(0, |r| r.revision)),
            &value,
        )?
        .value)
}

pub(super) fn dispatch(
    app: &App,
    lease: &sessions::Lease,
    method: &str,
    p: &Value,
    bridged: bool,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let principal = &lease.principal;
    if !principal.operator
        || (bridged
            && project == GLOBAL_DISCUSSION_NAMESPACE
            && p["discussion_id"].as_str().is_none())
    {
        return Err(denied());
    }
    let w = app.workspace()?;
    let epoch = p["domain_epoch"].as_u64();
    let owner = &principal.subject;
    if matches!(method, "material.grant" | "material.revoke") {
        if bridged {
            return Err(denied());
        }
        let target = text(p, "target_project_id")?;
        let command = text(p, "command_id")?;
        let reference: MaterialRef =
            serde_json::from_value(p["reference"].clone()).map_err(|_| invalid())?;
        let source = w.with_public_project(Some(project), epoch, |_| engine_for(&w, project))?;
        return w.with_public_project(Some(target), p["target_domain_epoch"].as_u64(), |bound| {
            if bound.is_some() && method == "material.grant" {
                w.domain_packages()?
                    .require_project_admission(target, true)?;
            }
            let dest = engine_for(&w, target)?;
            if method == "material.grant" {
                Ok(json!(
                    source.share_material(&dest, &reference, command, owner)?
                ))
            } else {
                dest.revoke_material(&reference, project, command, owner)?;
                Ok(json!({"revoked":true}))
            }
        });
    }
    w.with_public_project(public_scope(project), epoch, |bound| {
        // These commands bypass the general RPC dispatcher. Check the
        // release gate under the same domain lease as the actual write.
        if bound.is_some()
            && public_scope(project).is_some()
            && matches!(
                method,
                "material.begin" | "material.commit" | "material.process" | "material.received"
            )
        {
            w.domain_packages()?
                .require_project_admission(project, true)?;
        }
        let e = engine_for(&w, project)?;
        match method {
            "material.begin" => begin(&e, project, owner, p),
            "material.commit" => finish(&e, project, owner, p, false),
            "material.cancel" => finish(&e, project, owner, p, true),
            "material.describe" => {
                let reference = e.describe_material(project, text(p, "material_id")?)?;
                verify_discussion(p, &reference.purpose)?;
                if p["with_delivery"] == true {
                    return Ok(
                        json!({"reference":reference,"delivery":e.material_delivery(&reference)?}),
                    );
                }
                Ok(json!(reference))
            }
            "material.received" => receive(&e, owner, lease.id, p),
            "material.process" => crate::material_processor::process(&e, project, p),
            _ => Err(err("method_not_found", "材料方法不存在")),
        }
    })
}

fn authorized<T>(
    app: &App,
    lease: &sessions::Lease,
    headers: &HeaderMap,
    method: &str,
    p: &mut Value,
    action: impl FnOnce(&Engine, &str, &str, &Value) -> Result<T>,
) -> Result<T> {
    let bridge = headers
        .get("x-devdesk-domain-bridge")
        .map(|v| v.to_str().map_err(|_| denied()))
        .transpose()?;
    let _admission = app.sessions.admit(lease, method, p, bridge.is_some())?;
    if !lease.principal.operator {
        return Err(denied());
    }
    if let Some(token) = bridge {
        domain_sandbox::authorize_rpc(app, &json!(token), method, p, false)?;
    }
    let project = text(p, "project_id")?;
    let workspace = app.workspace()?;
    workspace.with_public_project(public_scope(project), p["domain_epoch"].as_u64(), |bound| {
        if bound.is_some() && method == "material.begin" && public_scope(project).is_some() {
            workspace
                .domain_packages()?
                .require_project_admission(project, true)?;
        }
        let engine = engine_for(&workspace, project)?;
        action(&engine, &lease.principal.subject, project, p)
    })
}

fn response(outcome: std::result::Result<Result<Response>, tokio::task::JoinError>) -> Response {
    match outcome {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => (
            if e.code == "permission_denied" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            },
            Json(failure(e)),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
pub(super) async fn chunk(
    State(app): State<Arc<App>>,
    Extension(lease): Extension<sessions::Lease>,
    headers: HeaderMap,
    Query(mut p): Query<Value>,
    bytes: Bytes,
) -> Response {
    response(
        tokio::task::spawn_blocking(move || {
            if let Some(epoch) = p.get("domain_epoch") {
                p["domain_epoch"] = json!(
                    epoch
                        .as_str()
                        .and_then(|v| v.parse::<u64>().ok())
                        .ok_or_else(invalid)?
                );
            }
            p["offset"] = json!(text(&p, "offset")?.parse::<u64>().map_err(|_| invalid())?);
            authorized(
                &app,
                &lease,
                &headers,
                "material.begin",
                &mut p,
                |e, user, project, params| {
                    Ok(Json(append(e, user, project, params, &bytes)?).into_response())
                },
            )
        })
        .await,
    )
}
pub(super) async fn content(
    State(app): State<Arc<App>>,
    Extension(lease): Extension<sessions::Lease>,
    headers: HeaderMap,
    Json(mut p): Json<Value>,
) -> Response {
    response(
        tokio::task::spawn_blocking(move || {
            authorized(
                &app,
                &lease,
                &headers,
                "material.describe",
                &mut p,
                |e, _, project, params| {
                    let reference: MaterialRef =
                        serde_json::from_value(params["reference"].clone())
                            .map_err(|_| invalid())?;
                    verify_discussion(params, &reference.purpose)?;
                    require(reference.project_id == project, "材料归属不符")?;
                    if let Some(range) = params.get("range") {
                        let offset = range["offset"].as_u64().ok_or_else(invalid)?;
                        let length = range["length"].as_u64().ok_or_else(invalid)?;
                        let part = e.read_material_range(&reference, offset, length)?;
                        return Ok((
                            StatusCode::PARTIAL_CONTENT,
                            [
                                (header::CONTENT_TYPE, reference.media_type),
                                (header::CACHE_CONTROL, "no-store".to_owned()),
                                (
                                    header::CONTENT_RANGE,
                                    format!(
                                        "bytes {}-{}/{}",
                                        offset,
                                        offset + length - 1,
                                        reference.size
                                    ),
                                ),
                                (header::ETAG, format!("\"{}\"", reference.sha256)),
                                (
                                    axum::http::HeaderName::from_static("x-devdesk-slice-sha256"),
                                    MaterialRef::digest(&part),
                                ),
                            ],
                            part,
                        )
                            .into_response());
                    }
                    let bytes = e.read_material(&reference)?;
                    let download = ticket(
                        lease.id,
                        &reference,
                        now() + 600_000,
                        &Uuid::new_v4().to_string(),
                    );
                    let filename: String =
                        url::form_urlencoded::byte_serialize(reference.name.as_bytes()).collect();
                    Ok((
                        [
                            (
                                axum::http::HeaderName::from_static("x-devdesk-download"),
                                download,
                            ),
                            (header::CONTENT_TYPE, reference.media_type),
                            (
                                header::CONTENT_DISPOSITION,
                                format!(
                                    "attachment; filename*=UTF-8''{}",
                                    filename.replace('+', "%20")
                                ),
                            ),
                            (header::CACHE_CONTROL, "no-store".into()),
                            (header::ETAG, format!("\"{}\"", reference.sha256)),
                        ],
                        bytes,
                    )
                        .into_response())
                },
            )
        })
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(w: &Workspace, title: &str) -> String {
        w.dispatch(
            "project.create",
            json!({"command_id":devdesk_core::id(),"payload":{"title":title}}),
        )
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn request(payload: &[u8]) -> Value {
        json!({"command_id":devdesk_core::id(),"size":payload.len(),"sha256":MaterialRef::digest(payload),"name":"施工日报.csv","purpose":"example"})
    }
    fn block(id: &Value, offset: usize, data: &[u8]) -> Value {
        json!({"upload_id":id["upload_id"],"offset":offset,"sha256":MaterialRef::digest(data)})
    }

    fn material_rows(engine: &Engine, query: &str) -> i64 {
        let db = rusqlite::Connection::open_with_flags(
            PathBuf::from(engine.store.root()).join("project.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        db.query_row(query, [], |r| r.get(0)).unwrap()
    }
    fn body_count(engine: &Engine) -> i64 {
        material_rows(
            engine,
            "SELECT count(*) FROM artifacts WHERE relative_path LIKE '%/materials/%.bin'",
        )
    }

    #[test]
    fn one_original_survives_rename_service_relay_and_restart_but_grants_can_be_revoked() {
        let root = tempfile::tempdir().unwrap();
        let open =
            || Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let (a, b, c, first, grant, relay) = {
            let w = open();
            let a = create(&w, "origin");
            let b = create(&w, "receiver");
            let c = create(&w, "consumer");
            let src = w.project_engine(Some(&a)).unwrap();
            let dest = w.project_engine(Some(&b)).unwrap();
            let other = w.project_engine(Some(&c)).unwrap();
            let first = src
                .seal_scoped_material(&a, "first.csv", "result", "request-a", b"a,b")
                .unwrap();
            let renamed = src
                .seal_scoped_material(&a, "again.csv", "result", "request-a", b"a,b")
                .unwrap();
            let delivery = src.material_delivery(&first).unwrap().unwrap();
            assert_eq!(delivery.source, first);
            assert_eq!(delivery.owner.project_id, a);
            assert_eq!(delivery.spec_refs, ["builtin-devdesk-spec-file:1"]);
            assert_eq!(
                Some(&delivery),
                src.material_delivery(&renamed).unwrap().as_ref()
            );
            assert_eq!(body_count(&src), 1);
            let unrelated = src
                .seal_scoped_material(&a, "first.csv", "result", "request-b", b"a,b")
                .unwrap();
            assert_ne!(
                src.material_delivery(&unrelated).unwrap(),
                Some(delivery.clone())
            );
            assert_eq!(body_count(&src), 2);
            let grant = src
                .forward_service_file(&dest, &renamed, "service-1", "input")
                .unwrap();
            let relay = dest
                .forward_service_file(&other, &grant, "service-2", "input")
                .unwrap();
            assert_eq!(
                dest.material_delivery(&grant).unwrap(),
                Some(delivery.clone())
            );
            assert_eq!(
                other.material_delivery(&relay).unwrap(),
                Some(delivery.clone())
            );
            let mut bad = delivery.clone();
            bad.spec_refs.clear();
            assert!(bad.validate(&relay).is_err());
            bad = delivery;
            bad.owner.project_id = c.clone();
            assert!(bad.validate(&relay).is_err());
            assert!(other.read_material(&first).is_err());
            assert_eq!(other.read_material(&relay).unwrap(), b"a,b");
            for e in [&dest, &other] {
                assert_eq!(body_count(e), 0);
                assert!(
                    !PathBuf::from(e.store.root())
                        .join(format!(
                            "artifacts/project-{}/root/materials",
                            e.store.project_id().unwrap()
                        ))
                        .exists()
                );
            }
            (a, b, c, first, grant, relay)
        };
        let w = open();
        let src = w.project_engine(Some(&a)).unwrap();
        let dest = w.project_engine(Some(&b)).unwrap();
        let other = w.project_engine(Some(&c)).unwrap();
        assert_eq!(other.read_material(&relay).unwrap(), b"a,b");
        dest.revoke_material(&grant, &a, "revoke", "alice").unwrap();
        assert!(dest.read_material(&grant).is_err());
        assert!(other.read_material(&relay).is_err());
        assert!(other.material_delivery(&relay).is_err());
        assert_eq!(src.read_material(&first).unwrap(), b"a,b");
    }

    #[test]
    fn rejected_upload_is_auditable_but_never_has_a_valid_grant() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let a = create(&w, "invalid");
        let src = w.project_engine(Some(&a)).unwrap();
        let data = b"not a pdf";
        let mut params = request(data);
        params["name"] = json!("invalid.pdf");
        let lease = begin(&src, &a, "alice", &params).unwrap();
        append(&src, "alice", &a, &block(&lease, 0, data), data).unwrap();
        assert!(finish(&src, &a, "alice", &lease, false).is_err());
        let id = text(&lease, "upload_id").unwrap();
        assert!(
            !staging_dir(&src)
                .unwrap()
                .join(format!("{id}.part"))
                .exists()
        );
        assert_eq!(
            material_rows(
                &src,
                "SELECT count(*) FROM governance_records WHERE type='file_rejection' AND json_extract(data,'$.delivery.status')='rejected' AND json_extract(data,'$.rejection.code') IS NOT NULL"
            ),
            1
        );
        assert_eq!(
            material_rows(
                &src,
                "SELECT count(*) FROM governance_records WHERE type='file_material'"
            ),
            0
        );
    }

    #[test]
    fn material_chunks_resume_seal_share_and_revoke() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let a = create(&w, "first");
        let b = create(&w, "second");
        let e = w.project_engine(Some(&a)).unwrap();
        let dest = w.project_engine(Some(&b)).unwrap();
        let mut excessive = request(b"");
        excessive["size"] = json!(MAX_FILE + 1);
        assert!(begin(&e, &a, "alice", &excessive).is_err());
        let mut data = vec![b'x'; CHUNK + 34];
        data[CHUNK] = b'y';
        let p = request(&data);
        let lease = begin(&e, &a, "alice", &p).unwrap();
        let first = block(&lease, 0, &data[..CHUNK]);
        assert!(append(&e, "bob", &a, &first, &data[..CHUNK]).is_err());
        assert!(append(&dest, "alice", &b, &first, &data[..CHUNK]).is_err());
        for _ in 0..2 {
            let n = append(&e, "alice", &a, &first, &data[..CHUNK]).unwrap();
            assert_eq!(n["offset"], CHUNK);
        }
        assert!(finish(&e, &a, "alice", &lease, false).is_err());
        assert_eq!(begin(&e, &a, "alice", &p).unwrap()["offset"], CHUNK);
        let last = block(&lease, CHUNK, &data[CHUNK..]);
        assert!(append(&e, "alice", &a, &last, b"other").is_err());
        append(&e, "alice", &a, &last, &data[CHUNK..]).unwrap();
        let result = finish(&e, &a, "alice", &lease, false).unwrap();
        assert_eq!(finish(&e, &a, "alice", &lease, false).unwrap(), result);
        let reference: MaterialRef = serde_json::from_value(result).unwrap();
        assert_eq!(e.read_material(&reference).unwrap(), data);
        assert_eq!(
            e.describe_material(&a, &reference.material_id).unwrap(),
            reference
        );
        let mut wrong = reference.clone();
        wrong.purpose = "production".into();
        assert!(e.read_material(&wrong).is_err());
        assert!(dest.read_material(&reference).is_err());
        let holdout = e
            .seal_material(&a, "private.txt", "holdout:expected", b"for acceptance")
            .unwrap();
        assert!(
            e.share_material(&dest, &holdout, "transfer-private", "alice")
                .is_err()
        );
        let shared = e
            .share_material(&dest, &reference, "transfer", "alice")
            .unwrap();
        assert_ne!(shared.material_id, reference.material_id);
        assert_eq!(
            shared,
            e.share_material(&dest, &reference, "transfer", "alice")
                .unwrap()
        );
        assert_eq!(dest.read_material(&shared).unwrap(), data);
        assert_eq!(
            dest.read_material_range(&shared, CHUNK as u64 - 1, 3)
                .unwrap(),
            b"xyx"
        );
        assert!(dest.read_material_range(&shared, u64::MAX, 2).is_err());
        assert!(
            dest.read_material_range(&shared, 0, CHUNK as u64 + 1)
                .is_err()
        );
        assert!(dest.share_material(&e, &shared, "onward", "alice").is_err());
        dest.revoke_material(&shared, &a, "revoke", "alice")
            .unwrap();
        assert!(dest.read_material(&shared).is_err());
        assert!(dest.read_material_range(&shared, 0, 1).is_err());
        assert!(
            e.share_material(&dest, &reference, "transfer", "alice")
                .is_err()
        );
        assert_eq!(e.read_material(&reference).unwrap(), data);

        let mut new = request(b"revised");
        new["parent"] = json!(reference);
        let revised = begin(&e, &a, "alice", &new).unwrap();
        append(&e, "alice", &a, &block(&revised, 0, b"revised"), b"revised").unwrap();
        let revision = finish(&e, &a, "alice", &revised, false).unwrap();
        assert_eq!(revision["revision"], 2);
        assert_ne!(revision["material_id"], reference.material_id);
        assert_eq!(e.read_material(&reference).unwrap(), data);
    }

    #[test]
    fn material_receipt_requires_a_fresh_ticket_for_that_session_and_exact_file() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let e = w.initialize_global_discussion().unwrap();
        let id = GLOBAL_DISCUSSION_NAMESPACE;
        let a = e.seal_material(id, "a.md", "example", b"# A").unwrap();
        let b = e.seal_material(id, "b.md", "example", b"# B").unwrap();
        assert_eq!(e.read_material(&a).unwrap(), b"# A");
        let artifact = serde_json::from_value(
            e.query("query.artifact", &json!({"id":a.material_id}), 4)
                .unwrap(),
        )
        .unwrap();
        assert!(e.artifacts.read(&artifact).is_err());
        let session = Uuid::new_v4();
        let nonce = Uuid::new_v4().to_string();
        let mut proof = json!({"reference":a,"ticket":ticket(session,&a,now()+60_000,&nonce)});
        assert!(receive(&e, "alice", Uuid::new_v4(), &proof).is_err());
        proof["reference"] = json!(b);
        assert!(receive(&e, "alice", session, &proof).is_err());
        proof["reference"] = json!(a);
        proof["ticket"] = json!(ticket(session, &a, now(), &nonce));
        assert!(receive(&e, "alice", session, &proof).is_err());
        assert!(
            e.store
                .extension_state_get(RECEIVED, &a.material_id)
                .unwrap()
                .is_none()
        );
        proof["ticket"] = json!(ticket(session, &a, now() + 60_000, &nonce));
        let result = receive(&e, "alice", session, &proof).unwrap();
        assert_eq!(result["subject"], "alice");
        assert_eq!(result["sha256"], a.sha256);
        assert_eq!(receive(&e, "alice", session, &proof).unwrap(), result);
    }

    #[test]
    fn material_staging_expires_and_restart_preserves_the_exact_pin() {
        let root = tempfile::tempdir().unwrap();
        let (project, file) = {
            let workspace =
                Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters())
                    .unwrap();
            let project = create(&workspace, "restart");
            let engine = workspace.project_engine(Some(&project)).unwrap();
            let data = b"contract";
            let upload = begin(&engine, &project, "alice", &request(data)).unwrap();
            let first = block(&upload, 0, data);
            let id = text(&upload, "upload_id").unwrap();
            let dir = staging_dir(&engine).unwrap();
            let live = scratch(&engine).unwrap();
            let old = live
                .path()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join(Uuid::new_v4().to_string());
            fs::create_dir(&old).unwrap();
            fs::write(old.join("candidate.zip"), b"interrupted").unwrap();
            let orphan = dir.join(format!("{}.part", Uuid::new_v4()));
            fs::write(&orphan, b"orphan").unwrap();
            recover(&engine, &project).unwrap();
            assert!(live.path().exists());
            assert!(!old.exists() && !orphan.exists());
            let mut pending = metadata(&dir, id, "alice", &project).unwrap();
            pending.expires_at = now();
            save(&dir, id, &pending).unwrap();
            assert!(append(&engine, "alice", &project, &first, data).is_err());
            assert!(finish(&engine, &project, "alice", &upload, false).is_err());
            let next = begin(&engine, &project, "alice", &request(data)).unwrap();
            assert!(!dir.join(format!("{id}.json")).exists());
            assert!(!dir.join(format!("{id}.part")).exists());
            append(&engine, "alice", &project, &block(&next, 0, data), data).unwrap();
            let reference: MaterialRef =
                serde_json::from_value(finish(&engine, &project, "alice", &next, false).unwrap())
                    .unwrap();
            (project, reference)
        };
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let engine = workspace.project_engine(Some(&project)).unwrap();
        assert_eq!(engine.read_material(&file).unwrap(), b"contract");
    }

    #[test]
    fn material_rejects_disguised_files_and_cancelled_uploads() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let id = create(&w, "test");
        let e = w.project_engine(Some(&id)).unwrap();
        for name in ["../x.txt", "sample.pdf", "x.xlsx", "x.png"] {
            assert!(e.seal_material(&id, name, "source", b"broken").is_err());
        }
        for name in ["capture.heic", "design.dwg", "README", "notes.html"] {
            let bytes = b"\x00\xffraw data";
            let pin = e.seal_material(&id, name, "source", bytes).unwrap();
            assert_eq!(pin.media_type, "application/octet-stream");
            assert_eq!(e.read_material(&pin).unwrap(), bytes);
        }
        let data = b"# Hi";
        let lease = begin(&e, &id, "alice", &request(data)).unwrap();
        finish(&e, &id, "alice", &lease, true).unwrap();
        assert!(append(&e, "alice", &id, &block(&lease, 0, data), data).is_err());
        let a = e.seal_material(&id, "a.md", "example", data).unwrap();
        let b = e.seal_material(&id, "a.md", "example", data).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.media_type, "text/markdown");
        assert_eq!(e.read_material(&a).unwrap(), data);
    }
}

#[cfg(test)]
mod range_probe {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    #[test]
    #[ignore = "reserves the whole process upload budget, run separately"]
    fn assembly_reservations_are_released_after_an_error() {
        assert!(Assembly::reserve(MAX_FILE + 1).is_none());
        let first = Assembly::reserve(MAX_FILE).unwrap();
        let second = Assembly::reserve(MAX_FILE).unwrap();
        assert!(
            std::thread::spawn(|| Assembly::reserve(1).is_none())
                .join()
                .unwrap()
        );
        drop(first);
        let attempt = || -> Result<()> {
            let _pending = Assembly::reserve(MAX_FILE).unwrap();
            Err(err("storage", "interrupted"))
        };
        assert!(attempt().is_err());
        assert!(Assembly::reserve(MAX_FILE).is_some());
        drop(second);
        assert_eq!(ASSEMBLING.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn corrupted_material_cannot_supply_a_slice() {
        let root = tempfile::tempdir().unwrap();
        let w =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"corrupt"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let e = w.project_engine(Some(&project)).unwrap();
        let data = vec![b'a'; CHUNK + 3];
        let pin = e
            .seal_material(&project, "example.txt", "example", &data)
            .unwrap();
        let root = PathBuf::from(e.store.root());
        let db = rusqlite::Connection::open_with_flags(
            root.join("project.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let path: String = db
            .query_row(
                "SELECT relative_path FROM artifacts WHERE relative_path LIKE '%/materials/%.bin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut body = OpenOptions::new()
            .write(true)
            .open(root.join(path))
            .unwrap();
        body.seek(SeekFrom::Start(CHUNK as u64)).unwrap();
        body.write_all(b"b").unwrap();
        assert_eq!(e.read_material_range(&pin, 0, 1).unwrap(), b"a");
        assert!(e.read_material_range(&pin, CHUNK as u64 - 1, 2).is_err());
        assert!(e.read_material(&pin).is_err());
    }

    #[test]
    #[ignore = "64 MiB real files, compare with DEVDESK_PROBE_FULL_READ=1"]
    fn measure_material_windows() {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters()).unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"windows"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = w.project_engine(Some(&project)).unwrap();
        let full = std::env::var_os("DEVDESK_PROBE_FULL_READ").is_some();
        let small = engine
            .seal_material(&project, "small.txt", "example", b"short")
            .unwrap();
        let block = vec![b'a'; CHUNK];
        let digest = MaterialRef::digest(&block);
        for count in [1, 8, 64] {
            let mut hash = Sha256::new();
            for _ in 0..count {
                hash.update(&block);
            }
            let req = json!({"command_id":devdesk_core::id(),"size":count*CHUNK,"sha256":format!("{:x}",hash.finalize()),"name":"large.csv","purpose":"example"});
            let lease = begin(&engine, &project, "reader", &req).unwrap();
            for n in 0..count {
                let part = json!({"upload_id":lease["upload_id"],"offset":n*CHUNK,"sha256":digest});
                append(&engine, "reader", &project, &part, &block).unwrap();
            }
            let start = Instant::now();
            let pin: MaterialRef =
                serde_json::from_value(finish(&engine, &project, "reader", &lease, false).unwrap())
                    .unwrap();
            let seal = start.elapsed();
            let mut times = vec![];
            for _ in 0..4 {
                let start = Instant::now();
                let bytes = if full {
                    engine.read_material(&pin).unwrap()[..CHUNK].to_vec()
                } else {
                    engine.read_material_range(&pin, 0, CHUNK as u64).unwrap()
                };
                let window = start.elapsed();
                assert_eq!(bytes, block);
                let start = Instant::now();
                assert_eq!(engine.read_material(&small).unwrap(), b"short");
                times.push((window, start.elapsed()));
            }
            eprintln!("full={full} size={count} seal={seal:?} range/small={times:?}");
        }
    }
}
