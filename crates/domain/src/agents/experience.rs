//! Portable observations have a closed vocabulary. Free text, locators and source ids stay local.
use crate::*;

#[derive(Debug, Copy, Clone, Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    DataCompatibility,
    ExceptionalCases,
    StaleInputs,
    IndependentChecks,
    RetryEffects,
}

impl Observation {
    pub fn relevant(self, task: &str) -> bool {
        let terms: &[&str] = match self {
            Self::DataCompatibility => &[
                "schema",
                "migration",
                "database",
                "旧数据",
                "迁移",
                "改表",
                "表结构",
                "兼容",
            ],
            Self::ExceptionalCases => &[
                "例外",
                "需求",
                "边界",
                "异常",
                "requirement",
                "exception",
                "edge case",
            ],
            Self::StaleInputs => &["交接", "版本", "过期", "handoff", "stale", "revision"],
            Self::IndependentChecks => &[
                "验收",
                "验证",
                "测试",
                "acceptance",
                "verification",
                "regression",
            ],
            Self::RetryEffects => &["重试", "超时", "retry", "timeout", "幂等"],
        };
        let normalized = task.to_lowercase();
        terms.iter().any(|s| normalized.contains(s))
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::DataCompatibility => {
                "表结构变更时，新建数据通过仍可能遗漏旧数据读写问题。迁移方式取决于当前项目。"
            }
            Self::ExceptionalCases => {
                "澄清需求时，先列例外有助于发现边界遗漏。未确认的例外仍需人决定。"
            }
            Self::StaleInputs => "多步交接中，同名输入可能已过期。核对本次实际版本有助于识别错用。",
            Self::IndependentChecks => {
                "验证结果时，仅凭任务完成状态可能遗漏错误。独立对照实际产物可发现偏差。"
            }
            Self::RetryEffects => "超时不能证明操作未生效。重试前核对原回执可降低重复执行的风险。",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RsiPreferences {
    pub provide: bool,
    pub receive: bool,
    #[serde(default)]
    pub auto_reflect: bool,
    #[serde(default)]
    pub auto_adopt: bool,
    #[serde(default)]
    pub blocked: std::collections::BTreeSet<Observation>,
}

impl RsiPreferences {
    pub fn new_project() -> Self {
        Self {
            provide: true,
            receive: true,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExperienceReference {
    pub observation: Observation,
    pub digest: String,
    pub revision: u64,
}

impl ExperienceReference {
    pub fn as_context(&self) -> Value {
        serde_json::json!({"rsi_reference":self,"read_only":true,"summary":self.observation.summary()})
    }
}
