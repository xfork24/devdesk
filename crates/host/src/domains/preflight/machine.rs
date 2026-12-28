//! What a pre-flight reads from this computer. Tests replace it.
use super::*;
use devdesk_adapters::process::capture_command;
use std::{path::Path, process::Command, time::Duration};

pub(crate) trait Machine {
    fn approval_rehearsal(&self) -> bool;
    /// The reachable local Docker, or why there is none.
    fn docker(&self) -> std::result::Result<String, String>;
    fn image(&self, reference: &str) -> bool;
    /// The managed SDK that is mounted read-only into offline containers.
    fn sdk(&self) -> std::result::Result<String, String>;
    /// The key that signs what this Host builds, if its packages will be trusted here.
    fn signing_key(&self, workspace: &Workspace) -> std::result::Result<String, String>;
    /// The web sources and browser of the trial page check.
    fn browser(&self) -> std::result::Result<String, String>;
    /// What the installed extensions check for one project.
    fn extension(&self, workspace: &Workspace, project: &str, params: Value) -> Result<Value>;
}

pub(crate) struct Local;

fn docker(args: &[&str]) -> Result<Option<String>> {
    let mut command = Command::new("docker");
    command.args(args);
    let output = capture_command(command, Duration::from_secs(15), None)?;
    Ok((output.code == 0).then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
}

impl Machine for Local {
    fn approval_rehearsal(&self) -> bool {
        crate::services::approval::rehearsal()
    }

    fn docker(&self) -> std::result::Result<String, String> {
        let endpoint = crate::material_processor::docker_endpoint()
            .ok_or("当前 Docker 上下文不是本机的 Unix 套接字，或没有安装 Docker")?;
        match docker(&["info", "--format", "{{.OSType}}"]) {
            Ok(Some(os)) if os == "linux" => Ok(endpoint),
            Ok(Some(os)) if !os.is_empty() => Err(format!("Docker 处于 {os} 容器模式，需要 Linux")),
            _ => Err(format!("无法连接 {endpoint}")),
        }
    }

    fn image(&self, reference: &str) -> bool {
        matches!(
            docker(&["image", "inspect", "--format", "{{.Id}}", reference]),
            Ok(Some(_))
        )
    }

    fn sdk(&self) -> std::result::Result<String, String> {
        let root = crate::material_processor::sdk_root().map_err(|error| error.message)?;
        for file in ["catalog.json", "cli/devdesk-domain.mjs", "lib/materials"] {
            if !root.join(file).exists() {
                return Err(format!("{} 缺少 {file}", root.display()));
            }
        }
        let complete = root
            .ancestors()
            .take(3)
            .any(|dir| dir.join("schemas").is_dir() && dir.join("kernel").is_dir());
        if !complete {
            return Err(format!("{} 旁缺少 schemas 或 kernel", root.display()));
        }
        Ok(root.display().to_string())
    }

    fn signing_key(&self, workspace: &Workspace) -> std::result::Result<String, String> {
        let path = std::env::var_os("DEVDESK_DOMAIN_SIGN_KEY")
            .filter(|path| !path.is_empty())
            .ok_or("没有设置 DEVDESK_DOMAIN_SIGN_KEY")?;
        signing_key(workspace, Path::new(&path))
    }

    fn browser(&self) -> std::result::Result<String, String> {
        let settings: std::collections::BTreeMap<_, _> = trial_toolchain::browser_env().collect();
        let (Some(web), Some(browser)) = (
            settings.get("DEVDESK_TRIAL_WEB_ROOT"),
            settings.get("DEVDESK_TRIAL_BROWSER_BIN"),
        ) else {
            return Err("没有配置页面核对用的网页源码和浏览器".into());
        };
        let (web, browser) = (Path::new(web), Path::new(browser));
        for file in [
            "src/kit/ServiceWorkbench.tsx",
            "node_modules/playwright/package.json",
        ] {
            if !web.join(file).is_file() {
                return Err(format!("网页源码目录 {} 缺少 {file}", web.display()));
            }
        }
        if !browser.is_file() {
            return Err(format!("找不到浏览器 {}", browser.display()));
        }
        Ok(browser.display().to_string())
    }

    fn extension(&self, workspace: &Workspace, project: &str, params: Value) -> Result<Value> {
        Ok(workspace
            .project_engine(Some(project))?
            .dispatch_extension_rpc_with_host_root(
                Path::new(&workspace.global.root()),
                "extension.preflight",
                params,
            )?
            .unwrap_or(Value::Null))
    }
}

/// A release takes only a package whose signature is trusted, long after its start.
fn signing_key(workspace: &Workspace, path: &Path) -> std::result::Result<String, String> {
    let pem = std::fs::read_to_string(path)
        .map_err(|error| format!("无法读取签名私钥 {}：{error}", path.display()))?;
    let public = devdesk_adapters::domain_packages::signature::public_key_of(&pem)
        .map_err(|error| format!("{} {}", path.display(), error.message))?;
    let trusted = workspace
        .domain_packages()
        .and_then(|packages| packages.trusts_publisher(&public))
        .map_err(|error| error.message)?;
    if trusted {
        Ok("已配置，公钥已登记为受信发布者".into())
    } else {
        Err(format!("签名公钥 {public} 没有登记为受信发布者"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The first key pair of RFC 8032, section 7.1.
    const PRIVATE: &str = "-----BEGIN PRIVATE KEY-----
MC4CAQAwBQYDK2VwBCIEIJ1hsZ3v/VpguoRK9JLsLMREScVpezJpGXA7rAMcrn9g
-----END PRIVATE KEY-----
";
    const PUBLIC: &str = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

    #[test]
    fn a_signing_key_counts_only_when_its_packages_will_be_trusted() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let path = root.path().join("publisher.pem");
        assert!(
            signing_key(&workspace, &path)
                .unwrap_err()
                .contains("无法读取")
        );
        std::fs::write(&path, "not a key").unwrap();
        assert!(
            signing_key(&workspace, &path)
                .unwrap_err()
                .contains("Ed25519")
        );
        std::fs::write(&path, PRIVATE).unwrap();
        assert!(signing_key(&workspace, &path).unwrap_err().contains(PUBLIC));
        workspace
            .domain_packages()
            .unwrap()
            .add_trusted_key("own", "本机", PUBLIC)
            .unwrap();
        signing_key(&workspace, &path).unwrap();
    }
}
