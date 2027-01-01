//! Project-local storage for immutable bodies selected by the SQLite codec.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;
use std::sync::Arc;

const KEY: &str = "$devdesk_project_payload_v1";
const TEXT_PREFIX: &str = "\u{1d}devdesk-payload/v1:";
const MIN_BYTES: usize = 512;
// Short native frames and the authorization fence can commit with their poll
// observation. Larger bodies and repeatedly referenced session input stay external.
const INLINE_NATIVE_OBSERVATION_BYTES: usize = 4096;
const COMPRESSED_PACK_PREFIX: &str = "gzip-";

type PackFiles = BTreeMap<PathBuf, (File, u64, u64)>;

thread_local! {
    static STAGED_DIRECTORIES: std::cell::RefCell<Option<BTreeSet<PathBuf>>> = const { std::cell::RefCell::new(None) };
    static OPEN_PACKS: std::cell::RefCell<Option<PackFiles>> = const { std::cell::RefCell::new(None) };
    static RESET_FIELDS: std::cell::RefCell<Option<ResetFields>> = const { std::cell::RefCell::new(None) };
}

struct ResetFields {
    connection: PathBuf,
    decoded: BTreeMap<Body, Arc<Value>>,
    order: VecDeque<Body>,
    bytes: usize,
    limits: FieldLimits,
}

#[derive(Clone, Copy)]
struct FieldLimits {
    field: usize,
    total: usize,
    count: usize,
}

const RESET_LIMITS: FieldLimits = FieldLimits {
    field: 128 * 1024,
    total: 16 * 1024 * 1024,
    count: 1024,
};
/// One observation reads the same steps several times, and a step holds its whole change.
const OBSERVATION_LIMITS: FieldLimits = FieldLimits {
    field: 32 * 1024 * 1024,
    total: 64 * 1024 * 1024,
    count: 1024,
};

pub(super) struct ResetReadScope {
    outer: Option<ResetFields>,
    _packs: ReadScope,
}

/// Bodies are named by their digest and never change, so an observation checks and decodes
/// each one once. A scope inside another one does nothing; the outer one stays in charge.
pub(super) struct ObservationBodies(bool);

pub(super) fn observation_bodies(database: &Path) -> ObservationBodies {
    // SQLite reports the resolved name of the file it opened.
    let database = database
        .canonicalize()
        .unwrap_or_else(|_| database.to_owned());
    ObservationBodies(RESET_FIELDS.with_borrow_mut(|cache| {
        if cache.is_some() {
            return false;
        }
        *cache = Some(ResetFields::new(database, OBSERVATION_LIMITS));
        true
    }))
}

impl devdesk_core::ports::QueryObservation for ObservationBodies {}
impl Drop for ObservationBodies {
    fn drop(&mut self) {
        if self.0 {
            RESET_FIELDS.with_borrow_mut(|cache| *cache = None);
        }
    }
}

impl ResetFields {
    fn new(connection: PathBuf, limits: FieldLimits) -> Self {
        Self {
            connection,
            decoded: BTreeMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            limits,
        }
    }
}

/// Repeated projections can share a body within this reset's SQLite snapshot.
pub(super) fn reset_read_scope(conn: &Connection) -> ResetReadScope {
    let own = conn
        .path()
        .map(|path| ResetFields::new(path.into(), RESET_LIMITS));
    ResetReadScope {
        outer: RESET_FIELDS.with_borrow_mut(|cache| std::mem::replace(cache, own)),
        _packs: read_scope(),
    }
}

impl Drop for ResetReadScope {
    fn drop(&mut self) {
        let outer = self.outer.take();
        RESET_FIELDS.with_borrow_mut(|cache| *cache = outer);
    }
}

pub(super) struct ReadScope(bool);

pub(super) fn read_scope() -> ReadScope {
    ReadScope(OPEN_PACKS.with_borrow_mut(|scope| {
        if scope.is_some() {
            return false;
        }
        *scope = Some(BTreeMap::new());
        feature_pack::reuse_archives(true);
        true
    }))
}

impl Drop for ReadScope {
    fn drop(&mut self) {
        if self.0 {
            OPEN_PACKS.with_borrow_mut(|scope| *scope = None);
            feature_pack::reuse_archives(false);
        }
    }
}

fn sync_directory(path: &Path) -> Result<()> {
    if STAGED_DIRECTORIES.with_borrow_mut(|scope| {
        scope.as_mut().is_some_and(|dirs| {
            dirs.insert(path.to_owned());
            true
        })
    }) {
        return Ok(());
    }
    File::open(path).and_then(|f| f.sync_all()).map_err(storage)
}

/// The offline candidate cannot be published until every directory is durable.
pub(super) fn stage<T>(write: impl FnOnce() -> Result<T>) -> Result<T> {
    STAGED_DIRECTORIES.with_borrow_mut(|scope| *scope = Some(BTreeSet::new()));
    let result = write();
    let directories = STAGED_DIRECTORIES.with_borrow_mut(Option::take).unwrap();
    let value = result?;
    for dir in directories.into_iter().rev() {
        sync_directory(&dir)?;
    }
    Ok(value)
}

// The index must inspect a hydrated value or defer classification.
pub(super) fn is_external_reference(value: &Value) -> bool {
    value.get(KEY).is_some()
        || value
            .as_str()
            .is_some_and(|text| text.starts_with(TEXT_PREFIX))
}

pub(super) fn enabled(conn: &Connection) -> Result<bool> {
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(storage)?;
    Ok(version >= PROJECT_SCHEMA_VERSION)
}

// The leading decimal length keeps the history byte budget available in SQL.
pub(super) const CONVERSATION_BYTES: &str =
    "CASE WHEN substr(content,1,3)=char(29)||'h:' THEN CAST(substr(content,4) AS INTEGER)
          WHEN substr(content,1,20)=char(29)||'devdesk-payload/v1:'
          THEN CAST(substr(content,21) AS INTEGER) ELSE length(CAST(content AS BLOB)) END";

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, Serialize)]
struct Body {
    sha256: String,
    bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact: Option<String>,
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn object_path(root: &Path, hash: &str, create: bool) -> Result<PathBuf> {
    require(valid_hash(hash), "无效正文摘要")?;
    let mut dir = root.to_path_buf();
    for part in ["payloads", "objects", &hash[..2], &hash[2..4]] {
        let parent = dir;
        dir = parent.join(part);
        reject_symlink(&dir)?;
        if create && !dir.is_dir() {
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(storage(e)),
            }
            reject_symlink(&dir)?;
            sync_directory(&parent)?;
        }
    }
    let path = dir.join(hash);
    reject_symlink(&path)?;
    Ok(path)
}

