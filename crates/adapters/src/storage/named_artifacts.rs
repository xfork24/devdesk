//! Publish a preallocated local file without replacing an existing identity.
use crate::*;
use std::io::{Read, Write};

fn destination(root: &Path, seal: &ArtifactSeal) -> Result<PathBuf> {
    require(
        seal.bytes <= 64 * 1024 * 1024
            && seal.artifact.sha256.len() == 64
            && seal.artifact.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "原 Artifact 内容身份无效",
    )?;
    let path = Path::new(&seal.artifact.relative_path);
    let parts = path
        .components()
        .map(|part| match part {
            std::path::Component::Normal(value) => value
                .to_str()
                .ok_or_else(|| err("invalid_params", "Artifact 路径编码无效")),
            _ => Err(err("invalid_params", "Artifact 路径越界")),
        })
        .collect::<Result<Vec<_>>>()?;
    require(
        parts.len() == 5
            && parts[0] == "artifacts"
            && parts.iter().all(|part| {
                !part.is_empty()
                    && part.len() <= 300
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            }),
        "Artifact 路径不属于封存目录",
    )?;
    let owner = material_owner(seal.artifact.project_id.as_deref())?;
    let expected = if parts[3] == "materials" && parts[4].ends_with(".bin") {
        ArtifactSeal::binary(
            seal.artifact.id.clone(),
            &owner,
            &seal.artifact.media_type,
            &[],
            seal.artifact.origin,
        )?
    } else {
        ArtifactSeal::prepare(
            seal.artifact.id.clone(),
            &owner,
            parts[3],
            "",
            seal.artifact.origin,
        )?
    };
    require(
        expected.artifact.relative_path
            == format!(
                "{}/{}/{}/{}/{}",
                parts[0],
                parts[1],
                parts[2],
                ArtifactSeal::directory_name(parts[3]),
                parts[4]
            )
            && expected.artifact.media_type == seal.artifact.media_type,
        "Artifact 路径与原身份、归属或格式不一致",
    )?;
    let root = root.canonicalize().map_err(storage)?;
    let mut current = root;
    for part in parts {
        current.push(part);
        reject_symlink(&current)?;
    }
    Ok(current)
}
pub(super) fn inspect(root: &Path, seal: &ArtifactSeal) -> Result<Option<Artifact>> {
    let path = destination(root, seal)?;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let Some(body) = FileArtifacts::new(root.to_path_buf()).read_body(
                Some(&seal.artifact.id),
                &seal.artifact.relative_path,
                &seal.artifact.sha256,
            )?
            else {
                return Ok(None);
            };
            require(body.len() as u64 == seal.bytes, "归档产物长度与原身份不符")?;
            return Ok(Some(seal.artifact.clone()));
        }
        Err(error) => return Err(storage(error)),
    };
    let metadata = file.metadata().map_err(storage)?;
    require(
        metadata.is_file() && metadata.len() == seal.bytes,
        "原 Artifact 文件长度或类型不符",
    )?;
    let mut hash = Sha256::new();
    let size = std::io::copy(&mut file.take(seal.bytes + 1), &mut hash).map_err(storage)?;
    require(
        size == seal.bytes && format!("{:x}", hash.finalize()) == seal.artifact.sha256,
        "原 Artifact 文件哈希不符",
    )?;
    Ok(Some(seal.artifact.clone()))
}
pub(super) fn seal(root: &Path, seal: &ArtifactSeal, body: &str) -> Result<Artifact> {
    seal.validate_body(body)?;
    publish(root, seal, body.as_bytes())
}

pub(super) fn publish(root: &Path, seal: &ArtifactSeal, body: &[u8]) -> Result<Artifact> {
    require(
        body.len() as u64 == seal.bytes
            && devdesk_domain::MaterialRef::digest(body) == seal.artifact.sha256,
        "文件内容和原身份不一致",
    )?;
    publish_reader(root, seal, &mut std::io::Cursor::new(body))
}

pub(super) fn publish_reader(
    root: &Path,
    seal: &ArtifactSeal,
    reader: &mut dyn Read,
) -> Result<Artifact> {
    if let Some(existing) = inspect(root, seal)? {
        return Ok(existing);
    }
    let destination = destination(root, seal)?;
    let relative = Path::new(&seal.artifact.relative_path);
    let parts = relative
        .components()
        .skip(1)
        .take(3)
        .map(|p| {
            p.as_os_str()
                .to_str()
                .ok_or_else(|| err("invalid_params", "Artifact 目录编码无效"))
        })
        .collect::<Result<Vec<_>>>()?;
    artifact_directory(root, &parts)?;
    let temporary = destination.with_extension(format!("{}.pending", id()));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(storage)?;
        // Nothing is linked until both the stream and its expected
        // digest have been checked. A changed source never poisons a pin.
        let mut hash = Sha256::new();
        let mut block = vec![0; 64 * 1024];
        let mut size = 0u64;
        loop {
            let n = reader.read(&mut block).map_err(storage)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            require(size <= seal.bytes, "封存材料过长")?;
            hash.update(&block[..n]);
            file.write_all(&block[..n]).map_err(storage)?;
        }
        require(
            size == seal.bytes && format!("{:x}", hash.finalize()) == seal.artifact.sha256,
            "材料内容已变化",
        )?;
        file.sync_all().map_err(storage)?;
        drop(file);
        match fs::hard_link(&temporary, &destination) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage(error)),
        }
        File::open(
            destination
                .parent()
                .ok_or_else(|| err("storage", "Artifact 缺少目录"))?,
        )
        .and_then(|dir| dir.sync_all())
        .map_err(storage)?;
        inspect(root, seal)?.ok_or_else(|| err("storage", "原身份封存后文件缺失"))
    })();
    let _ = fs::remove_file(&temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_artifacts_use_current_directories_and_old_seals_remain_recoverable() {
        let root = tempfile::tempdir().unwrap();
        for (old, new, extension) in [
            ("protocol", "protocols", "md"),
            ("conversation", "conversations", "md"),
            ("workflow-outputs", "deliveries", "json"),
        ] {
            let current = ArtifactSeal::prepare(
                id(),
                &MaterialOwner::Global,
                new,
                "new body",
                Origin::External,
            )
            .unwrap();
            let expected = format!(
                "artifacts/global/root/{new}/{}.{extension}",
                current.artifact.id
            );
            assert_eq!(
                seal(root.path(), &current, "new body")
                    .unwrap()
                    .relative_path,
                expected
            );

            let mut legacy = ArtifactSeal::prepare(
                id(),
                &MaterialOwner::Global,
                new,
                "old body",
                Origin::External,
            )
            .unwrap();
            legacy.artifact.relative_path = format!(
                "artifacts/global/root/{old}/{}.{extension}",
                legacy.artifact.id
            );
            let recovered = seal(root.path(), &legacy, "old body").unwrap();
            assert_eq!(recovered.relative_path, legacy.artifact.relative_path);
            assert_eq!(
                inspect(root.path(), &legacy).unwrap().unwrap().sha256,
                recovered.sha256
            );
            assert_eq!(
                FileArtifacts::new(root.path().to_path_buf())
                    .read(&recovered)
                    .unwrap(),
                b"old body"
            );
        }
    }
}
