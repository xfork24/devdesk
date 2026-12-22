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

// Version labels alone do not identify locally patched SDKs. Include the
// package compiler, trial process, schemas and bootstrap in the same receipt.
fn runner_digest(sdk: &Path) -> Result<String> {
    fn collect(dir: &Path, prefix: &str, files: &mut Vec<(String, String)>) -> Result<()> {
        for entry in fs::read_dir(dir).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| storage("SDK 文件名无效"))?;
            let key = format!("{prefix}/{name}");
            let kind = entry.file_type().map_err(storage)?;
            if kind.is_dir() {
                if !matches!(
                    name.as_str(),
                    "__pycache__" | "node_modules" | ".pytest_cache" | ".ruff_cache"
                ) {
                    collect(&entry.path(), &key, files)?;
                }
            } else if kind.is_file() {
                files.push((
                    key,
                    MaterialRef::digest(&fs::read(entry.path()).map_err(storage)?),
                ));
            } else {
                return Err(storage("SDK 文件必须是普通文件"));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    for name in ["lib", "cli", "worker"] {
        collect(&sdk.join(name), name, &mut files)?;
    }
    let schemas = sdk
        .ancestors()
        .take(3)
        .map(|base| base.join("schemas"))
        .find(|p| p.is_dir())
        .ok_or_else(|| storage("SDK 缺少 schemas"))?;
    collect(&schemas, "schemas", &mut files)?;
    if let Some(web) = std::env::var_os("DEVDESK_TRIAL_WEB_ROOT") {
        let web = Path::new(&web);
        let browser = std::env::var_os("DEVDESK_TRIAL_BROWSER_BIN")
            .ok_or_else(|| storage("工作台试装需要指定浏览器"))?;
        if !web.is_absolute() || !Path::new(&browser).is_absolute() {
            return Err(storage("工作台试装需要绝对路径"));
        }
        for key in [
            "src/kit/ServiceViews.tsx",
            "src/kit/ServiceWorkbench.tsx",
            "src/kit/ServiceRequests.tsx",
            "src/kit/service-view-data.ts",
            "package.json",
            "package-lock.json",
        ] {
            files.push((format!("web/{key}"), file_digest(&web.join(key))?));
        }
        files.push(("web/browser".into(), file_digest(Path::new(&browser))?));
    }
    if let Some(scale) = std::env::var_os("DEVDESK_TRIAL_OCR_SCALE_PERCENT") {
        files.push(("ocr/scale".into(), scale.to_string_lossy().into_owned()));
    }
    files.sort();
    Ok(configuration_hash(&files))
}

/// Only configuration from the trusted operator is forwarded, never package paths.
pub(in crate::domains) fn browser_env() -> impl Iterator<Item = (&'static str, std::ffi::OsString)>
{
    [
        "DEVDESK_TRIAL_WEB_ROOT",
        "DEVDESK_TRIAL_BROWSER_BIN",
        "DEVDESK_TRIAL_OCR_SCALE_PERCENT",
    ]
    .into_iter()
    .filter_map(|k| std::env::var_os(k).map(|v| (k, v)))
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
        for name in ["cli", "worker", "schemas"] {
            fs::create_dir(tmp.path().join(name)).unwrap();
        }
        let dir = tmp.path().join("lib/materials");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("domain_trial.py"), b"a").unwrap();
        let before = runner_digest(tmp.path()).unwrap();
        fs::write(dir.join("domain_trial.py"), b"b").unwrap();
        assert_ne!(runner_digest(tmp.path()).unwrap(), before);
        for name in [
            "lib/package.mjs",
            "cli/domain.mjs",
            "schemas/package.json",
            "worker/bootstrap.mjs",
        ] {
            let before = runner_digest(tmp.path()).unwrap();
            fs::write(tmp.path().join(name), b"changed").unwrap();
            assert_ne!(runner_digest(tmp.path()).unwrap(), before);
        }
    }
}