#[cfg(test)]
thread_local! {
    static VERIFIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn verify(body: &Body, bytes: &[u8]) -> Result<()> {
    #[cfg(test)]
    VERIFIED.set(VERIFIED.get() + 1);
    require(
        bytes.len() == body.bytes && format!("{:x}", Sha256::digest(bytes)) == body.sha256,
        "项目正文长度或摘要不符",
    )
}

fn put(root: &Path, bytes: &[u8], artifact: Option<&Artifact>) -> Result<Body> {
    put_body(root, bytes, artifact, true)
}

fn put_body(
    root: &Path,
    bytes: &[u8],
    artifact: Option<&Artifact>,
    reuse_pack: bool,
) -> Result<Body> {
    let mut body = Body {
        sha256: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len(),
        artifact: None,
    };
    if let Some(artifact) = artifact.filter(|a| a.sha256 == body.sha256)
        && FileArtifacts::new(root.to_owned())
            .read(artifact)
            .is_ok_and(|sealed| sealed == bytes)
    {
        body.artifact = Some(artifact.id.clone());
        return Ok(body);
    }
    let path = object_path(root, &body.sha256, false)?;
    if path.is_file() {
        verify(&body, &fs::read(&path).map_err(storage)?)?;
        // A concurrent publisher may have linked the file before syncing its directory.
        sync_directory(path.parent().unwrap())?;
        return Ok(body);
    }
    if reuse_pack
        && (root.join("payloads/packs").is_dir() || feature_pack::has_archive_directory(root))
    {
        let conn = Connection::open_with_flags(
            root.join("project.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(storage)?;
        if enabled(&conn)?
            && let Some(bytes) = packed(&conn, root, &body.sha256, body.bytes)?
        {
            verify(&body, &bytes)?;
            return Ok(body);
        }
    }
    let path = object_path(root, &body.sha256, true)?;
    let parent = path.parent().unwrap();
    let pending = parent.join(format!(".{}.pending", id()));
    let outcome = (|| -> Result<()> {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)
            .map_err(storage)?;
        out.write_all(bytes)
            .and_then(|()| out.sync_all())
            .map_err(storage)?;
        match fs::hard_link(&pending, &path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                reject_symlink(&path)?;
                verify(&body, &fs::read(&path).map_err(storage)?)?;
            }
            Err(e) => return Err(storage(e)),
        }
        sync_directory(parent)
    })();
    let _ = fs::remove_file(pending);
    outcome?;
    Ok(body)
}

/// Where a body is, and what its record says about it.
struct Located {
    root: PathBuf,
    artifact: Option<Artifact>,
}

fn locate(conn: &Connection, body: &Body) -> Result<Located> {
    let root =
        project_storage::connection_root(conn).ok_or_else(|| err("storage", "项目正文目录缺失"))?;
    let artifact = body
        .artifact
        .as_ref()
        .map(|id| {
            let artifact: Artifact = load_table_filtered_params(conn, "artifacts", "id=?1", &[id])?
                .pop()
                .ok_or_else(|| err("storage", "正文引用的封存记录缺失"))?;
            require(body.sha256 == artifact.sha256, "正文引用的封存摘要改变")?;
            Ok::<_, Error>(artifact)
        })
        .transpose()?;
    Ok(Located { root, artifact })
}

/// Reads a body from its file and checks it against its digest.
fn load(conn: &Connection, body: &Body, at: &Located) -> Result<Option<Vec<u8>>> {
    let _span = performance::Span::new("payload.io");
    let bytes = if let Some(artifact) = &at.artifact {
        let files = FileArtifacts::new(at.root.clone());
        if feature_cache::connection_feature(conn).is_some() {
            files.read_bound(conn, artifact)?
        } else {
            Some(files.read(artifact)?)
        }
    } else {
        match fs::read(object_path(&at.root, &body.sha256, false)?) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                packed(conn, &at.root, &body.sha256, body.bytes)?
            }
            Err(e) => return Err(storage(e)),
        }
    };
    if let Some(bytes) = &bytes {
        let _span = performance::Span::new("payload.verify");
        verify(body, bytes)?;
    }
    Ok(bytes)
}

fn complete(body: &Body, bytes: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let bytes = bytes.ok_or_else(|| err("storage", MISSING_BODY))?;
    require(bytes.len() == body.bytes, "项目正文长度与引用不符")?;
    Ok(bytes)
}

fn read(conn: &Connection, body: &Body) -> Result<Vec<u8>> {
    let at = locate(conn, body)?;
    let load = || load(conn, body, &at);
    let bytes = if let Some(feature) = feature_cache::connection_feature(conn) {
        feature_cache::cached_body(&at.root, feature, &body.sha256, body.bytes, load)?
    } else {
        body_cache::checked(&body_file(conn, body, &at)?, &body.sha256, load)?
    };
    complete(body, bytes)
}

fn read_json(conn: &Connection, body: &Body) -> Result<Arc<Value>> {
    let parse = |bytes: Vec<u8>| -> Result<Value> {
        let _span = performance::Span::new("payload.json_decode");
        serde_json::from_slice(&bytes).map_err(storage)
    };
    if feature_cache::connection_feature(conn).is_some() {
        return parse(read(conn, body)?).map(Arc::new);
    }
    let at = locate(conn, body)?;
    body_cache::decoded(&body_file(conn, body, &at)?, &body.sha256, || {
        parse(complete(body, load(conn, body, &at)?)?)
    })
}

/// The file that holds a body now. Older bodies have moved from their own file into a pack.
fn body_file(
    conn: &Connection,
    body: &Body,
    Located { root, artifact }: &Located,
) -> Result<PathBuf> {
    if let Some(artifact) = artifact {
        return FileArtifacts::new(root.clone()).checked_path(&artifact.relative_path);
    }
    let own = object_path(root, &body.sha256, false)?;
    if own.exists() {
        return Ok(own);
    }
    match packed_entry(conn, &body.sha256)? {
        Some((pack, ..)) => pack_path(root, &pack),
        None => Ok(own),
    }
}

fn pack_path(root: &Path, pack: &str) -> Result<PathBuf> {
    require(
        uuid::Uuid::parse_str(pack.strip_prefix(COMPRESSED_PACK_PREFIX).unwrap_or(pack)).is_ok(),
        "无效正文归档包身份",
    )?;
    let base = root.join("payloads");
    let dir = base.join("packs");
    let path = dir.join(format!("{pack}.pack"));
    for entry in [&base, &dir, &path] {
        reject_symlink(entry)?;
    }
    Ok(path)
}

