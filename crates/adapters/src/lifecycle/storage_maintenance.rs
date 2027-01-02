//! Host-owned cache storage. Cached files linked to an idle session are
//! materialized privately before Docker can write to them.
use super::*;
use std::io::{BufReader, Read};
use std::os::unix::fs::PermissionsExt;

#[path = "session_cache.rs"]
mod session_cache;
pub(crate) use session_cache::CodexCache;

pub(crate) fn checkpoint(connection: &Connection) -> Result<()> {
    let busy: i64 = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(storage)?;
    if busy != 0 {
        eprintln!("DevDesk SQLite checkpoint: database busy, will retry on next startup");
    }
    Ok(())
}

fn entries(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    reject_symlink(dir)?;
    match fs::read_dir(dir) {
        Ok(entries) => entries.collect::<std::io::Result<_>>().map_err(storage),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(storage(e)),
    }
}

fn cache_subdir(home: &Path, suffix: &str) -> Result<PathBuf> {
    reject_symlink(home)?;
    let mut path = home.to_owned();
    for part in suffix.split('/') {
        path.push(part);
        reject_symlink(&path)?;
    }
    Ok(path)
}

fn private_directory(path: &Path) -> Result<()> {
    reject_symlink(path)?;
    fs::create_dir_all(path).map_err(storage)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(storage)
}

fn digest(path: &Path) -> Result<String> {
    let mut source = BufReader::new(File::open(path).map_err(storage)?);
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let bytes = source.read(&mut buffer).map_err(storage)?;
        if bytes == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..bytes]);
    }
}

fn replace(target: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<()> {
    let temp = target.with_file_name(format!(".devdesk-cache-{}.pending", id()));
    let result = write(&temp).and_then(|()| fs::rename(&temp, target));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(storage)
}

fn copy_private(source: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(dest.as_os_str().as_bytes())?;
        // Both paths belong to the locked dataset. clonefile creates a new
        // inode and falls back to a normal copy on other filesystems.
        if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return Ok(());
        }
    }
    fs::copy(source, dest).map(|_| ())
}

fn visit_files(
    dir: &Path,
    visit: &mut impl FnMut(&Path, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    for entry in entries(dir)? {
        let path = entry.path();
        let kind = entry.file_type().map_err(storage)?;
        if kind.is_dir() {
            visit_files(&path, visit)?;
        } else if kind.is_file() {
            visit(&path, &entry.metadata().map_err(storage)?)?;
        }
    }
    Ok(())
}

/// A relative path of plain names. The crates.io index has directories such as `-s`, and a
/// crate's file name carries a `+` when its version has build metadata.
fn prepared_path(path: &str) -> bool {
    path.len() <= 256
        && path.split('/').all(|name| {
            !name.is_empty()
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        })
}

/// Import only the files named by an independently approved manifest. The legacy
/// cache trees remain on disk and are never trusted by this path implicitly.
pub(crate) fn prepared_dependencies(
    source: &Path,
    dataset: &Path,
    manifest_digest: &str,
) -> Result<PathBuf> {
    require(
        source.is_absolute() && source.is_dir(),
        "准备缓存必须是绝对目录",
    )?;
    require(
        crate::domain_packages::is_digest(manifest_digest),
        "准备缓存清单摘要无效",
    )?;
    let store = cache_subdir(dataset, "prepared-dependency-cache")?;
    let published = store.join(manifest_digest);
    reject_symlink(&published)?;
    if published.is_dir() {
        return prepared_in_use(published);
    }

    let manifest_path = cache_subdir(source, "manifest.json")?;
    require(
        fs::metadata(&manifest_path).map_err(storage)?.len() <= 1024 * 1024,
        "准备缓存清单超过预算",
    )?;
    let manifest = fs::read(&manifest_path).map_err(storage)?;
    require(
        format!("{:x}", Sha256::digest(&manifest)) == manifest_digest,
        "准备缓存清单摘要不符",
    )?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Object {
        path: String,
        sha256: String,
        #[serde(default)]
        executable: bool,
    }
    let objects: Vec<Object> = serde_json::from_slice(&manifest).map_err(storage)?;
    require(
        !objects.is_empty() && objects.len() <= 8192,
        "准备缓存对象数无效",
    )?;
    private_directory(&store)?;
    let staging = tempfile::tempdir_in(store).map_err(storage)?;
    let mut remaining = 16 * 1024 * 1024 * 1024u64;
    for object in objects {
        require(
            prepared_path(&object.path) && crate::domain_packages::is_digest(&object.sha256),
            "准备缓存对象路径或摘要无效",
        )?;
        let from = cache_subdir(source, &object.path)?;
        let meta = fs::symlink_metadata(&from).map_err(storage)?;
        require(
            meta.is_file() && meta.len() <= remaining,
            "准备缓存对象类型或大小无效",
        )?;
        let to = staging.path().join(&object.path);
        fs::create_dir_all(to.parent().expect("object has a staging parent")).map_err(storage)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&to)
            .map_err(storage)?;
        let mut input = File::open(&from).map_err(storage)?.take(meta.len() + 1);
        let length = std::io::copy(&mut input, &mut output).map_err(storage)?;
        require(
            length == meta.len() && digest(&to)? == object.sha256,
            "准备缓存对象摘要不符",
        )?;
        remaining -= length;
        fs::set_permissions(
            &to,
            fs::Permissions::from_mode(if object.executable { 0o555 } else { 0o444 }),
        )
        .map_err(storage)?;
    }
    fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o755)).map_err(storage)?;
    match fs::rename(staging.path(), &published) {
        Ok(()) => prepared_in_use(published),
        Err(_) if published.is_dir() => prepared_in_use(published),
        Err(error) => Err(storage(error)),
    }
}

