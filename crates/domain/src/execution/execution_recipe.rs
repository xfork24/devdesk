//! Configurable immutable runtime inputs; labels never determine protocol compatibility.
use crate::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildInputFile {
    pub path: String,
    pub content: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRuntimeRelease {
    pub url: String,
    pub sha256: String,
    pub member: String,
}
impl NativeRuntimeRelease {
    pub fn validate(&self) -> Result<()> {
        let url =
            url::Url::parse(&self.url).map_err(|_| err("invalid_source", "运行下载 URL 无效"))?;
        require(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "运行下载使用无内嵌凭据的 HTTPS 地址",
        )?;
        require(
            self.sha256.len() == 64
                && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && build_input_path(&self.member),
            "运行下载需要完整摘要和安全成员路径",
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionRecipe {
    pub provider: HarnessProvider,
    pub version: String,
    pub license: String,
    #[serde(default)]
    pub files: Vec<BuildInputFile>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub native_releases: BTreeMap<String, NativeRuntimeRelease>,
}
pub fn build_input_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}
impl ExecutionRecipe {
    pub fn validate(&self) -> Result<()> {
        require(
            !self.version.is_empty()
                && self.version.len() <= 160
                && self
                    .version
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c)),
            "执行安装标签格式无效",
        )?;
        require(!self.license.is_empty(), "执行安装需要许可证/来源说明")?;
        if let Some(image) = &self.image {
            require(
                self.files.is_empty()
                    && image.split_once("@sha256:").is_some_and(|(name, digest)| {
                        !name.is_empty()
                            && digest.len() == 64
                            && digest.bytes().all(|b| b.is_ascii_hexdigit())
                    }),
                "镜像必须使用完整不可变摘要，不能同时指定构建文件",
            )?;
        } else {
            require(!self.files.is_empty(), "构建配方需要至少一个文件")?;
            let mut paths = BTreeSet::new();
            for file in &self.files {
                require(
                    build_input_path(&file.path) && paths.insert(&file.path),
                    "构建文件路径越界或重复",
                )?;
            }
            require(
                paths.contains(&"Dockerfile".to_owned()),
                "构建配方必须包含 Dockerfile",
            )?;
        }
        for release in self.native_releases.values() {
            release.validate()?;
        }
        Ok(())
    }
    pub fn recipe_digest(&self) -> String {
        if let Some(image) = &self.image {
            configuration_hash(&json!({"image":image}))
        } else {
            configuration_hash(
                &self
                    .files
                    .iter()
                    .map(|f| (&f.path, &f.content))
                    .collect::<Vec<_>>(),
            )
        }
    }
}

/// Install inputs owned by a Harness; the version is Harness.runtime_version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessInstallation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_options: Option<NpmInstallationOptions>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub container_releases: BTreeMap<String, NativeRuntimeRelease>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zcode_cli_source: Option<ZcodeCliSource>,
    pub license: String,
    pub entrypoint: Vec<String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub files: Vec<BuildInputFile>,
    #[serde(default)]
    pub native_releases: BTreeMap<String, NativeRuntimeRelease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmInstallationOptions {
    pub version: String,
    #[serde(default)]
    pub include_optional: bool,
    #[serde(default)]
    pub allow_scripts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZcodeCliSource {
    pub commit: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxBuild {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prebuilt_images: BTreeMap<String, String>,
    pub base_image: String,
    pub packages: Vec<String>,
    /// Pinned Python packages (`name==version`) installed with pip after the
    /// system packages, for tools agents run (the domain SDK's validator).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_packages: Vec<String>,
    /// A pinned Rust toolchain with the C compiler it links with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust: Option<RustToolchain>,
    #[serde(default)]
    pub files: Vec<BuildInputFile>,
}

/// `installers` holds rustup-init by container architecture (`amd64`, `arm64`). rustup checks
/// every component it installs against the manifest of the exact toolchain version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustToolchain {
    pub toolchain: String,
    pub installers: BTreeMap<String, RustupInstaller>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustupInstaller {
    pub url: String,
    pub sha256: String,
}

impl RustToolchain {
    pub fn validate(&self) -> Result<()> {
        let parts: Vec<&str> = self.toolchain.split('.').collect();
        require(
            parts.len() == 3
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
            "Rust 工具链必须写成完整版本号，例如 1.99.1",
        )?;
        require(
            self.installers
                .keys()
                .map(String::as_str)
                .eq(["amd64", "arm64"]),
            "Rust 工具链需要 amd64 和 arm64 的固定安装程序",
        )?;
        self.installers.values().try_for_each(|installer| {
            NativeRuntimeRelease {
                url: installer.url.clone(),
                sha256: installer.sha256.clone(),
                member: "rustup-init".into(),
            }
            .validate()
        })
    }
}

pub fn resolve_configuration_edge<'a>(
    state: &'a ProjectState,
    edge: &ConfigurationEdge,
) -> Result<&'a ConfigurationRecord> {
    state.configuration(&edge.to)
}

impl ExecutionRecipe {
    pub fn validate_version(&self) -> Result<()> {
        require(
            !self.version.is_empty()
                && self.version.len() <= 160
                && self
                    .version
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c)),
            "无效 Harness 版本",
        )
    }
}