fn packed_entry(conn: &Connection, hash: &str) -> Result<Option<(String, u64, usize)>> {
    conn.prepare_cached("SELECT pack,offset,bytes FROM payload_pack_objects WHERE sha256=?1")
        .map_err(storage)?
        .query_row([hash], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(storage)
}

// In a compressed pack each object is independently readable. Its logical size stays
// in SQLite, while the envelope stores the number of physical bytes to read or erase.
fn pack_extent(
    file: &File,
    length: u64,
    pack: &str,
    offset: u64,
    bytes: usize,
    member_start: u64,
) -> Result<(u64, usize)> {
    let mut start = offset;
    let mut stored = bytes;
    if pack.starts_with(COMPRESSED_PACK_PREFIX) {
        let mut size = [0u8; 8];
        start = start
            .checked_add(size.len() as u64)
            .ok_or_else(|| err("storage", "正文归档偏移越界"))?;
        require(start <= length, "正文归档偏移越界")?;
        file.read_exact_at(&mut size, member_start + offset)
            .map_err(storage)?;
        stored = usize::try_from(u64::from_le_bytes(size)).map_err(storage)?;
        require(stored <= bytes, "正文归档压缩长度超出原大小预算")?;
    }
    require(
        start
            .checked_add(stored as u64)
            .is_some_and(|end| end <= length),
        "正文归档偏移越界",
    )?;
    Ok((member_start + start, stored))
}

fn packed(conn: &Connection, root: &Path, hash: &str, size: usize) -> Result<Option<Vec<u8>>> {
    let entry = packed_entry(conn, hash)?;
    let Some((pack, offset, bytes)) = entry else {
        return feature_pack::object(conn, root, hash, size);
    };
    require(bytes == size, "正文归档长度与引用不符")?;
    let extent = |file: &File, member_start: u64, length: u64| -> Result<Option<Vec<u8>>> {
        let _span = performance::Span::new("payload.io");
        let (start, stored) = pack_extent(file, length, &pack, offset, bytes, member_start)?;
        let mut value = vec![0; stored];
        file.read_exact_at(&mut value, start).map_err(storage)?;
        // Raw bytes are cheaper for incompressible objects and unambiguous by length.
        if stored == bytes {
            return Ok(Some(value));
        }
        let mut expanded = Vec::new();
        flate2::read::GzDecoder::new(value.as_slice())
            .take((bytes as u64).saturating_add(1))
            .read_to_end(&mut expanded)
            .map_err(storage)?;
        require(expanded.len() == bytes, "正文归档解压长度与索引不符")?;
        Ok(Some(expanded))
    };
    OPEN_PACKS.with_borrow_mut(|scope| {
        let key = root.join(&pack);
        if let Some((file, member_start, length)) = scope.as_ref().and_then(|packs| packs.get(&key))
        {
            return extent(file, *member_start, *length);
        }
        let (file, member_start, length) = {
            let _span = performance::Span::new("payload.io");
            if let Some(location) = feature_pack::payload_location(conn, root, &pack)? {
                location
            } else {
                let file = File::open(pack_path(root, &pack)?).map_err(storage)?;
                let length = file.metadata().map_err(storage)?.len();
                (file, 0, length)
            }
        };
        let value = extent(&file, member_start, length)?;
        if let Some(packs) = scope.as_mut().filter(|packs| packs.len() < 8) {
            packs.insert(key, (file, member_start, length));
        }
        Ok(value)
    })
}

pub(super) fn archived_artifact(
    root: &Path,
    id: Option<&str>,
    path: &str,
    sha256: &str,
) -> Result<Option<Vec<u8>>> {
    let db = root.join("project.sqlite3");
    reject_symlink(&db)?;
    if !db.is_file()
        || (!root.join("payloads/packs").is_dir() && !feature_pack::has_archive_directory(root))
    {
        return Ok(None);
    }
    let db = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    if !enabled(&db)? {
        return Ok(None);
    }
    let registered: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM artifacts WHERE (?1 IS NULL OR id=?1) AND relative_path=?2 AND sha256=?3)",
        params![id, path, sha256], |r| r.get(0),
    ).map_err(storage)?;
    let owner = if registered {
        None
    } else {
        feature_pack::archived_artifact_owner(&db, root, id, path, sha256)?
    };
    if !registered && owner.is_none() {
        return Ok(None);
    }
    let load = || -> Result<Option<Vec<u8>>> {
        let bytes = read_artifact_bytes(&db, root, sha256)?;
        if let Some(bytes) = &bytes {
            require(
                format!("{:x}", Sha256::digest(bytes)) == sha256,
                "Artifact 哈希不匹配",
            )?;
        }
        Ok(bytes)
    };
    if let Some(owner) = owner {
        return feature_cache::cached_body(root, &owner, sha256, usize::MAX, load);
    }
    load()
}

pub(super) fn read_artifact_bytes(
    db: &Connection,
    root: &Path,
    sha256: &str,
) -> Result<Option<Vec<u8>>> {
    let Some((_, _, bytes)) = packed_entry(db, sha256)? else {
        let loose = object_path(root, sha256, false)?;
        if loose.is_file() {
            let mut bytes = Vec::new();
            File::open(loose)
                .map_err(storage)?
                .read_to_end(&mut bytes)
                .map_err(storage)?;
            require(
                format!("{:x}", Sha256::digest(&bytes)) == sha256,
                "共享正文摘要不符",
            )?;
            return Ok(Some(bytes));
        }
        return feature_pack::object(db, root, sha256, usize::MAX);
    };
    packed(db, root, sha256, bytes)
}

fn field(root: &Path, value: &mut Value, keep: &[&str], artifact: Option<&Artifact>) -> Result<()> {
    field_with_limit(root, value, keep, artifact, MIN_BYTES)
}

fn field_with_limit(
    root: &Path,
    value: &mut Value,
    keep: &[&str],
    artifact: Option<&Artifact>,
    min_bytes: usize,
) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(storage)?;
    let text = std::str::from_utf8(&bytes).map_err(storage)?;
    if bytes.len() < min_bytes
        && !text.contains(KEY)
        && !text.contains("devdesk-payload/v1:")
        && value.get(history_archive::KEY).is_none()
    {
        return Ok(());
    }
    let mut projection = serde_json::Map::new();
    for key in keep {
        if let Some(item) = value.get(*key) {
            projection.insert((*key).to_owned(), item.clone());
        }
    }
    projection.insert(KEY.into(), json!(put(root, &bytes, artifact)?));
    *value = Value::Object(projection);
    Ok(())
}

fn fields(root: &Path, value: &mut Value, paths: &[&str]) -> Result<()> {
    for path in paths {
        if let Some(body) = value.pointer_mut(path) {
            field(root, body, &[], None)?;
        }
    }
    Ok(())
}

