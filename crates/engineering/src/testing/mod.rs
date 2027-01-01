//! Frozen test commands are explicit engineering input, independent of a model's success claim.
mod named_tests;
pub(crate) mod regression;
pub(crate) mod report;
use devdesk_core::{HandlerContract, ToolSemantics};
use devdesk_domain::{
    ExecutionPermissions, Id, Origin, ResourceLimits, Result, ToolCategory, err,
    isolated_test_permissions, require,
};

devdesk_core::handler_registrations! {
    /// `engineering.tests/1`. The group's identity, hook and resources are in
    /// `kernel/engineering-tests/extension.json`.
    pub(crate) const HANDLERS = [
        "tests.run" => HandlerContract::pure(&[ToolCategory::DataPlane]).with(ToolSemantics {
            read_only_agent_call: true,
            requires_runtime_lease: true,
            verifier: Some(&report::REPORT),
            emits_verification_report: true,
            supports_independent_check_authoring: true,
            ..ToolSemantics::standard()
        }),
        "tests.project" => HandlerContract::external(&[ToolCategory::DataPlane]).with(ToolSemantics {
            verifier: Some(&report::REPORT),
            reports_external_verification_failure: true,
            optional_when_input_field_null: Some(("test_configuration", "regression")),
            ..ToolSemantics::standard()
        }),
    ];
}
pub use named_tests::named_tests;
pub use regression::check_regression_pair;
pub use report::{parse_recipe_report, parse_test_report, report_parts};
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
    /// Rust integration tests in a Cargo package of their own beside the project.
    CargoTest,
    /// Independent tests in several languages. Each file goes to the runner of its language
    /// and all parts share one receipt.
    Mixed,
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
                && self.argv.iter().all(|v| !v.contains('\0'))
                && !self.argv[0].is_empty(),
            "测试入口需要程序及参数",
        )?;
        require(
            self.cwd == "." || test_relative_path(&self.cwd),
            "测试 cwd 必须位于版本内",
        )?;
        require(
            self.environment.iter().all(|(k, v)| {
                !k.is_empty()
                    && k.bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                    && !k.contains("TOKEN")
                    && !k.contains("SECRET")
                    && !k.contains("PASSWORD")
                    && !k.ends_with("API_KEY")
                    && !["PYTHONPATH", "PYTHONHOME", "LD_PRELOAD", "LD_LIBRARY_PATH"]
                        .contains(&k.as_str())
                    && !v.contains('\0')
            }),
            "测试环境仅允许非凭据配置",
        )
    }

    /// The commands whose own report proves how many cases ran. The runner of the package
    /// (`runtime/project-tests.py`) refuses every other one, so settings must not keep one.
    fn validate_regression(&self) -> Result<()> {
        const RUNNERS: [&[&str]; 6] = [
            &["node", "--test"],
            &["cargo", "test"],
            &["go", "test", "-v"],
            &["python3", "-m", "unittest"],
            &["python3", "-m", "pytest"],
            &["pytest"],
        ];
        let argv: Vec<&str> = self.argv.iter().map(String::as_str).collect();
        let direct = matches!(argv[..], ["npm" | "pnpm" | "yarn", "test"])
            || RUNNERS.iter().any(|run| argv.starts_with(run));
        if !direct {
            return Err(err(
                "invalid_params",
                format!(
                    "项目回归不能使用命令“{}”。请直接运行测试命令，可用的有 node --test、npm test、pnpm test、yarn test、cargo test、go test -v、python3 -m unittest、python3 -m pytest 和 pytest。安装依赖等操作请写在准备步骤中",
                    self.argv.join(" ").chars().take(200).collect::<String>()
                ),
            ));
        }
        let unknown = argv.strip_prefix(&["node", "--test"]).and_then(|rest| {
            rest.iter()
                .find(|arg| arg.starts_with('-') && **arg != "--test-reporter=tap")
        });
        if let Some(option) = unknown {
            return Err(err(
                "invalid_params",
                format!("项目回归的 node --test 只能带 --test-reporter=tap 选项，请去掉 {option}"),
            ));
        }
        let replaced = ["PATH", "NODE_OPTIONS", "NODE_PATH", "RUSTC_WRAPPER"]
            .into_iter()
            .find(|name| self.environment.contains_key(*name));
        match replaced {
            Some(name) => Err(err(
                "invalid_params",
                format!("项目回归不能设置环境变量 {name}，它会改变测试命令本身"),
            )),
            None => Ok(()),
        }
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
}
impl Default for VerificationConfiguration {
    fn default() -> Self {
        Self {
            language: "JavaScript / Node.js".into(),
            independent_runner: TestRunner::NodeTest,
            regression: None,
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
        require(value.is_array(), "接口基线需要是声明数组")?;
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
        require(
            self.runner != TestRunner::CargoTest,
            "Rust 接口带有类型，平台不能按名称预置占位。请让测试调用基线里已经存在的接口，interfaces 留空",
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
            TestRunner::CargoTest | TestRunner::Mixed | TestRunner::Command => {
                unreachable!("interface validation rejects these runners")
            }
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
        if let Some(regression) = &self.regression {
            require(
                regression.runner != TestRunner::Mixed,
                "项目回归不能使用 mixed，请用 command 写明项目自己的测试命令",
            )?;
            if !regression.image.is_empty() {
                regression.validate()?;
            }
            regression.validate_parameters()?;
            if let Some(command) = &regression.command {
                command.validate_regression()?;
            }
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
        require(!self.files.is_empty(), "测试配方需包含至少一个确定文件")?;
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
        for (runner, files) in self.parts() {
            if runner == TestRunner::CargoTest {
                validate_cargo_package(&files)?;
            }
        }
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

    /// The files of each runner. A single runner has one part. The reporter of the package
    /// (`runtime/project-tests.py`) groups a mixed recipe by the same rule.
    pub fn parts(&self) -> Vec<(TestRunner, Vec<String>)> {
        if self.runner != TestRunner::Mixed {
            return vec![(self.runner.clone(), self.files.clone())];
        }
        let runner = |file: &str| match file.rsplit_once('.').map(|(_, extension)| extension) {
            Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts") => TestRunner::NodeTest,
            Some("py") => TestRunner::PythonUnittest,
            _ => TestRunner::CargoTest,
        };
        [
            TestRunner::NodeTest,
            TestRunner::CargoTest,
            TestRunner::PythonUnittest,
        ]
        .into_iter()
        .filter_map(|part| {
            let files: Vec<_> = self
                .files
                .iter()
                .filter(|file| runner(file) == part)
                .cloned()
                .collect();
            (!files.is_empty()).then_some((part, files))
        })
        .collect()
    }

    fn builds_rust(&self) -> bool {
        self.parts()
            .iter()
            .any(|(runner, _)| *runner == TestRunner::CargoTest)
            || self
                .command
                .as_ref()
                .is_some_and(|command| command.argv.first().is_some_and(|name| name == "cargo"))
    }

    /// What the container of this recipe gets: more room for a Rust build, the same access.
    pub fn permissions(&self) -> ExecutionPermissions {
        let common = isolated_test_permissions();
        if !self.builds_rust() {
            return common;
        }
        ExecutionPermissions {
            limits: ResourceLimits::rust_build(),
            ..common
        }
    }
}

/// The runner of the package (`runtime/project-tests.py`) builds one Cargo package.
fn validate_cargo_package(files: &[String]) -> Result<()> {
    let mut manifests = files
        .iter()
        .filter_map(|file| file.strip_suffix("/Cargo.toml"));
    let home = manifests.next().filter(|_| manifests.next().is_none());
    let inside = |file: &String| {
        home.and_then(|home| file.strip_prefix(home)?.strip_prefix('/'))
            .map(str::to_owned)
    };
    require(
        files.iter().all(|file| inside(file).is_some())
            && files.iter().filter_map(inside).any(|file| {
                file.strip_prefix("tests/")
                    .is_some_and(|name| name.ends_with(".rs") && !name.contains('/'))
            }),
        "Rust 用例的 files 须包含测试自己的 Cargo.toml，其余文件都在它的目录内，且 tests/ 下至少有一个 .rs 测试。mixed 中只有 JavaScript、TypeScript 和 Python 文件可以在这个包之外",
    )
}

/// The reporter of a mixed recipe: the project reporter, which also runs the Node part and
/// needs its reporter for it. Both stay one read-only file with one digest.
pub fn mixed_reporter(project: &str, node: &str) -> String {
    format!("NODE_REPORTER = {}\n{project}", serde_json::json!(node))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn saved(argv: &[&str], environment: serde_json::Value) -> Result<()> {
        serde_json::from_value::<VerificationConfiguration>(json!({
            "language":"JavaScript","independent_runner":"node_test",
            "regression":{"runner":"command","files":["package.json"],"timeout_seconds":60,
                "command":{"argv":argv,"environment":environment},
                "preparation":[{"argv":["sh","-c","npm ci --offline && npm run build"]}]}
        }))
        .unwrap()
        .validate()
    }

    #[test]
    fn a_regression_command_the_runner_would_refuse_is_not_saved() {
        for argv in [
            &["npm", "test"][..],
            &["pnpm", "test"],
            &["yarn", "test"],
            &["node", "--test", "tests/a.test.mjs"],
            &["node", "--test", "--test-reporter=tap", "tests"],
            &["cargo", "test", "--workspace"],
            &["go", "test", "-v", "./..."],
            &["python3", "-m", "unittest", "tests.a"],
            &["python3", "-m", "pytest", "-q"],
            &["pytest"],
        ] {
            saved(argv, json!({})).unwrap_or_else(|error| panic!("{argv:?}: {}", error.message));
        }
        for argv in [
            &["sh", "-c", "python3 check.py && node --test"][..],
            &["npm", "run", "test"],
            &["go", "test", "./..."],
            &["python3", "check.py"],
        ] {
            let error = saved(argv, json!({})).unwrap_err();
            assert_eq!(error.code, "invalid_params");
            assert!(error.message.contains(&argv.join(" ")), "{}", error.message);
            assert!(error.message.contains("node --test"), "{}", error.message);
        }
        let option = saved(&["node", "--test", "--test-only"], json!({})).unwrap_err();
        assert!(option.message.contains("--test-only"), "{}", option.message);
        let environment = saved(&["pytest"], json!({"PATH":"/tmp"})).unwrap_err();
        assert!(
            environment.message.contains("PATH"),
            "{}",
            environment.message
        );
    }

    fn recipe(value: serde_json::Value) -> VerificationRecipe {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_independent_rust_test_names_its_own_package() {
        let files = |files: &[&str]| {
            recipe(
                json!({"runner":"cargo_test","files":files,"timeout_seconds":1800,
                "image":format!("sha256:{}","a".repeat(64))}),
            )
            .validate()
        };
        let (manifest, test) = (
            "tests/.devdesk/task/Cargo.toml",
            "tests/.devdesk/task/tests/value.rs",
        );
        files(&[manifest, test, "tests/.devdesk/task/tests/common/mod.rs"]).unwrap();
        for wrong in [
            &[test][..],
            &[manifest],
            &["Cargo.toml", "tests/value.rs"],
            &[manifest, test, "src/lib.rs"],
        ] {
            let error = files(wrong).unwrap_err();
            assert!(error.message.contains("Cargo.toml"), "{}", error.message);
        }
        let interface = TestInterface {
            path: "src/lib.rs".into(),
            runner: TestRunner::CargoTest,
            exports: vec!["evaluate".into()],
        };
        let error = interface.validate().unwrap_err();
        assert!(error.message.contains("Rust"), "{}", error.message);
    }

    #[test]
    fn a_mixed_recipe_gives_each_file_to_the_runner_of_its_language() {
        let task = "tests/.devdesk/task";
        let mixed = |files: &[&str]| {
            recipe(json!({"runner":"mixed","timeout_seconds":1800,
                "files":files.iter().map(|file| format!("{task}/{file}")).collect::<Vec<_>>(),
                "image":format!("sha256:{}","a".repeat(64))}))
        };
        let all = mixed(&["a.test.mjs", "Cargo.toml", "tests/value.rs", "test_b.py"]);
        all.validate().unwrap();
        let own = |files: &[&str]| {
            files
                .iter()
                .map(|f| format!("{task}/{f}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            all.parts(),
            [
                (TestRunner::NodeTest, own(&["a.test.mjs"])),
                (
                    TestRunner::CargoTest,
                    own(&["Cargo.toml", "tests/value.rs"])
                ),
                (TestRunner::PythonUnittest, own(&["test_b.py"])),
            ]
        );
        // One language is enough, and only a Rust part gets the room of a Rust build.
        let node = mixed(&["a.test.mjs"]);
        node.validate().unwrap();
        let common = devdesk_domain::isolated_test_permissions().limits.memory_mb;
        assert_eq!(node.permissions().limits.memory_mb, common);
        assert!(all.permissions().limits.memory_mb > common);
        // The Rust part keeps the rule of its own runner.
        for wrong in [
            &["a.test.mjs", "tests/value.rs"][..],
            &["a.test.mjs", "notes.txt"],
        ] {
            let error = mixed(wrong).validate().unwrap_err();
            assert!(error.message.contains("Cargo.toml"), "{}", error.message);
        }
        let configured = |runner: &str, regression: serde_json::Value| {
            serde_json::from_value::<VerificationConfiguration>(
                json!({"language":"Rust, JavaScript","independent_runner":runner,"regression":regression}),
            )
            .unwrap()
            .validate()
        };
        configured("mixed", serde_json::Value::Null).unwrap();
        // A project regression names its own command. Only independent tests are grouped by file.
        let error = configured(
            "node_test",
            json!({"runner":"mixed","files":["a.test.mjs"],"timeout_seconds":60}),
        )
        .unwrap_err();
        assert!(error.message.contains("项目回归"), "{}", error.message);
        let interface = TestInterface {
            path: "src/a.mjs".into(),
            runner: TestRunner::Mixed,
            exports: vec!["evaluate".into()],
        };
        assert!(interface.validate().is_err());
    }

    #[test]
    fn only_a_rust_build_gets_more_resources_than_other_isolated_tests() {
        let common = devdesk_domain::isolated_test_permissions();
        let node = recipe(json!({"runner":"node_test","files":["a.mjs"],"timeout_seconds":60}));
        let go = recipe(
            json!({"runner":"command","files":["go.mod"],"timeout_seconds":60,
            "command":{"argv":["go","test","-v"]}}),
        );
        assert_eq!(json!(node.permissions()), json!(common));
        assert_eq!(json!(go.permissions()), json!(common));
        let independent =
            recipe(json!({"runner":"cargo_test","files":["a.rs"],"timeout_seconds":60}));
        let regression = recipe(
            json!({"runner":"command","files":["Cargo.toml"],"timeout_seconds":60,
            "command":{"argv":["cargo","test","-p","sample"]}}),
        );
        for rust in [independent, regression] {
            let granted = rust.permissions();
            assert!(granted.limits.memory_mb > common.limits.memory_mb);
            assert!(granted.limits.cpus > common.limits.cpus);
            // More room to build, no more access.
            assert_eq!(json!(granted.sandbox), json!(common.sandbox));
            assert_eq!(json!(granted.isolation), json!(common.isolation));
        }
    }
}
