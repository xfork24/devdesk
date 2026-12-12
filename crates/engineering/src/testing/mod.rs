//! Frozen test commands are explicit engineering input, independent of a model's success claim.
pub(crate) mod report;
use devdesk_domain::{Id, Origin, Result, err, require};
pub use report::parse_test_report;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestOutcome {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestResult {
    pub operation_id: Id,
    pub status: TestOutcome,
    pub candidate: String,
    pub environment: String,
    pub origin: Origin,
    pub assertion_failed: bool,
    pub expected_failure: bool,
    pub failure_type: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestRunner {
    NodeTest,
    PythonUnittest,
    Command,
}
/// An argv invocation in an exported, credential-free revision. Writable build
/// output belongs in /state or /tmp; the source mount remains read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestCommand {
    pub argv: Vec<String>,
    #[serde(default = "test_cwd")]
    pub cwd: String,
    #[serde(default)]
    pub environment: std::collections::BTreeMap<String, String>,
}
fn test_cwd() -> String {
    ".".into()
}
impl TestCommand {
    pub fn validate(&self) -> Result<()> {
        require(
            !self.argv.is_empty()
                && self.argv.len() <= 100
                && self
                    .argv
                    .iter()
                    .all(|v| !v.contains('\0') && v.len() <= 8192)
                && !self.argv[0].is_empty(),
            "测试入口需要有界的程序及参数",
        )?;
        require(
            self.cwd == "." || test_relative_path(&self.cwd),
            "测试 cwd 必须位于版本内",
        )?;
        require(
            self.environment.len() <= 32
                && self.environment.iter().all(|(k, v)| {
                    !k.is_empty()
                        && k.bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                        && !k.contains("TOKEN")
                        && !k.contains("SECRET")
                        && !k.contains("PASSWORD")
                        && !k.ends_with("API_KEY")
                        && !["PYTHONPATH", "PYTHONHOME", "LD_PRELOAD", "LD_LIBRARY_PATH"]
                            .contains(&k.as_str())
                        && v.len() <= 4096
                        && !v.contains('\0')
                }),
            "测试环境仅允许有界的非凭据配置",
        )
    }
}
pub fn test_relative_path(file: &str) -> bool {
    !file.starts_with(['/', '-'])
        && !file.contains(['\\', '\n', '\r', '\0'])
        && file
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationConfiguration {
    pub language: String,
    pub independent_runner: TestRunner,
    pub regression: Option<VerificationRecipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver: Option<RegressionWaiver>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegressionWaiver {
    pub mode: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorization: Option<RegressionAuthorization>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegressionAuthorization {
    pub project_id: Id,
    pub subject_id: Id,
    pub command_id: Id,
}
impl Default for VerificationConfiguration {
    fn default() -> Self {
        Self {
            language: "JavaScript / Node.js".into(),
            independent_runner: TestRunner::NodeTest,
            regression: None,
            waiver: None,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationDiscovery {
    pub configuration: VerificationConfiguration,
    pub source: String,
    pub files: Vec<String>,
    pub notes: Vec<String>,
    pub revision: Option<String>,
}
impl Default for VerificationDiscovery {
    fn default() -> Self {
        Self {
            configuration: VerificationConfiguration::default(),
            source: "unconfigured".into(),
            files: vec![],
            notes: vec![],
            revision: None,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestInterface {
    pub path: String,
    pub runner: TestRunner,
    pub exports: Vec<String>,
}
impl TestInterface {
    pub fn parse_list(value: &Value) -> Result<Vec<Self>> {
        require(
            value.as_array().is_some_and(|items| items.len() <= 32),
            "接口基线需要包含最多 32 项声明的数组",
        )?;
        let interfaces: Vec<Self> = serde_json::from_value(value.clone())
            .map_err(|error| err("invalid_params", error.to_string()))?;
        let mut paths = std::collections::BTreeSet::new();
        for interface in &interfaces {
            interface.validate()?;
            require(
                paths.insert(&interface.path),
                format!("接口路径 {:?} 重复，请将导出合并到同一项", interface.path),
            )?;
        }
        Ok(interfaces)
    }

    pub fn validate(&self) -> Result<()> {
        let path_label = self.path.chars().take(200).collect::<String>();
        require(
            test_relative_path(&self.path)
                && !self.exports.is_empty()
                && self.exports.len() <= 32
                && self
                    .exports
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.exports.len()
                && self.exports.iter().all(|s| {
                    !s.is_empty()
                        && s.bytes().enumerate().all(|(i, b)| {
                            b.is_ascii_alphabetic() || b == b'_' || (i > 0 && b.is_ascii_digit())
                        })
                }),
            format!("接口 {path_label:?} 需要相对路径及唯一的合法导出标识"),
        )?;
        let extension = self.path.rsplit_once('.').map(|(_, extension)| extension);
        if matches!(
            (&self.runner, extension),
            (TestRunner::NodeTest, Some("js" | "mjs" | "cjs"))
                | (TestRunner::PythonUnittest, Some("py"))
        ) {
            Ok(())
        } else {
            Err(err(
                "unsupported",
                format!(
                    "接口 {path_label:?} 与运行器 {:?} 不匹配。Node.js 可声明 .js、.mjs 或 .cjs，Python 可声明 .py",
                    self.runner
                ),
            ))
        }
    }

    pub fn source(&self, js_is_module: bool) -> Result<String> {
        self.validate()?;
        match self.runner {
            TestRunner::NodeTest if self.path.ends_with(".mjs")
                || (self.path.ends_with(".js") && js_is_module) => Ok(self
                .exports
                .iter()
                .map(|name| format!("export function {name}() {{ return undefined; }}\n"))
                .collect()),
            TestRunner::NodeTest => Ok(self
                .exports
                .iter()
                .map(|name| format!("Object.defineProperty(exports, '{name}', {{ value: async function () {{ return undefined; }}, enumerable: true }});\n"))
                .collect()),
            TestRunner::PythonUnittest => Ok(self
                .exports
                .iter()
                .map(|name| format!("def {name}(*args, **kwargs):\n    return None\n\n"))
                .collect()),
            TestRunner::Command => unreachable!("interface validation rejects command runners"),
        }
    }
}
impl VerificationConfiguration {
    pub fn validate(&self) -> Result<()> {
        require(
            !self.language.trim().is_empty() && self.language.len() <= 100,
            "项目测试需声明语言/运行环境",
        )?;
        require(
            self.independent_runner != TestRunner::Command,
            "独立测试需要可区分断言与环境失败的执行器",
        )?;
        if let Some(waiver) = &self.waiver {
            require(
                self.regression.is_none()
                    && waiver.mode == "exploration"
                    && !waiver.reason.trim().is_empty()
                    && waiver.reason.len() <= 1000,
                "仅无项目回归的探索项目可说明豁免理由",
            )?;
        }
        if let Some(regression) = &self.regression {
            if !regression.image.is_empty() {
                regression.validate()?;
            }
            regression.validate_parameters()?;
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationRecipe {
    pub runner: TestRunner,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    pub timeout_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<TestCommand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preparation: Vec<TestCommand>,
}
impl VerificationRecipe {
    pub fn validate(&self) -> Result<()> {
        require(
            self.image.starts_with("sha256:")
                && self.image.len() == 71
                && self.image[7..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "测试镜像必须是固定 Docker image ID",
        )?;
        self.validate_parameters()
    }
    fn validate_parameters(&self) -> Result<()> {
        require(
            (1..=7200).contains(&self.timeout_seconds),
            "测试超时需为 1—7200 秒",
        )?;
        require(
            !self.files.is_empty() && self.files.len() <= 100,
            "测试配方需包含 1—100 个确定文件",
        )?;
        let mut seen = std::collections::HashSet::new();
        for file in &self.files {
            require(
                seen.insert(file) && test_relative_path(file),
                "测试文件必须是唯一且不越界的相对路径",
            )?;
        }
        require(
            self.runner != TestRunner::NodeTest || self.preparation.is_empty(),
            "node_test 不支持 preparation。请清空准备步骤或改用 command 并显式指定测试入口",
        )?;
        require(self.preparation.len() <= 8, "依赖准备入口超出预算")?;
        for command in &self.preparation {
            command.validate()?;
        }
        require(
            (self.runner == TestRunner::Command) == self.command.is_some(),
            "command 执行器必须且只能配置明确入口",
        )?;
        if let Some(command) = &self.command {
            command.validate()?;
        }
        Ok(())
    }
}