pub(super) fn result(root: &Path, value: &mut Value) -> Result<()> {
    if value.get(KEY).is_none()
        && value.get(history_archive::KEY).is_none()
        && value["execution"].is_object()
    {
        fields(
            root,
            &mut value["execution"],
            &["/inputs", "/rework_workspace", "/runtime_context"],
        )?;
    } else {
        field(root, value, &[], None)?;
    }
    Ok(())
}

pub(super) fn step(root: &Path, value: &mut Value) -> Result<()> {
    fields(
        root,
        value,
        &["/inputs", "/rework_workspace", "/runtime_context"],
    )
}

// SQL-facing fields stay in the small projection. Only these positions carry
// references, so a literal object elsewhere cannot become a file read.
fn governance_fields(
    kind: &str,
    data: &mut Value,
    source_fields_only: bool,
    mut visit: impl FnMut(&mut Value, &[&str], &str) -> Result<()>,
) -> Result<()> {
    let paths: &[&str] = match kind {
        "workflow_output" | "typed_material" => {
            if !source_fields_only && let Some(value) = data.get_mut("value") {
                visit(value, &["owner_id", "workspace_id", "revision"], "/value")?;
            }
            return Ok(());
        }
        "workflow_instance" => {
            for e in data
                .get_mut("steps")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                visit_paths(e, STEP_BODIES, source_fields_only, &mut visit)?;
            }
            &["/inputs"]
        }
        "workflow_execution_history" => {
            return visit_paths(data, STEP_BODIES, source_fields_only, visit);
        }
        "workflow_change" => &["/preview"],
        "workflow_retry_draft" => &["/value"],
        "platform_call" => {
            if let Some(receipt) = data.get_mut("receipt") {
                visit(receipt, &["workspace_id", "revision", "status"], "/receipt")?;
            }
            &["/request/arguments"]
        }
        "platform_effect_intent" => &["/plan/action", "/plan/basis"],
        "platform_effect_observation" => {
            if let Some(value) = data.pointer_mut("/result/Ok") {
                visit(
                    value,
                    &[
                        "head",
                        "head_branch",
                        "branch",
                        "number",
                        "merge_commit",
                        "merged",
                    ],
                    "/result/Ok",
                )?;
            }
            &["/result/Err"]
        }
        "controller_action_observation" => &["/result/Ok", "/result/Err"],
        "controller_tool_call" => &["/arguments", "/receipt"],
        "platform_reply_intent"
        | "platform_tool_reply"
        | "controller_reply_grant"
        | "controller_tool_reply" => &["/receipt"],
        "provider_poll_observation" => &["/session", "/value", "/authority", "/turn"],
        "workflow_intent" => &["/command/payload/arguments", "/command/payload/input"],
        "command_context" => &["/request_digest"],
        "sealed_command_intent" => &["/fingerprint", "/changes"],
        "configured_execution_task" | "archived_configured_execution_task" => {
            if let Some(task) = data.get_mut("task") {
                visit(task, &["$source"], "/task")?;
            }
            &["/rendered_input"]
        }
        "conversation_capture_intent" | "captured_experience_intent" => &["/session"],
        "provider_observation_batch" => &["/checkpoint"],
        "maintenance_recovery_archive" => &["/originals"],
        "workflow_reconciliation_observation" => &["/value"],
        _ => &[],
    };
    visit_paths(data, paths, source_fields_only, visit)
}

const STEP_BODIES: &[&str] = &["/inputs", "/rework_workspace", "/runtime_context"];
const COMMAND_BODIES: &[&str] = &["/3/arguments", "/3/input"];

fn visit_paths(
    value: &mut Value,
    paths: &[&str],
    source_fields_only: bool,
    mut visit: impl FnMut(&mut Value, &[&str], &str) -> Result<()>,
) -> Result<()> {
    for path in paths {
        if source_fields_only && path.split('/').any(source_views::factual_field) {
            continue;
        }
        if let Some(body) = value.pointer_mut(path) {
            visit(body, &[], path)?;
        }
    }
    Ok(())
}

fn visit_step(
    value: &mut Value,
    mut visit: impl FnMut(&mut Value, &[&str]) -> Result<()>,
) -> Result<()> {
    visit_paths(value, STEP_BODIES, false, |body, keep, _| visit(body, keep))
}

pub(super) fn governance(
    root: &Path,
    kind: &str,
    data: &mut Value,
    artifact: Option<&Artifact>,
) -> Result<()> {
    governance_fields(kind, data, false, |value, keep, path| {
        if kind == "command_context" {
            // Retain the exact audit text while sharing its large literal parameters.
            let canonical = value.as_str().and_then(|s| {
                serde_json::from_str::<Value>(s).ok().filter(|v| {
                    v.is_array() && serde_json::to_string(v).is_ok_and(|encoded| encoded == s)
                })
            });
            if let Some(mut command) = canonical {
                fields(root, &mut command, COMMAND_BODIES)?;
                let encoded = format!("{TEXT_PREFIX}json:{}", command);
                if encoded.len() < value.as_str().unwrap().len() {
                    *value = json!(encoded);
                    return Ok(());
                }
            }
        }
        let min_bytes = if artifact.is_some()
            && matches!(kind, "workflow_output" | "typed_material")
        {
            0
        } else if kind == "provider_poll_observation" && matches!(path, "/value" | "/authority") {
            INLINE_NATIVE_OBSERVATION_BYTES
        } else {
            MIN_BYTES
        };
        field_with_limit(
            root,
            value,
            keep,
            if matches!(kind, "workflow_output" | "typed_material") {
                artifact
            } else {
                None
            },
            min_bytes,
        )
    })
}

pub(super) fn restore_governance(conn: &Connection, kind: &str, data: &mut Value) -> Result<()> {
    history_archive::json_body(conn, "governance_records", None, data)?;
    governance_fields(kind, data, false, |value, _, _| {
        if kind == "command_context"
            && let Some(text) = value.as_str().filter(|s| s.starts_with(TEXT_PREFIX))
        {
            *value = json!(unpack_text(conn, text.to_owned())?);
        } else {
            restore_field(conn, value)?;
        }
        Ok(())
    })
}

/// For a reset, only fields that the source codec visits can require a rewrite.
pub(super) fn governance_uses_sources(conn: &Connection, kind: &str, data: &Value) -> Result<bool> {
    let mut candidate = data.clone();
    history_archive::json_body(conn, "governance_records", None, &mut candidate)?;
    if source_views::uses_source_codec(&candidate) {
        return Ok(true);
    }
    let mut uses_sources = false;
    governance_fields(kind, &mut candidate, true, |value, _, _| {
        if uses_sources {
            return Ok(());
        }
        if kind == "command_context"
            && let Some(text) = value.as_str().and_then(|s| s.strip_prefix(TEXT_PREFIX))
        {
            // The JSON payload codec reconstructs the original command array as
            // a string. Its nested fields cannot become source references.
            if !text.starts_with("json:") {
                let text = unpack_text(conn, value.as_str().unwrap().to_owned())?;
                uses_sources = source_views::is_encoded_text(&text);
            }
        } else if value.get(KEY).is_some() {
            restore_field(conn, value)?;
            uses_sources = source_views::uses_source_codec(value);
        }
        Ok(())
    })?;
    Ok(uses_sources)
}