fn prepared_in_use(published: PathBuf) -> Result<PathBuf> {
    let marker = published.join(".last-used");
    reject_symlink(&marker)?;
    fs::write(marker, b"").map_err(storage)?;
    Ok(published)
}

/// A cache carries the time of its last use. One without a marker is never collected.
fn idle_cache(directory: &Path) -> bool {
    const RETENTION: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);
    fs::symlink_metadata(directory.join(".last-used")).is_ok_and(|metadata| {
        metadata.is_file()
            && metadata
                .modified()
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age >= RETENTION)
    })
}

fn collect_dependency_caches(execution: &Path) -> Result<()> {
    let root = cache_subdir(execution, "isolated-dependency-cache")?;
    let mut failed = None;
    for owner in entries(&root)? {
        if !owner.file_type().map_err(storage)?.is_dir() {
            continue;
        }
        for image in entries(&owner.path())? {
            if image.file_type().map_err(storage)?.is_dir() && idle_cache(&image.path()) {
                keep_first(&mut failed, remove_scratch(&image.path()));
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

fn collect_prepared_dependencies(dataset: &Path) -> Result<()> {
    let mut failed = None;
    for set in entries(&cache_subdir(dataset, "prepared-dependency-cache")?)? {
        if set.file_type().map_err(storage)?.is_dir() && idle_cache(&set.path()) {
            keep_first(&mut failed, remove_scratch(&set.path()));
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Removes a directory the Host made for a container.
///
/// Docker Desktop for Mac can leave "deny delete" on the directories it mounted something into.
/// The entry never goes away by itself, so without lifting it the directory stays for good.
pub(crate) fn remove_scratch(path: &Path) -> Result<()> {
    reject_symlink(path)?;
    let removed = fs::remove_dir_all(path);
    #[cfg(target_os = "macos")]
    let removed = match removed {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            // Entry by entry with -h: -R would follow a link the container left and lift the
            // protection of what it points to.
            let lifted = std::process::Command::new("/usr/bin/find")
                .arg(path)
                .args(["-exec", "/bin/chmod", "-h", "-N", "{}", "+"])
                .output()
                .map_err(storage)?;
            if lifted.status.success() {
                fs::remove_dir_all(path)
            } else {
                Err(e)
            }
        }
        removed => removed,
    };
    match removed {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => {
            // Docker Desktop releases the mount point inside a removed container's directory
            // late. Only that may stay until the next cleanup, not the build output beside it.
            remove_what_is_free(path);
            Err(storage(e))
        }
    }
}

fn remove_what_is_free(directory: &Path) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_what_is_free(&path);
            let _ = fs::remove_dir(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

/// The first bytes of the file that build tools put in a directory they can make again.
/// See <https://bford.info/cachedir/>.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Removes what a stopped worker compiled. One session leaves several gigabytes, under a name its
/// agent chose, and a later turn can build it again.
pub(crate) fn drop_build_output(runtime: &Path) -> Result<()> {
    fn walk(directory: &Path, depth: u8, failed: &mut Option<Error>) -> Result<()> {
        for entry in entries(directory)? {
            if !entry.file_type().map_err(storage)?.is_dir() {
                continue;
            }
            let path = entry.path();
            let tag = path.join("CACHEDIR.TAG");
            if fs::symlink_metadata(&tag).is_ok_and(|meta| meta.is_file())
                && fs::read(&tag).is_ok_and(|text| text.starts_with(CACHE_TAG))
            {
                keep_first(failed, remove_scratch(&path));
            } else if depth > 0 {
                walk(&path, depth - 1, failed)?;
            }
        }
        Ok(())
    }
    let mut failed = None;
    walk(runtime, 2, &mut failed)?;
    failed.map_or(Ok(()), Err)
}

pub fn retire_test(job: &Path) -> Result<()> {
    reject_symlink(job)?;
    remove_scratch(&job.join("work"))?;
    remove_scratch(&job.join("state"))?;
    let reporter = job.join("reporter.mjs");
    reject_symlink(&reporter)?;
    match fs::remove_file(reporter) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(storage(e)),
    }
}

pub(crate) fn checkpoint_provider(home: &Path) -> Result<()> {
    for entry in entries(home)? {
        if let Some(name) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_suffix(".sqlite-wal"))
        {
            if !entry.file_type().map_err(storage)?.is_file()
                || entry.metadata().map_err(storage)?.len() == 0
            {
                continue;
            }
            let db = home.join(format!("{name}.sqlite"));
            reject_symlink(&db)?;
            reject_symlink(&home.join(format!("{name}.sqlite-shm")))?;
            let connection =
                Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                    .map_err(storage)?;
            connection
                .busy_timeout(std::time::Duration::from_millis(100))
                .map_err(storage)?;
            checkpoint(&connection)?;
        }
    }
    Ok(())
}

pub(crate) fn retire_protocol(
    root: &Path,
    session: &str,
    operation: &str,
    relative_path: &str,
    expected: &str,
) -> Result<()> {
    require(
        uuid::Uuid::parse_str(session).is_ok() && uuid::Uuid::parse_str(operation).is_ok(),
        "无效 worker 日志身份",
    )?;
    let dir = cache_subdir(root, &format!("execution/sessions/{session}/coordinator"))?;
    let raw = dir.join(format!("{operation}.jsonl"));
    reject_symlink(&raw)?;
    if !raw.is_file() {
        return Ok(());
    }
    let files = FileArtifacts::new(root.to_owned());
    let sealed = files.checked_path(relative_path)?;
    require(
        sealed
            .parent()
            .and_then(Path::file_name)
            .and_then(|part| part.to_str())
            .is_some_and(|part| ArtifactSeal::directory_name(part) == "protocols"),
        "只清理具有协议产物的日志",
    )?;
    require(
        files.read_body(None, relative_path, expected)?.is_some() && digest(&raw)? == expected,
        "原始协议日志和已封存产物不一致",
    )?;
    fs::remove_file(raw).map_err(storage)
}

fn retire_sealed_protocols(root: &Path, connection: &Connection) -> Result<()> {
    let mut query = connection
        .prepare(
            "SELECT e.session_id,e.operation_id,a.relative_path,a.sha256
         FROM executions e JOIN artifacts a ON a.id=e.protocol_artifact
         WHERE e.kind='harness' AND e.writer_revoked=1 AND e.status='released'
           AND a.origin='external'",
        )
        .map_err(storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage)?;
    for row in rows {
        let (session, operation, path, sha256) = row.map_err(storage)?;
        if let Err(error) = retire_protocol(root, &session, &operation, &path, &sha256) {
            eprintln!(
                "DevDesk protocol compaction kept original journal: {}",
                error.message
            );
        }
    }
    Ok(())
}

pub(crate) fn maintain(data: &Path, root: &Path, connection: &Connection) -> Result<()> {
    let execution = root.join("execution");
    let sessions = cache_subdir(&execution, "sessions")?;
    let dependencies = cache_subdir(&execution, "isolated-dependency-cache")?;
    let tests = cache_subdir(&execution, "tests")?;
    if !sessions.is_dir() && !dependencies.is_dir() && !tests.is_dir() {
        return Ok(());
    }
    // A worker left behind by a previous Host may still own or later reopen
    // its mounts. An unavailable Docker daemon cannot prove the root is idle.
    if !crate::docker::DockerSandbox::new(&execution)?.dataset_containers_absent()? {
        return Ok(());
    }
    retire_sealed_protocols(root, connection)?;
    // One directory that cannot be removed now must not keep the others.
    let mut failed = None;
    keep_first(&mut failed, collect_dependency_caches(&execution));
    keep_first(&mut failed, collect_prepared_dependencies(data));
    let mut completed = connection
        .prepare(
            "SELECT json_extract(data,'$.request.operation_id') FROM governance_records
         WHERE type='platform_test_cleanup' AND json_extract(data,'$.status')='completed'",
        )
        .map_err(storage)?;
    for operation in completed
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage)?
    {
        let operation = operation.map_err(storage)?;
        require(
            uuid::Uuid::parse_str(&operation).is_ok(),
            "无效测试清理操作 ID",
        )?;
        keep_first(&mut failed, retire_test(&tests.join(operation)));
    }
    let cache = CodexCache::new(data);
    let mut query = connection.prepare(
        "SELECT s.id, json_extract(s.runtime_binding,'$.credential_ref') FROM sessions s
         WHERE NOT EXISTS (SELECT 1 FROM executions e WHERE e.session_id=s.id AND NOT e.writer_revoked)",
    ).map_err(storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(storage)?;
    for row in rows {
        let (session, credential) = row.map_err(storage)?;
        require(uuid::Uuid::parse_str(&session).is_ok(), "无效会话目录 ID")?;
        keep_first(
            &mut failed,
            retire_session(&cache, &sessions.join(session), credential),
        );
    }
    failed.map_or(Ok(()), Err)
}

fn keep_first(failed: &mut Option<Error>, result: Result<()>) {
    if let Err(error) = result {
        eprintln!("运行目录清理未完成：{}", error.message);
        failed.get_or_insert(error);
    }
}

fn retire_session(cache: &CodexCache, base: &Path, credential: Option<String>) -> Result<()> {
    let mut failed = None;
    for entry in entries(&cache_subdir(base, "coordinator")?)? {
        let name = entry.file_name();
        if entry.file_type().map_err(storage)?.is_dir()
            && name
                .to_str()
                .and_then(|name| name.strip_prefix("view-"))
                .is_some_and(|operation| uuid::Uuid::parse_str(operation).is_ok())
        {
            keep_first(&mut failed, remove_scratch(&entry.path()));
        }
    }
    keep_first(
        &mut failed,
        remove_scratch(&cache_subdir(base, "state/runtime/tmp")?),
    );
    keep_first(
        &mut failed,
        drop_build_output(&cache_subdir(base, "state/runtime")?),
    );
    let home = cache_subdir(base, "state/codex")?;
    checkpoint_provider(&home)?;
    if let Some(account) = credential.filter(|s| s.starts_with("codex:")) {
        cache.retire(&home, &account)?;
    }
    failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &Path, body: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    #[test]
    fn prepared_cache_accepts_only_approved_objects_and_preserves_legacy_assets() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let source = root.join("source");
        let dataset = root.join("dataset");
        std::fs::create_dir_all(&dataset).unwrap();
        file(&source.join("verified/-s/tool-1.0+build"), b"approved");
        file(&source.join("extra"), b"unlisted");
        let config = json!([{
            "path":"verified/-s/tool-1.0+build",
            "sha256":format!("{:x}", Sha256::digest(b"approved")),
            "executable":true,
        }]);
        let manifest = serde_json::to_vec(&config).unwrap();
        let approved = format!("{:x}", Sha256::digest(&manifest));
        file(&source.join("manifest.json"), &manifest);
        file(&source.join("verified/-s/tool-1.0+build"), b"tampered");
        assert!(prepared_dependencies(&source, &dataset, &approved).is_err());
        file(&source.join("verified/-s/tool-1.0+build"), b"approved");
        let published = prepared_dependencies(&source, &dataset, &approved).unwrap();
        let object = published.join("verified/-s/tool-1.0+build");
        assert_eq!(fs::read(&object).unwrap(), b"approved");
        assert_eq!(
            fs::metadata(&object).unwrap().permissions().mode() & 0o777,
            0o555
        );
        assert!(!published.join("extra").exists());
        assert_eq!(
            prepared_dependencies(&source, &dataset, &approved).unwrap(),
            published
        );

        for outside in ["../tool", "/tool", "verified//tool", "verified/..", ""] {
            assert!(!prepared_path(outside), "{outside}");
        }
        // A set in use carries a marker. An idle one goes, whatever its files allow.
        let used = published.join(".last-used");
        assert!(used.is_file());
        collect_prepared_dependencies(&dataset).unwrap();
        assert!(object.exists());
        let superseded = published.with_file_name("0".repeat(64));
        file(&superseded.join("cargo/crate"), b"old");
        let long_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 24 * 60 * 60);
        file(&superseded.join(".last-used"), b"");
        File::open(superseded.join(".last-used"))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(long_ago))
            .unwrap();
        collect_prepared_dependencies(&dataset).unwrap();
        assert!(!superseded.exists());
        assert!(object.exists());

        let legacy = dataset.join("shared-cache/runtime/legacy");
        file(&legacy, b"keep");
        let execution = dataset.join("execution");
        let idle = execution.join("isolated-dependency-cache/owner/image");
        let marker = idle.join(".last-used");
        file(&marker, b"");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 24 * 60 * 60);
        File::open(&marker)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
        collect_dependency_caches(&execution).unwrap();
        assert!(!idle.exists());
        assert!(legacy.exists());
        assert!(object.exists());
    }

    #[test]
    fn one_directory_still_held_does_not_keep_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("state");
        let held = scratch.join("runtime/prepared");
        file(&held.join("mount"), b"");
        for name in 0..20 {
            file(
                &scratch.join(format!("runtime/cargo-{name}/output")),
                b"large",
            );
        }
        let mode = |mode| fs::set_permissions(&held, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o500);
        assert!(remove_scratch(&scratch).is_err());
        let left: Vec<_> = entries(&scratch.join("runtime"))
            .unwrap()
            .iter()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, ["prepared"]);
        mode(0o700);
        remove_scratch(&scratch).unwrap();
        assert!(!scratch.exists());
    }

    #[test]
    fn what_a_stopped_worker_compiled_goes_and_its_own_files_stay() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("state/runtime");
        let tag = [CACHE_TAG, b"\n# created by cargo"].concat();
        for build in ["cargo-target", "signed-workbook/target"] {
            file(&runtime.join(build).join("CACHEDIR.TAG"), &tag);
            file(&runtime.join(build).join("debug/output"), b"large");
        }
        let elsewhere = dir.path().join("elsewhere");
        file(&elsewhere.join("CACHEDIR.TAG"), &tag);
        std::os::unix::fs::symlink(&elsewhere, runtime.join("linked")).unwrap();
        let kept = [
            runtime.join("signed-workbook/result.json"),
            runtime.join("named/CACHEDIR.TAG"),
            elsewhere.join("CACHEDIR.TAG"),
        ];
        file(&kept[0], b"evidence");
        file(&kept[1], b"not the signature");

        drop_build_output(&runtime).unwrap();
        drop_build_output(&runtime).unwrap();

        assert!(!runtime.join("cargo-target").exists());
        assert!(!runtime.join("signed-workbook/target").exists());
        for path in kept {
            assert!(path.is_file(), "{}", path.display());
        }
        drop_build_output(&dir.path().join("never made")).unwrap();
    }

    #[test]
    fn protocol_compaction_keeps_unsealed_or_different_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let session = id();
        let operation = id();
        let raw = dir.path().join(format!(
            "execution/sessions/{session}/coordinator/{operation}.jsonl"
        ));
        let relative = "artifacts/global/feature/protocol/id.md";
        let sealed = dir.path().join(relative);
        file(&raw, b"worker journal");
        let hash = format!("{:x}", Sha256::digest(b"worker journal"));

        assert!(retire_protocol(dir.path(), &session, &operation, relative, &hash).is_err());
        assert!(raw.is_file());
        file(&sealed, b"wrong file");
        assert!(retire_protocol(dir.path(), &session, &operation, relative, &hash).is_err());
        assert!(raw.is_file());

        file(&sealed, b"worker journal");
        retire_protocol(dir.path(), &session, &operation, relative, &hash).unwrap();
        retire_protocol(dir.path(), &session, &operation, relative, &hash).unwrap();
        assert!(!raw.exists());
        assert_eq!(fs::read(sealed).unwrap(), b"worker journal");
    }

    #[test]
    fn wal_checkpoint_preserves_committed_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t (name TEXT); INSERT INTO t VALUES ('kept');",
        )
        .unwrap();
        let wal = dir.path().join("state.sqlite-wal");
        assert!(wal.metadata().unwrap().len() > 0);
        checkpoint(&db).unwrap();
        assert_eq!(wal.metadata().unwrap().len(), 0);
        let row: String = db
            .query_row("SELECT name FROM t", [], |row| row.get(0))
            .unwrap();
        assert_eq!(row, "kept");
    }

    #[test]
    fn test_cleanup_preserves_operation_and_result() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "job.json",
            "result.json",
            "reporter.mjs",
            "work/source",
            "state/runtime/tmp/build",
        ] {
            file(&dir.path().join(name), b"data");
        }
        retire_test(dir.path()).unwrap();
        retire_test(dir.path()).unwrap();
        assert!(dir.path().join("job.json").is_file());
        assert!(dir.path().join("result.json").is_file());
        assert!(!dir.path().join("reporter.mjs").exists());
        assert!(!dir.path().join("work").exists());
        assert!(!dir.path().join("state").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_directory_docker_desktop_left_protected_is_removed() {
        let protect = |path: &Path| {
            let done = std::process::Command::new("/bin/chmod")
                .args(["+a", "everyone deny delete"])
                .arg(path)
                .status()
                .unwrap();
            assert!(done.success());
        };
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("state");
        let mounted = scratch.join("runtime/cache");
        fs::create_dir_all(&mounted).unwrap();
        protect(&mounted);
        // A container can leave a link to anywhere. What it points to stays as it was.
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        protect(&outside);
        std::os::unix::fs::symlink(&outside, mounted.join("link")).unwrap();

        remove_scratch(&scratch).unwrap();
        assert!(!scratch.exists());
        assert!(
            fs::remove_dir(&outside).is_err(),
            "the protection of a directory outside was lifted"
        );
        let lifted = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(&outside)
            .status()
            .unwrap();
        assert!(lifted.success());
    }
}
