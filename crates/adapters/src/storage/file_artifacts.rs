use super::*;
use devdesk_core::ports::MaterialReader;

pub(super) static ARTIFACT_DIRECTORIES: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// The write-side runtime state is checked before retiring project-wide files.
pub fn project_storage_idle(conn: &Connection) -> Result<bool> {
    let active: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.executions WHERE NOT writer_revoked)
           OR EXISTS(SELECT 1 FROM main.turns WHERE status NOT IN ('completed','failed','cancelled'))
           OR EXISTS(SELECT 1 FROM main.extension_operations WHERE blocking=1)
           OR EXISTS(SELECT 1 FROM main.governance_records WHERE type='workflow_instance'
              AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','failed','cancelled'))",
        [],
        |row| row.get(0),
    ).map_err(storage)?;
    Ok(!active && !scheduling_read::pending(conn)?)
}

pub(super) fn artifact_directory(root: &Path, parts: &[&str]) -> Result<PathBuf> {
    let root = root.canonicalize().map_err(storage)?;
    let mut current = root.clone();
    for part in std::iter::once(&"artifacts").chain(parts.iter()) {
        current.push(part);
        reject_symlink(&current)?;
        fs::create_dir_all(&current).map_err(storage)?;
        require(
            current.canonicalize().map_err(storage)?.starts_with(&root),
            "Artifact 目录越界",
        )?;
    }
    Ok(current)
}
pub struct FileArtifacts {
    pub(super) root: PathBuf,
}
impl FileArtifacts {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    pub(super) fn checked_path(&self, relative_path: &str) -> Result<PathBuf> {
        let root = self.root.canonicalize().map_err(storage)?;
        reject_symlink(&root.join("artifacts"))?;
        let base = root.join("artifacts");
        let relative = Path::new(relative_path);
        require(
            relative
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_))),
            "Artifact 相对路径越界",
        )?;
        let mut current = root.clone();
        for part in relative.components() {
            current.push(part);
            reject_symlink(&current)?;
        }
        require(
            current != base && current.starts_with(&base),
            "Artifact 越界",
        )?;
        Ok(current)
    }

    pub(super) fn read_body(
        &self,
        id: Option<&str>,
        path: &str,
        sha256: &str,
    ) -> Result<Option<Vec<u8>>> {
        self.read_body_with(path, sha256, || {
            let load = || payload_store::archived_artifact(&self.root, id, path, sha256);
            if let Some(feature) = feature_cache::requested_artifact_feature(&self.root, id) {
                return feature_cache::cached_body(&self.root, &feature, sha256, usize::MAX, load);
            }
            load()
        })
    }

    // The caller already selected this artifact through the same archive
    // reader that provides the archive's object index.
    pub(super) fn read_bound(
        &self,
        conn: &Connection,
        artifact: &Artifact,
    ) -> Result<Option<Vec<u8>>> {
        self.read_body_with(&artifact.relative_path, &artifact.sha256, || {
            payload_store::read_artifact_bytes(conn, &self.root, &artifact.sha256)
        })
    }

    fn read_body_with(
        &self,
        path: &str,
        sha256: &str,
        archive: impl FnOnce() -> Result<Option<Vec<u8>>>,
    ) -> Result<Option<Vec<u8>>> {
        let bytes = match fs::read(self.checked_path(path)?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return archive();
            }
            Err(error) => return Err(storage(error)),
        };
        require(
            format!("{:x}", Sha256::digest(&bytes)) == sha256,
            "Artifact 哈希不匹配",
        )?;
        Ok(Some(bytes))
    }
    pub(super) fn read_checked(&self, artifact: &Artifact) -> Result<Vec<u8>> {
        self.read_body(
            Some(&artifact.id),
            &artifact.relative_path,
            &artifact.sha256,
        )?
        .ok_or_else(|| err("storage", "封存产物及其归档正文均缺失"))
    }
}
impl ArtifactStore for FileArtifacts {
    fn host_image(&self) -> Option<(&'static str, u64)> {
        use std::{io::Read, sync::OnceLock};
        static IMAGE: OnceLock<Option<(String, u64)>> = OnceLock::new();
        IMAGE
            .get_or_init(|| {
                // Use the live image on Linux. Elsewhere the publisher installs
                // immutable, separately named images and never replaces one in use.
                let path = if cfg!(target_os = "linux") {
                    PathBuf::from("/proc/self/exe")
                } else {
                    std::env::current_exe().ok()?
                };
                let mut file = fs::File::open(path).ok()?;
                let mut sha = Sha256::new();
                let mut block = vec![0; 64 * 1024];
                loop {
                    let len = file.read(&mut block).ok()?;
                    if len == 0 {
                        break;
                    }
                    sha.update(&block[..len]);
                }
                Some((
                    format!("{:x}", sha.finalize()),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()?
                        .as_millis()
                        .try_into()
                        .ok()?,
                ))
            })
            .as_ref()
            .map(|(digest, at)| (digest.as_str(), *at))
    }