pub(super) fn restore_step(conn: &Connection, value: &mut Value) -> Result<()> {
    visit_step(value, |value, _| restore_field(conn, value))
}

pub(super) fn pack_text(root: &Path, text: &str) -> Result<String> {
    if text.len() < MIN_BYTES
        && !text.starts_with(TEXT_PREFIX)
        && !history_archive::is_archived_text(text)
    {
        return Ok(text.into());
    }
    let body = put(root, text.as_bytes(), None)?;
    Ok(format!("{TEXT_PREFIX}{}:{}", body.bytes, body.sha256))
}

/// Model reasoning is an opaque, non-authoritative trace. An earlier cleanup removed reasoning
/// bodies as orphans, and a missing one must not make the whole conversation unreadable.
pub(super) fn unpack_reasoning_text(conn: &Connection, text: String) -> Result<String> {
    match unpack_text(conn, text) {
        Err(error) if error.code == "storage" && error.message == MISSING_BODY => {
            Ok("（推理正文已丢失，仅影响该推理记录）".into())
        }
        other => other,
    }
}

const MISSING_BODY: &str = "项目正文文件缺失";

pub(super) fn unpack_text(conn: &Connection, text: String) -> Result<String> {
    let mut text = history_archive::text(conn, "conversation_events", None, text)?;
    let Some(marker) = text.strip_prefix(TEXT_PREFIX) else {
        return Ok(text);
    };
    if !enabled(conn)? {
        return Ok(text);
    }
    if let Some(encoded) = marker.strip_prefix("json:") {
        let mut value: Value = serde_json::from_str(encoded).map_err(storage)?;
        visit_paths(&mut value, COMMAND_BODIES, false, |v, _, _| {
            restore_field(conn, v)
        })?;
        return Ok(value.to_string());
    }
    let (size, hash) = marker
        .split_once(':')
        .ok_or_else(|| err("storage", "无效正文引用"))?;
    let body = Body {
        sha256: hash.into(),
        bytes: size.parse().map_err(storage)?,
        artifact: None,
    };
    text.clear();
    String::from_utf8(read(conn, &body)?).map_err(storage)
}

fn restore_field(conn: &Connection, value: &mut Value) -> Result<()> {
    if let Some(pointer) = value.get(KEY)
        && enabled(conn)?
    {
        let body = serde_json::from_value(pointer.clone()).map_err(storage)?;
        let cached = RESET_FIELDS.with_borrow(|scope| {
            scope
                .as_ref()
                .filter(|cache| {
                    conn.path()
                        .is_some_and(|path| Path::new(path) == cache.connection)
                })
                .and_then(|cache| cache.decoded.get(&body).cloned())
        });
        if let Some(decoded) = cached {
            performance::record("payload.reset_field_cache_hit", 0.0);
            *value = owned(decoded);
            return Ok(());
        }
        let decoded = read_json(conn, &body)?;
        RESET_FIELDS.with_borrow_mut(|scope| {
            if let Some(cache) = scope.as_mut().filter(|cache| {
                body.bytes <= cache.limits.field
                    && conn
                        .path()
                        .is_some_and(|path| Path::new(path) == cache.connection)
            }) {
                while cache.bytes + body.bytes > cache.limits.total
                    || cache.order.len() >= cache.limits.count
                {
                    let oldest = cache.order.pop_front().unwrap();
                    cache.bytes -= oldest.bytes;
                    cache.decoded.remove(&oldest);
                }
                cache.bytes += body.bytes;
                cache.order.push_back(body.clone());
                cache.decoded.insert(body, decoded.clone());
            }
        });
        *value = owned(decoded);
    }
    Ok(())
}

/// A reader owns what it gets. The last one takes the value instead of a copy.
fn owned(value: Arc<Value>) -> Value {
    Arc::try_unwrap(value).unwrap_or_else(|shared| (*shared).clone())
}

pub(super) fn decode_result(conn: &Connection, raw: &str) -> Result<Value> {
    let mut value: Value = serde_json::from_str(raw).map_err(storage)?;
    history_archive::json_body(conn, "operations", None, &mut value)?;
    if value.get(KEY).is_some() {
        restore_field(conn, &mut value)?;
    } else if let Some(execution) = value.get_mut("execution") {
        restore_step(conn, execution)?;
    }
    Ok(value)
}

pub(super) fn decode_step(conn: &Connection, raw: &str) -> Result<Value> {
    let mut value: Value = {
        let _span = performance::Span::new("workflow.row_decode");
        serde_json::from_str(raw).map_err(storage)?
    };
    restore_step(conn, &mut value)?;
    Ok(value)
}

