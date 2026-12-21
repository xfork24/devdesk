//! The domain SDK the Host itself uses, offered read-only to Agent containers so
//! an implementer runs exactly the checks the candidate check will run.
//! It holds public definitions only: no keys, no credentials, no project data.
use super::*;
use std::sync::OnceLock;

static DOMAIN_SDK: OnceLock<PathBuf> = OnceLock::new();

/// Where the toolchain appears inside an Agent container.
pub(crate) const TOOLCHAIN_ROOT: &str = "/opt/devdesk/toolchain";
/// A launcher on PATH, so a runner that clears the environment still finds it.
pub(crate) const LAUNCHER: &str = "/usr/local/bin/devdesk-domain";

/// Called once by the Host with the SDK directory its own checks use.
pub fn register_domain_sdk(root: PathBuf) {
    let _ = DOMAIN_SDK.set(root);
}

/// The read-only mounts of one SDK: the SDK directory and, beside it, the
/// `schemas/` and `kernel/` directories it resolves the same way the SDK does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct DomainSdkMount {
    pub mounts: Vec<(PathBuf, String)>,
    pub sdk_target: String,
    pub launcher: PathBuf,
}

/// The SDK layout under `root`: the ancestor (0–2 levels up) that holds both
/// `schemas/` and `kernel/`, as `sdk.mjs` looks for them.
pub(crate) fn layout(root: &Path) -> Option<(Vec<(PathBuf, String)>, String)> {
    if !root.join("catalog.json").is_file() || !root.join("cli/devdesk-domain.mjs").is_file() {
        return None;
    }
    let base = root
        .ancestors()
        .take(3)
        .find(|dir| dir.join("schemas").is_dir() && dir.join("kernel").is_dir())?;
    let relative = root.strip_prefix(base).ok()?;
    let sdk_target = if relative.as_os_str().is_empty() {
        TOOLCHAIN_ROOT.to_owned()
    } else {
        format!("{TOOLCHAIN_ROOT}/{}", relative.to_str()?)
    };
    let mut mounts = vec![(root.to_owned(), sdk_target.clone())];
    if base != root {
        for name in ["schemas", "kernel"] {
            mounts.push((base.join(name), format!("{TOOLCHAIN_ROOT}/{name}")));
        }
    }
    Some((mounts, sdk_target))
}

fn launcher_script(sdk_target: &str) -> String {
    format!(
        "#!/bin/sh\n# The Host's domain SDK, read-only. Same checks as the candidate check.\nexport DEVDESK_SDK={sdk_target}\nexport DEVDESK_PYTHON=python3\nexec node {sdk_target}/cli/devdesk-domain.mjs \"$@\"\n"
    )
}

/// The mount for one container, with its launcher written under `meta`.
pub(crate) fn domain_sdk(meta: &Path) -> Result<Option<DomainSdkMount>> {
    let Some(root) = DOMAIN_SDK.get() else {
        return Ok(None);
    };
    let Some((mounts, sdk_target)) = layout(root) else {
        return Ok(None);
    };
    let launcher = meta.join("devdesk-domain");
    fs::write(&launcher, launcher_script(&sdk_target)).map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).map_err(storage)?;
    }
    Ok(Some(DomainSdkMount {
        mounts,
        sdk_target,
        launcher,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sdk(dir: &Path) {
        fs::create_dir_all(dir.join("cli")).unwrap();
        fs::write(dir.join("catalog.json"), "{}").unwrap();
        fs::write(dir.join("cli/devdesk-domain.mjs"), "").unwrap();
    }

    #[test]
    fn a_checkout_sdk_mounts_its_schemas_and_kernel_beside_it() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path().join("sdk/domain");
        sdk(&root);
        assert!(layout(&root).is_none(), "schemas and kernel are required");
        fs::create_dir_all(repo.path().join("schemas")).unwrap();
        fs::create_dir_all(repo.path().join("kernel")).unwrap();
        let (mounts, target) = layout(&root).unwrap();
        assert_eq!(target, "/opt/devdesk/toolchain/sdk/domain");
        assert_eq!(
            mounts,
            vec![
                (root.clone(), target.clone()),
                (
                    repo.path().join("schemas"),
                    "/opt/devdesk/toolchain/schemas".into()
                ),
                (
                    repo.path().join("kernel"),
                    "/opt/devdesk/toolchain/kernel".into()
                ),
            ]
        );
        let script = launcher_script(&target);
        assert!(script.contains("export DEVDESK_SDK=/opt/devdesk/toolchain/sdk/domain"));
        assert!(
            script.contains("exec node /opt/devdesk/toolchain/sdk/domain/cli/devdesk-domain.mjs")
        );
    }

    #[test]
    fn a_released_sdk_is_one_directory() {
        let release = tempfile::tempdir().unwrap();
        sdk(release.path());
        fs::create_dir_all(release.path().join("schemas")).unwrap();
        fs::create_dir_all(release.path().join("kernel")).unwrap();
        let (mounts, target) = layout(release.path()).unwrap();
        assert_eq!(target, TOOLCHAIN_ROOT);
        assert_eq!(mounts.len(), 1);
    }
}