    fn verify_signature(&self, key: &str, message: &[u8], signature: &str) -> Result<()> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        fn decode<const N: usize>(text: &str) -> Result<[u8; N]> {
            STANDARD
                .decode(text)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| err("invalid_signature", "签名或公钥编码错误"))
        }
        require(
            crate::domain_packages::signature::ed25519_verify(
                &decode(key)?,
                message,
                &decode(signature)?,
            ),
            "签名与授权公钥或原件不一致",
        )
    }
    fn material_type(&self, name: &str, bytes: &[u8]) -> Result<String> {
        identify_material(name, bytes).map(str::to_owned)
    }
    fn verify_upload(
        &self,
        pin: &devdesk_domain::MaterialRef,
        source: &mut dyn MaterialReader,
    ) -> Result<Vec<String>> {
        source.rewind().map_err(storage)?;
        require(pin.size <= 64 << 20, "单个文件最多 64 MiB")?;
        let mut left = pin.size as usize;
        let mut block = vec![0; left.min(1 << 20)];
        let mut hash = Sha256::new();
        let mut blocks = Vec::new();
        while left > 0 {
            let len = block.len().min(left);
            source.read_exact(&mut block[..len]).map_err(storage)?;
            hash.update(&block[..len]);
            if pin.size > 1 << 20 {
                blocks.push(devdesk_domain::MaterialRef::digest(&block[..len]));
            }
            left -= len;
        }
        require(
            source.read(&mut [0]).map_err(storage)? == 0
                && format!("{:x}", hash.finalize()) == pin.sha256,
            "封存材料的大小或摘要不匹配",
        )?;
        Ok(blocks)
    }
    fn upload_type(&self, name: &str, source: &mut dyn MaterialReader) -> Result<String> {
        source.rewind().map_err(storage)?;
        identify_reader(name, source).map(str::to_owned)
    }
    fn seal_upload(
        &self,
        seal: &ArtifactSeal,
        source: &mut dyn MaterialReader,
    ) -> Result<Artifact> {
        source.rewind().map_err(storage)?;
        let _directory_guard = ARTIFACT_DIRECTORIES.read().map_err(storage)?;
        named_artifacts::publish_reader(&self.root, seal, source)
    }
    fn seal_binary(&self, seal: &ArtifactSeal, bytes: &[u8]) -> Result<Artifact> {
        let _directory_guard = ARTIFACT_DIRECTORIES.read().map_err(storage)?;
        named_artifacts::publish(&self.root, seal, bytes)
    }
    fn seal_prepared(&self, seal: &ArtifactSeal, body: &str) -> Result<Artifact> {
        let _directory_guard = ARTIFACT_DIRECTORIES.read().map_err(storage)?;
        named_artifacts::seal(&self.root, seal, body)
    }
    fn inspect_prepared(&self, seal: &ArtifactSeal) -> Result<Option<Artifact>> {
        named_artifacts::inspect(&self.root, seal)
    }
    fn seal(
        &self,
        project: &str,
        _unused: Option<&str>,
        category: &str,
        body: &str,
    ) -> Result<Artifact> {
        self.seal_scoped(
            &MaterialOwner::Project { id: project.into() },
            category,
            body,
        )
    }
    fn seal_scoped(&self, owner: &MaterialOwner, category: &str, body: &str) -> Result<Artifact> {
        let _directory_guard = ARTIFACT_DIRECTORIES.read().map_err(storage)?;
        let category = ArtifactSeal::directory_name(category);
        let (project_id, folder) = match owner {
            MaterialOwner::Global => (None, "global".to_owned()),
            MaterialOwner::Project { id } => (Some(id.clone()), format!("project-{id}")),
        };
        let partition = "root";
        for part in [folder.as_str(), partition, category] {
            require(
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "非法 Artifact 归属路径",
            )?;
        }
        let aid = id();
        let extension = if ["snapshots", "deliveries", "proposals"].contains(&category) {
            "json"
        } else {
            "md"
        };
        let path = format!("artifacts/{folder}/{partition}/{category}/{aid}.{extension}");
        let dest = self.root.join(&path);
        artifact_directory(&self.root, &[folder.as_str(), partition, category])?;
        let temporary = dest.with_extension("pending");
        {
            use std::io::Write;
            let mut f = File::create(&temporary).map_err(storage)?;
            f.write_all(body.as_bytes()).map_err(storage)?;
            f.sync_all().map_err(storage)?;
        }
        fs::rename(temporary, &dest).map_err(storage)?;
        let sha256 = format!("{:x}", Sha256::digest(body.as_bytes()));
        Ok(Artifact {
            id: aid,
            project_id,
            relative_path: path,
            sha256,
            media_type: if extension == "json" {
                "application/json"
            } else {
                "text/markdown; charset=utf-8"
            }
            .into(),
            origin: Origin::Human,
        })
    }
    fn read(&self, artifact: &Artifact) -> Result<Vec<u8>> {
        // Standard artifact readers have no grant witness. They cannot read
        // material content even if a user knows the internal artifact id.
        require(
            !artifact.relative_path.ends_with(".bin"),
            "文件材料请通过材料引用读取",
        )?;
        self.read_checked(artifact)
    }
    fn read_binary(&self, artifact: &Artifact) -> Result<Vec<u8>> {
        require(artifact.relative_path.ends_with(".bin"), "不是文件材料")?;
        self.read_checked(artifact)
    }
    fn read_binary_blocks(
        &self,
        artifact: &Artifact,
        size: u64,
        offset: u64,
        length: usize,
    ) -> Result<Option<Vec<u8>>> {
        use std::io::{Read, Seek, SeekFrom};

        require(
            artifact.relative_path.ends_with(".bin")
                && length <= 2 << 20
                && offset
                    .checked_add(length as u64)
                    .is_some_and(|end| end <= size),
            "文件材料范围无效",
        )?;
        let mut file = match fs::File::open(self.checked_path(&artifact.relative_path)?) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage(e)),
        };
        let meta = file.metadata().map_err(storage)?;
        require(meta.is_file() && meta.len() == size, "材料原件长度不符")?;
        file.seek(SeekFrom::Start(offset)).map_err(storage)?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes).map_err(storage)?;
        Ok(Some(bytes))
    }
    fn retire_protocol_copy(
        &self,
        execution: &RuntimeExecution,
        artifact: &Artifact,
    ) -> Result<()> {
        require(
            artifact.origin == Origin::External,
            "只清理已封存的外部 worker 日志",
        )?;
        storage_maintenance::retire_protocol(
            &self.root,
            &execution.session_id,
            &execution.operation_id,
            &artifact.relative_path,
            &artifact.sha256,
        )
    }
}