fn mark(value: &Value, live: &mut BTreeMap<String, Body>) -> Result<()> {
    if let Some(pointer) = value.get(KEY) {
        let body: Body = serde_json::from_value(pointer.clone()).map_err(storage)?;
        require(valid_hash(&body.sha256), "无效正文引用摘要")?;
        if body.artifact.is_none() {
            live.insert(body.sha256.clone(), body);
        }
        return Ok(());
    }
    match value {
        Value::Object(values) => {
            for value in values.values() {
                mark(value, live)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                mark(value, live)?;
            }
        }
        Value::String(text) => {
            if let Some(encoded) = text.strip_prefix(TEXT_PREFIX) {
                if let Some(json) = encoded.strip_prefix("json:") {
                    mark(&serde_json::from_str(json).map_err(storage)?, live)?;
                } else {
                    let (bytes, hash) = encoded
                        .split_once(':')
                        .ok_or_else(|| err("storage", "无效正文引用"))?;
                    require(valid_hash(hash), "无效正文引用摘要")?;
                    live.insert(
                        hash.into(),
                        Body {
                            sha256: hash.into(),
                            bytes: bytes.parse().map_err(storage)?,
                            artifact: None,
                        },
                    );
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn loose_paths(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let objects = root.join("payloads/objects");
    reject_symlink(&root.join("payloads"))?;
    reject_symlink(&objects)?;
    if !objects.is_dir() {
        return Ok(paths);
    }
    for first in fs::read_dir(objects).map_err(storage)? {
        let first = first.map_err(storage)?;
        if !first.file_type().map_err(storage)?.is_dir() {
            continue;
        }
        for second in fs::read_dir(first.path()).map_err(storage)? {
            let second = second.map_err(storage)?;
            if !second.file_type().map_err(storage)?.is_dir() {
                continue;
            }
            for object in fs::read_dir(second.path()).map_err(storage)? {
                let object = object.map_err(storage)?;
                if !object.file_type().map_err(storage)?.is_file() {
                    continue;
                }
                let path = object.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if (valid_hash(name) && object_path(root, name, false)? == path)
                    || name
                        .strip_prefix('.')
                        .and_then(|s| s.strip_suffix(".pending"))
                        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
                {
                    paths.push(path);
                }
            }
        }
    }
    Ok(paths)
}

pub(super) fn verify_migration_bodies(conn: &Connection) -> Result<()> {
    let _scope = read_scope();
    for body in referenced_bodies(conn)?.values() {
        read(conn, body)?;
    }
    Ok(())
}

fn referenced_bodies(conn: &Connection) -> Result<BTreeMap<String, Body>> {
    referenced_bodies_from(conn, conn)
}

fn referenced_bodies_from(conn: &Connection, rows: &Connection) -> Result<BTreeMap<String, Body>> {
    let mut live = BTreeMap::new();
    let mut cold = BTreeMap::<i64, Vec<(String, String, bool)>>::new();
    let _history = history_archive::read_scope();
    for (sql, text) in [
        (
            "SELECT CAST(data AS TEXT),type FROM governance_records WHERE instr(data,'devdesk_')>0 OR instr(data,'devdesk-payload/v1:')>0",
            false,
        ),
        (
            "SELECT CAST(result AS TEXT),'' FROM operations WHERE instr(result,'devdesk_')>0",
            false,
        ),
        (
            "SELECT content,'' FROM conversation_events WHERE (kind IN ('user','tool','assistant','reasoning') AND substr(content,1,20)=char(29)||'devdesk-payload/v1:') OR substr(content,1,3)=char(29)||'h:'",
            true,
        ),
    ] {
        let mut statement = rows.prepare(sql).map_err(storage)?;
        let mut rows = statement.query([]).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let raw: String = row.get(0).map_err(storage)?;
            let kind: String = row.get(1).map_err(storage)?;
            let value = if text {
                Value::String(raw)
            } else {
                serde_json::from_str(&raw).map_err(storage)?
            };
            let marker = if text {
                value.as_str()
            } else {
                value.get(history_archive::KEY).and_then(Value::as_str)
            };
            if let Some((marker, block)) =
                marker.and_then(|marker| Some((marker, history_archive::block_id(marker)?)))
            {
                cold.entry(block)
                    .or_default()
                    .push((marker.to_owned(), kind, text));
                continue;
            }
            mark_record(value, &kind, text, &mut live)?;
        }
    }
    // Row order can interleave blocks. Resolve one block at a time so scanning
    // a legacy pack only decompresses each block once with the bounded cache.
    for (marker, kind, text) in cold.into_values().flatten() {
        let value = if text {
            Value::String(history_archive::text(
                conn,
                "conversation_events",
                None,
                marker,
            )?)
        } else {
            let table = if kind.is_empty() {
                "operations"
            } else {
                "governance_records"
            };
            let mut value = json!({history_archive::KEY: marker});
            history_archive::json_body(conn, table, None, &mut value)?;
            value
        };
        mark_record(value, &kind, text, &mut live)?;
    }
    Ok(live)
}

fn mark_record(
    mut value: Value,
    kind: &str,
    text: bool,
    live: &mut BTreeMap<String, Body>,
) -> Result<()> {
    if text || value.get(KEY).is_some() && kind.is_empty() {
        return mark(&value, live);
    }
    if !kind.is_empty() {
        return governance_fields(kind, &mut value, false, |v, _, _| mark(v, live));
    }
    if let Some(step) = value.get_mut("execution") {
        visit_step(step, |v, _| mark(v, live))?;
    }
    Ok(())
}

pub(super) fn stage_feature_objects(
    project: &Connection,
    feature: &Connection,
    root: &Path,
    stage: &Path,
) -> Result<Vec<(String, PathBuf)>> {
    let mut objects = BTreeMap::new();
    for (hash, body) in referenced_bodies_from(project, feature)? {
        let path = stage.join(&hash);
        fs::write(&path, read(project, &body)?).map_err(storage)?;
        objects.insert(hash, path);
    }
    for artifact in load_table::<Artifact>(feature, "artifacts")? {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            objects.entry(artifact.sha256.clone())
        {
            let path = stage.join(entry.key());
            fs::write(
                &path,
                FileArtifacts::new(root.to_owned()).read_checked(&artifact)?,
            )
            .map_err(storage)?;
            entry.insert(path);
        }
    }
    Ok(objects.into_iter().collect())
}

pub(super) fn keep_archive_references(
    project: &Connection,
    archive: &Connection,
    hashes: &mut BTreeSet<String>,
) -> Result<()> {
    hashes.extend(referenced_bodies_from(project, archive)?.into_keys());
    Ok(())
}

// Small project-level replay results can travel with their existing receipt.
// The caller holds the payload publication fence until their old files are retired.
pub(super) fn inline_small_receipts(conn: &Connection) -> Result<()> {
    let mut query = conn
        .prepare_cached(
            r#"SELECT id,result FROM operations
           WHERE json_type(result,'$."$devdesk_project_payload_v1"')='object'
             AND json_extract(result,'$."$devdesk_project_payload_v1".bytes') <= ?1"#,
        )
        .map_err(storage)?;
    let rows = query
        .query_map([INLINE_NATIVE_OBSERVATION_BYTES], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    for (id, raw) in rows {
        let value = decode_result(conn, &raw)?;
        let value = value.to_string();
        if value.contains(KEY)
            || value.contains("devdesk-payload/v1:")
            || value.contains(history_archive::KEY)
        {
            continue;
        }
        conn.execute(
            "UPDATE operations SET result=?1 WHERE id=?2 AND result=?3",
            params![value, id, raw],
        )
        .map_err(storage)?;
    }
    Ok(())
}

pub(super) fn retire_orphans(
    conn: &Connection,
    root: &Path,
    mut retained: BTreeSet<String>,
) -> Result<()> {
    retained.extend(referenced_bodies(conn)?.into_keys());
    let mut artifacts = conn
        .prepare_cached("SELECT DISTINCT sha256 FROM artifacts")
        .map_err(storage)?;
    for hash in artifacts
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
    {
        retained.insert(hash.map_err(storage)?);
    }
    for path in loose_paths(root)? {
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| !retained.contains(name))
        {
            fs::remove_file(path).map_err(storage)?;
        }
    }
    Ok(())
}

pub(super) fn retire_archived_objects(
    conn: &Connection,
    root: &Path,
    features: &[String],
) -> Result<()> {
    let live = referenced_bodies(conn)?;
    let mut query = conn
        .prepare_cached(
            "SELECT DISTINCT sha256 FROM feature_pack_objects o
         WHERE feature_id IN (SELECT value FROM json_each(?1))
           AND NOT EXISTS(SELECT 1 FROM main.artifacts a WHERE a.sha256=o.sha256)",
        )
        .map_err(storage)?;
    for hash in query
        .query_map([json!(features).to_string()], |row| row.get::<_, String>(0))
        .map_err(storage)?
    {
        let hash = hash.map_err(storage)?;
        if !live.contains_key(&hash) {
            let path = object_path(root, &hash, false)?;
            if path.is_file() {
                fs::remove_file(&path).map_err(storage)?;
            }
        }
    }
    Ok(())
}

/// Preserve bytes still reached by live records before detaching a legacy
/// pack, or the sole scoped copy. Shared bytes keep one project-owned copy.
pub(super) fn preserve_before_feature_removal(
    conn: &Connection,
    root: &Path,
    feature: &str,
) -> Result<()> {
    let live = referenced_bodies(conn)?;
    let mut query = conn
        .prepare(
            "SELECT p.sha256,p.bytes FROM payload_pack_objects p JOIN feature_pack_members m
           ON m.kind='payload' AND m.identity=p.pack WHERE m.feature_id=?1
         UNION ALL SELECT o.sha256,NULL FROM feature_pack_objects o WHERE o.feature_id=?1
           AND NOT EXISTS(SELECT 1 FROM feature_pack_objects other
             WHERE other.sha256=o.sha256 AND other.feature_id!=?1)",
        )
        .map_err(storage)?;
    for row in query
        .query_map([feature], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<usize>>(1)?))
        })
        .map_err(storage)?
    {
        let (hash, size) = row.map_err(storage)?;
        let artifact = conn
            .prepare_cached("SELECT 1 FROM main.artifacts WHERE sha256=?1")
            .map_err(storage)?
            .exists([&hash])
            .map_err(storage)?;
        if !live.contains_key(&hash) && !artifact {
            continue;
        }
        let bytes = if let Some(size) = size {
            packed(conn, root, &hash, size)?
        } else {
            feature_pack::object(
                conn,
                root,
                &hash,
                if artifact {
                    usize::MAX
                } else {
                    live[&hash].bytes
                },
            )?
        }
        .ok_or_else(|| err("storage", "仍在使用的共享正文缺失"))?;
        // A separate reader can still see the retiring pack until commit.
        // Do not deduplicate a surviving reference against that pack.
        require(
            put_body(root, &bytes, None, false)?.sha256 == hash,
            "保留的共享正文摘要不符",
        )?;
    }
    conn.execute(
        "DELETE FROM payload_pack_objects WHERE pack IN
            (SELECT identity FROM feature_pack_members WHERE kind='payload' AND feature_id=?1)",
        [feature],
    )
    .map_err(storage)?;
    Ok(())
}

pub(super) fn purge_unreferenced<'a>(
    conn: &Connection,
    root: &Path,
    hashes: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let live = referenced_bodies(conn)?;
    for hash in hashes.filter(|hash| !live.contains_key(*hash)) {
        let artifact_references: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM artifacts WHERE sha256=?1)",
                [hash],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if artifact_references {
            continue;
        }
        if let Some((pack, archive_offset, logical_bytes)) = packed_entry(conn, hash)? {
            if feature_pack::payload_location(conn, root, &pack)?.is_some() {
                continue;
            }
            // Zero just the retired extent. Other bodies and already-open
            // read snapshots can retain their exact offsets in this pack.
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(pack_path(root, &pack)?)
                .map_err(storage)?;
            let (mut offset, mut bytes) = pack_extent(
                &file,
                file.metadata().map_err(storage)?.len(),
                &pack,
                archive_offset,
                logical_bytes,
                0,
            )?;
            let zeroes = [0; 8192];
            while bytes > 0 {
                let count = bytes.min(zeroes.len());
                file.write_all_at(&zeroes[..count], offset)
                    .map_err(storage)?;
                offset += count as u64;
                bytes -= count;
            }
            file.sync_data().map_err(storage)?;
            conn.execute("DELETE FROM payload_pack_objects WHERE sha256=?1", [hash])
                .map_err(storage)?;
        }
        let path = object_path(root, hash, false)?;
        match fs::remove_file(&path) {
            Ok(()) => sync_directory(path.parent().unwrap())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(storage(error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_binary_material_restores_by_exact_identity_and_rejects_corruption() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let bytes = b"\x89PNG\r\n\x1a\nzero\0and\xff";
        let files = FileArtifacts::new(root.clone());
        let seal = ArtifactSeal::binary(
            id(),
            &MaterialOwner::Global,
            "image/png",
            bytes,
            Origin::Human,
        )
        .unwrap();
        let artifact = files.seal_binary(&seal, bytes).unwrap();
        let pack = id();
        fs::create_dir_all(root.join("payloads/packs")).unwrap();
        let path = pack_path(&root, &pack).unwrap();
        fs::write(&path, bytes).unwrap();
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        conn.execute("INSERT INTO artifacts(id,relative_path,sha256,media_type,origin) VALUES(?1,?2,?3,?4,'human')",params![artifact.id,artifact.relative_path,artifact.sha256,artifact.media_type]).unwrap();
        conn.execute(
            "INSERT INTO payload_pack_objects(sha256,pack,offset,bytes) VALUES(?1,?2,0,?3)",
            params![artifact.sha256, pack, bytes.len()],
        )
        .unwrap();
        drop(conn);
        fs::remove_file(root.join(&artifact.relative_path)).unwrap();
        assert_eq!(files.read_binary(&artifact).unwrap(), bytes);
        assert!(files.read(&artifact).is_err());
        let mut bad = artifact.clone();
        bad.id = id();
        assert!(files.read_binary(&bad).is_err());
        fs::write(&path, vec![0; bytes.len()]).unwrap();
        assert!(files.read_binary(&artifact).is_err());
    }

    #[test]
    fn online_cleanup_keeps_bodies_of_every_externalized_conversation_kind() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        let text = "r".repeat(20_000);
        // The same kinds sql_rows externalizes when it writes and hydrates conversation events.
        for (index, kind) in ["user", "tool", "assistant", "reasoning"]
            .into_iter()
            .enumerate()
        {
            let packed = pack_text(&root, &format!("{kind}:{text}")).unwrap();
            conn.execute(
                "INSERT INTO conversation_events(id,session_id,turn_id,sequence,deduplication_key,kind,content,time) VALUES(?1,'s','t',?2,?1,?3,?4,0)",
                params![format!("event-{kind}"), index as i64, kind, packed],
            )
            .unwrap();
        }
        retire_orphans(&conn, &root, BTreeSet::new()).unwrap();
        for kind in ["user", "tool", "assistant", "reasoning"] {
            let content: String = conn
                .query_row(
                    "SELECT content FROM conversation_events WHERE id=?1",
                    [format!("event-{kind}")],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                unpack_text(&conn, content).unwrap(),
                format!("{kind}:{text}"),
                "{kind} body was removed as an orphan"
            );
        }
    }

    #[test]
    fn a_body_is_hashed_once_however_often_it_is_read() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        let text = "x".repeat(20_000);
        let packed = pack_text(&root, &text).unwrap();
        let before = VERIFIED.get();
        for _ in 0..5 {
            assert_eq!(unpack_text(&conn, packed.clone()).unwrap(), text);
        }
        assert_eq!(VERIFIED.get() - before, 1);

        let hash = packed.rsplit(':').next().unwrap();
        fs::write(object_path(&root, hash, false).unwrap(), "y".repeat(20_001)).unwrap();
        assert!(unpack_text(&conn, packed).is_err());
    }

    #[test]
    fn a_lost_reasoning_body_degrades_to_a_placeholder_but_other_kinds_still_fail() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        let packed = pack_text(&root, &"x".repeat(20_000)).unwrap();
        let hash = packed.rsplit(':').next().unwrap().to_owned();
        fs::remove_file(object_path(&root, &hash, false).unwrap()).unwrap();
        assert!(
            unpack_reasoning_text(&conn, packed.clone())
                .unwrap()
                .contains("推理正文已丢失")
        );
        assert!(unpack_text(&conn, packed).is_err());
    }

    #[test]
    fn a_body_is_decoded_once_until_its_file_changes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let database = root.join("project.sqlite3");
        let conn = Connection::open(&database).unwrap();
        // Larger than a reset would keep.
        let original = json!({"diff": "x".repeat(2 * 1024 * 1024)});
        let mut stored = original.clone();
        result(&root, &mut stored).unwrap();
        let read = || {
            let mut value = stored.clone();
            restore_field(&conn, &mut value).map(|()| value)
        };
        let reads = |report: &Value| report["spans"]["payload.json_decode"]["calls"].clone();

        let trace = performance::Trace::start();
        let mut first = read().unwrap();
        assert_eq!(first, original);
        first["diff"] = json!("changed by its reader");
        assert_eq!(read().unwrap(), original);
        let scope = observation_bodies(&database);
        assert_eq!(read().unwrap(), original);
        drop(observation_bodies(&database));
        assert_eq!(read().unwrap(), original);
        drop(scope);
        assert_eq!(reads(&trace.finish()), 1);

        let body: Body = serde_json::from_value(stored[KEY].clone()).unwrap();
        let file = object_path(&root, &body.sha256, false).unwrap();
        fs::remove_file(&file).unwrap();
        assert!(read().is_err(), "the file is gone");
        fs::write(&file, b"{}").unwrap();
        assert!(read().is_err(), "the file is another one");
        let _next = observation_bodies(&database);
        assert!(read().is_err(), "also in an observation");
    }

    #[test]
    fn online_cleanup_keeps_live_payloads_and_inlines_small_receipts() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        let small = json!({"result": "a".repeat(1024)});
        let large = json!({"result": "b".repeat(INLINE_NATIVE_OBSERVATION_BYTES)});
        let mut live_hashes = Vec::new();
        for (id, value) in [("small", &small), ("large", &large)] {
            let mut stored = value.clone();
            result(&root, &mut stored).unwrap();
            let body: Body = serde_json::from_value(stored[KEY].clone()).unwrap();
            live_hashes.push(body.sha256);
            conn.execute(
                "INSERT INTO operations(id,fingerprint,result) VALUES(?1,'original',?2)",
                params![id, stored.to_string()],
            )
            .unwrap();
        }
        let orphan = put(&root, b"abandoned before commit", None).unwrap();
        let shared = put(&root, b"retained by a legacy Feature", None).unwrap();
        inline_small_receipts(&conn).unwrap();
        retire_orphans(&conn, &root, BTreeSet::from([shared.sha256.clone()])).unwrap();
        for (hash, retained) in [
            (&live_hashes[0], false),
            (&live_hashes[1], true),
            (&orphan.sha256, false),
            (&shared.sha256, true),
        ] {
            assert_eq!(object_path(&root, hash, false).unwrap().exists(), retained);
        }
        for (id, expected) in [("small", small), ("large", large)] {
            let raw: String = conn
                .query_row("SELECT result FROM operations WHERE id=?1", [id], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(decode_result(&conn, &raw).unwrap(), expected);
        }
    }

    #[test]
    fn native_observation_inlines_small_frames_and_restores_both_formats() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        let small = json!({"session":{"binding":"s".repeat(800)},"authority":"a".repeat(550),
            "value":{"tool":"t".repeat(1000)}});
        let mut inline = small.clone();
        governance(&root, "provider_poll_observation", &mut inline, None).unwrap();
        assert_eq!(inline["value"], small["value"]);
        assert_eq!(inline["authority"], small["authority"]);
        assert!(inline["session"].get(KEY).is_some());
        restore_governance(&conn, "provider_poll_observation", &mut inline).unwrap();
        assert_eq!(inline, small);
        let mut old = small.clone();
        field(&root, &mut old["value"], &[], None).unwrap();
        restore_governance(&conn, "provider_poll_observation", &mut old).unwrap();
        assert_eq!(old, small);
        let mut large = json!({"value":{"tool":"t".repeat(4500)}});
        let expected = large.clone();
        governance(&root, "provider_poll_observation", &mut large, None).unwrap();
        assert!(large["value"].get(KEY).is_some());
        restore_governance(&conn, "provider_poll_observation", &mut large).unwrap();
        assert_eq!(large, expected);
    }

    #[test]
    fn concurrent_publication_and_literal_markers_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        drop(SqliteStore::open(&root).unwrap());
        let value = json!({KEY: "user-supplied literal", "execution":{"id":"x","inputs":{"content":"v".repeat(1024)}}});
        let stored = std::thread::scope(|scope| {
            let workers = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let mut stored = value.clone();
                        result(&root, &mut stored).unwrap();
                        stored
                    })
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert!(stored.windows(2).all(|pair| pair[0] == pair[1]));
        let conn = Connection::open(root.join("project.sqlite3")).unwrap();
        assert_eq!(decode_result(&conn, &stored[0].to_string()).unwrap(), value);
        let mut untouched = value.clone();
        restore_governance(&conn, "workflow_decision", &mut untouched).unwrap();
        assert_eq!(untouched, value);
    }
}
