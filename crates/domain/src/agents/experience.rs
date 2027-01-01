//! Portable observations have a closed vocabulary. Free text, locators and source ids stay local.
use crate::*;

/// One entry of the portable-observation vocabulary (data, see `observations.json`).
#[derive(Debug, Deserialize)]
struct Entry {
    key: String,
    terms: Vec<String>,
    summary: String,
}

#[derive(Debug, Deserialize)]
struct Vocabulary {
    observations: Vec<Entry>,
}

/// The vocabulary ships as data (`observations.json`, next to this file) so the Rust kernel
/// names no domain-specific observation. A different domain supplies its own file. The file is
/// small and parsed on demand: the domain crate holds no global state.
fn vocabulary() -> Vocabulary {
    serde_json::from_str(include_str!("observations.json"))
        .expect("built-in observation vocabulary is valid JSON")
}

/// A key of the closed observation vocabulary. Deserialization rejects unknown keys, so a
/// value of this type is always a known, portable observation.
#[derive(Debug, Clone, Serialize, Eq, PartialEq, Ord, PartialOrd, Hash)]
#[serde(transparent)]
pub struct Observation(String);

impl<'de> Deserialize<'de> for Observation {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let key = String::deserialize(d)?;
        Observation::parse(&key).map_err(serde::de::Error::custom)
    }
}

impl Observation {
    pub fn parse(key: &str) -> std::result::Result<Self, String> {
        vocabulary()
            .observations
            .iter()
            .any(|entry| entry.key == key)
            .then(|| Self(key.to_owned()))
            .ok_or_else(|| format!("未知的经验观察 `{key}`"))
    }

    pub fn keys() -> Vec<String> {
        vocabulary()
            .observations
            .into_iter()
            .map(|entry| entry.key)
            .collect()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn entry(&self) -> Entry {
        vocabulary()
            .observations
            .into_iter()
            .find(|entry| entry.key == self.0)
            .expect("an Observation is always built from a vocabulary key")
    }

    pub fn relevant(&self, task: &str) -> bool {
        let normalized = task.to_lowercase();
        self.entry()
            .terms
            .iter()
            .any(|term| normalized.contains(term.as_str()))
    }

    /// The portable summary of this observation, from the vocabulary.
    pub fn summary(&self) -> String {
        self.entry().summary
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RsiPreferences {
    pub provide: bool,
    pub receive: bool,
    #[serde(default)]
    pub auto_reflect: bool,
    #[serde(default)]
    pub auto_adopt: bool,
    /// Read the committed records of this project for troubles. It changes nothing else.
    /// On for a project that never chose, also one saved before the setting existed.
    #[serde(default = "on")]
    pub observe: bool,
    /// Let a read-only diagnosis judge what the rules cannot.
    #[serde(default = "on")]
    pub diagnose: bool,
    /// After the observation window, allow one read-only diagnosis alongside business work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_diagnosis: bool,
    /// The operator's standing approval: what the diagnosis says about an Agent is kept as a
    /// lesson right away. Its uses are judged as ever, and a lesson that hurts is suspended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_learn: bool,
    /// Project operator's explicit grant for this dedicated, read-only revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis_agent_ref: Option<Id>,
    /// Legacy explicit runtime pair already authorized in the saved project selection.
    /// When both choices are absent the platform's own diagnosis agent works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis_runtime: Option<crate::AgentRuntimeBinding>,
    /// Settled by hand before the platform looked the source project up itself. An
    /// older record that names another project keeps this one from starting repairs itself
    /// until an operator grants that anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_project: Option<String>,
    #[serde(default)]
    pub blocked: std::collections::BTreeSet<Observation>,
}

fn on() -> bool {
    true
}

/// What holds for a project without saved settings: nothing is shared with others.
impl Default for RsiPreferences {
    fn default() -> Self {
        Self {
            provide: false,
            receive: false,
            auto_reflect: false,
            auto_adopt: false,
            observe: on(),
            diagnose: on(),
            background_diagnosis: false,
            auto_learn: false,
            diagnosis_agent_ref: None,
            diagnosis_runtime: None,
            repair_project: None,
            blocked: Default::default(),
        }
    }
}

impl RsiPreferences {
    pub fn repaired_elsewhere(&self, project: &str) -> bool {
        self.repair_project
            .as_deref()
            .is_some_and(|id| id != project)
    }

    pub fn new_project() -> Self {
        Self {
            provide: true,
            receive: true,
            background_diagnosis: true,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_is_data_and_unknown_keys_are_rejected() {
        let keys = Observation::keys();
        assert_eq!(keys.len(), 5);
        for key in &keys {
            let observation: Observation = serde_json::from_value(serde_json::json!(key)).unwrap();
            assert_eq!(observation.as_str(), key);
            assert!(!observation.summary().is_empty());
        }
        assert!(serde_json::from_value::<Observation>(serde_json::json!("secret_sauce")).is_err());
        assert_eq!(
            serde_json::to_value(Observation::parse("retry_effects").unwrap()).unwrap(),
            "retry_effects"
        );
    }

    #[test]
    fn observation_and_diagnosis_are_on_until_the_operator_turns_them_off() {
        // Saved before the two settings existed, and never saved at all.
        let legacy = serde_json::json!({"provide":true,"receive":false});
        let legacy: RsiPreferences = serde_json::from_value(legacy).unwrap();
        for preferences in [&legacy, &RsiPreferences::default()] {
            assert!(preferences.observe && preferences.diagnose);
            assert!(!preferences.auto_reflect && !preferences.auto_adopt);
        }
        assert!(legacy.provide && !legacy.receive);
        let off =
            serde_json::json!({"provide":true,"receive":true,"observe":false,"diagnose":false});
        let off: RsiPreferences = serde_json::from_value(off).unwrap();
        assert!(!off.observe && !off.diagnose);
    }

    #[test]
    fn relevance_follows_the_vocabulary_terms() {
        let retry = Observation::parse("retry_effects").unwrap();
        assert!(retry.relevant("接口超时后要不要重试"));
        assert!(!retry.relevant("改个按钮颜色"));
    }
}