/// Recognize the container here and refuse a damaged picture. Parsing, expression evaluation and previews
/// belong to a separate processor. Never execute embedded content.
pub fn identify_material(name: &str, bytes: &[u8]) -> Result<&'static str> {
    identify_reader(name, &mut std::io::Cursor::new(bytes))
}

fn identify_reader(name: &str, source: &mut dyn MaterialReader) -> Result<&'static str> {
    use std::io::Read;
    let mut bytes = Vec::with_capacity(8);
    (&mut *source)
        .take(8)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    source.rewind().map_err(storage)?;
    let suffix = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let invalid = || err("invalid_material", "文件格式与扩展名不符、已损坏或暂不支持");
    match suffix.as_str() {
        "png" if image_integrity::png(source).map_err(storage)? => Ok("image/png"),
        "jpg" | "jpeg" if image_integrity::jpeg(source).map_err(storage)? => Ok("image/jpeg"),
        "pdf" if bytes.starts_with(b"%PDF-") => Ok("application/pdf"),
        "xlsx" | "docx" | "zip" if bytes.starts_with(b"PK") => {
            let mut archive = zip::ZipArchive::new(&mut *source).map_err(|_| invalid())?;
            let mut total = 0u64;
            for index in 0..archive.len() {
                let item = archive.by_index_raw(index).map_err(|_| invalid())?;
                total = total.saturating_add(item.size());
                require(
                    total <= 512 * 1024 * 1024 && item.enclosed_name().is_some(),
                    "压缩内容超限或路径无效",
                )?;
            }
            let has = |name| archive.index_for_name(name).is_some();
            if suffix == "zip" {
                return Ok("application/zip");
            }
            if !has("[Content_Types].xml") {
                return Err(invalid());
            }
            match suffix.as_str() {
                "xlsx" if has("xl/workbook.xml") => {
                    Ok("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
                }
                "docx" if has("word/document.xml") => {
                    Ok("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
                }
                _ => Err(invalid()),
            }
        }
        "txt" | "md" | "markdown" | "csv" | "json" if valid_text(source)? => {
            Ok(match suffix.as_str() {
                "csv" => "text/csv",
                "md" | "markdown" => "text/markdown",
                "json" => "application/json",
                _ => "text/plain",
            })
        }
        // Recognized extensions must still match their container. Unrecognized
        // attachments are inert bytes, never served with a caller-supplied MIME.
        "png" | "jpg" | "jpeg" | "pdf" | "xlsx" | "docx" | "zip" | "txt" | "md" | "markdown"
        | "csv" | "json" => Err(invalid()),
        _ => Ok("application/octet-stream"),
    }
}

// Keep up to three bytes of a character split across two reads.
fn valid_text(source: &mut dyn MaterialReader) -> Result<bool> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry = 0;
    loop {
        let n = source.read(&mut buf[carry..]).map_err(storage)?;
        if n == 0 {
            return Ok(carry == 0);
        }
        let length = carry + n;
        if buf[..length].contains(&0) {
            return Ok(false);
        }
        carry = match std::str::from_utf8(&buf[..length]) {
            Ok(_) => 0,
            Err(e) if e.error_len().is_none() => {
                buf.copy_within(e.valid_up_to()..length, 0);
                length - e.valid_up_to()
            }
            Err(_) => return Ok(false),
        }
    }
}

#[cfg(test)]
mod material_tests {
    use super::*;

    #[test]
    fn streaming_text_checks_characters_split_at_the_buffer_boundary() {
        let mut bytes = vec![b'a'; 64 * 1024 - 1];
        bytes.extend("边界".as_bytes());
        assert_eq!(identify_material("data.csv", &bytes).unwrap(), "text/csv");
        bytes.pop();
        assert!(identify_material("data.csv", &bytes).is_err());
        bytes.push(0);
        assert!(identify_material("data.csv", &bytes).is_err());
    }
}
