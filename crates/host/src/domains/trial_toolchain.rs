//! What an isolated trial ran on: the SDK, its trial runner and the Host binary
//! the runner starts. An acceptance receipt is bound to this identity; a
//! different SDK, runner or Host means the receipt no longer speaks for the
//! current platform and the delegating side runs the trial itself.
use crate::material_processor::sdk_root;
use devdesk_domain::{MaterialRef, Result, configuration_hash, err};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The trial runner and the modules it imports.
const RUNNER_DIR: &str = "lib/materials";

type HostDigest = (PathBuf, u64, Option<SystemTime>, String);

/// The Host binary is large, so it is hashed again only when the file changes.
static HOST_DIGEST: Mutex<Option<HostDigest>> = Mutex::new(None);

fn storage(error: impl std::fmt::Display) -> devdesk_domain::Error {
    err("storage", error.to_string())
}

fn file_digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(storage)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(storage)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn host_digest() -> Result<String> {
    let path = std::env::current_exe().map_err(storage)?;
    let meta = fs::metadata(&path).map_err(storage)?;
    let (len, modified) = (meta.len(), meta.modified().ok());
    let mut cache = HOST_DIGEST
        .lock()
        .map_err(|_| err("storage", "Host 摘要缓存不可用"))?;
    if let Some((p, l, m, digest)) = cache.as_ref()
        && *p == path
        && *l == len
        && *m == modified
    {
        return Ok(digest.clone());
    }
    let digest = file_digest(&path)?;
    *cache = Some((path, len, modified, digest.clone()));
    Ok(digest)
}

fn runner_digest(sdk: &Path) -> Result<String> {
    let mut files = Vec::new();
    for entry in fs::read_dir(sdk.join(RUNNER_DIR)).map_err(storage)? {
        let path = entry.map_err(storage)?.path();
        if path.is_file() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| err("storage", "试装器文件名无效"))?
                .to_owned();
            files.push((
                name,
                MaterialRef::digest(&fs::read(&path).map_err(storage)?),
            ));
        }
    }
    files.sort();
    Ok(configuration_hash(&files))
}

/// The identity of the platform an isolated trial runs on right now.
pub(in crate::domains) fn current() -> Result<Value> {
    let sdk = sdk_root()?;
    let release: Value =
        serde_json::from_slice(&fs::read(sdk.join("package.json")).map_err(storage)?)
            .map_err(storage)?;
    let catalog = MaterialRef::digest(&fs::read(sdk.join("catalog.json")).map_err(storage)?);
    Ok(json!({
        "sdk_version": release["version"],
        "catalog_sha256": catalog,
        "runner_sha256": runner_digest(&sdk)?,
        "host_sha256": host_digest()?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_is_stable_and_names_every_part() {
        let first = current().unwrap();
        for key in [
            "sdk_version",
            "catalog_sha256",
            "runner_sha256",
            "host_sha256",
        ] {
            assert!(!first[key].is_null(), "{key}");
        }
        assert_eq!(current().unwrap(), first);
    }

    #[test]
    fn a_changed_runner_file_changes_the_runner_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(RUNNER_DIR);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("domain_trial.py"), b"a").unwrap();
        let before = runner_digest(tmp.path()).unwrap();
        fs::write(dir.join("domain_trial.py"), b"b").unwrap();
        assert_ne!(runner_digest(tmp.path()).unwrap(), before);
    }
}
