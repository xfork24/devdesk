//! Built-in local text-recognition extensions (`ocr.local/1`, `ocr.lighton/1`).
//!
//! Each offers one local OCR model service on loopback to the platform's
//! material processing:
//!
//! - `ocr.local/1`: GLM-OCR (0.9B), prompted with `Text Recognition:`.
//! - `ocr.lighton/1`: LightOnOCR-3, told to transcribe, with thinking turned off.
//!
//! The Host always offers both; no setting turns one on. Which of them reads is
//! the domain service's choice: its contract lists engines in `ocr`, in the order
//! to try them, and only those are asked ([`chosen_engines`]). A service that
//! states nothing gets GLM-OCR. A model that does not answer fails the call.
//!
//! A `recognize` call outside a service that names no profile uses the `local`
//! chain: these models in this order, then Apple Vision and Tesseract.
//!
//! An operator may rename a model or move its service with the two optional
//! settings of its manifest. Only loopback endpoints are accepted, so crops of
//! sealed materials never leave the machine through these extensions.
use devdesk_core::{BuiltinExtensionManifest, ExtensionDescriptor, PlatformExtension};
use devdesk_domain::{Result, err};
use serde_json::{Value, json};
use std::sync::Arc;

const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:11434/api/chat";

/// One local OCR model offered as its own L1 extension.
#[derive(Debug)]
pub struct LocalOcrModel {
    /// Extension id; also the id of the profile that uses only this model.
    pub id: &'static str,
    pub reference: &'static str,
    /// Identity and settings; the extension offers no tools, so it registers none.
    pub manifest: &'static str,
    /// The model the Host offers unless the operator names another build of it.
    pub default_model: &'static str,
    pub model_env: &'static str,
    pub endpoint_env: &'static str,
    /// The model's task prompt for plain transcription.
    pub prompt: &'static str,
    /// `Some(false)` turns off a reasoning model's thinking; `None` sends nothing.
    pub think: Option<bool>,
}

/// GLM-OCR (0.9B) and its `Text Recognition:` task prompt.
pub const GLM_OCR: LocalOcrModel = LocalOcrModel {
    id: "ocr.local",
    reference: "ocr.local/1",
    manifest: include_str!("../../../../kernel/local-ocr/extension.json"),
    default_model: "glm-ocr:latest",
    model_env: "DEVDESK_LOCAL_OCR_MODEL",
    endpoint_env: "DEVDESK_LOCAL_OCR_ENDPOINT",
    prompt: "Text Recognition:",
    think: None,
};

/// LightOnOCR-3 told to transcribe. With an empty prompt (its page mode) it
/// describes a crop holding one handwritten value on a rule as a figure instead
/// of reading it, so the prompt asks for the text. The 4B and 0.8B variants are
/// reasoning models; transcription runs without thinking.
pub const LIGHTON_OCR: LocalOcrModel = LocalOcrModel {
    id: "ocr.lighton",
    reference: "ocr.lighton/1",
    manifest: include_str!("../../../../kernel/lighton-ocr/extension.json"),
    default_model: "maternion/LightOnOCR-3:4b",
    model_env: "DEVDESK_LIGHTON_OCR_MODEL",
    endpoint_env: "DEVDESK_LIGHTON_OCR_ENDPOINT",
    prompt: "Transcribe the text in this image.",
    think: Some(false),
};

/// Built-in local OCR extensions, in the order the `local` chain tries them.
pub const MODELS: [&LocalOcrModel; 2] = [&GLM_OCR, &LIGHTON_OCR];

/// The engines a service's contract lets read its materials, in the order to try
/// them: its `ocr` list, or GLM-OCR when it states none. No other engine is asked.
pub fn chosen_engines(service: &Value) -> Vec<&str> {
    let named: Vec<&str> = service["ocr"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if named.is_empty() {
        vec![GLM_OCR.reference]
    } else {
        named
    }
}

/// The engine a contract calls `name`, as the material processor takes it.
/// `None` when this Host does not offer it.
pub fn offered_engine(name: &str, offered: &[Value]) -> Option<Value> {
    if matches!(name, "apple_vision" | "tesseract") {
        return Some(json!({"kind": name}));
    }
    let model = offered.iter().find(|model| model["extension"] == name)?;
    Some(json!({"kind": "local_model", "profile": model["profile"]}))
}

pub struct LocalOcrExtension {
    spec: &'static LocalOcrModel,
    model: String,
    endpoint: String,
}

impl LocalOcrExtension {
    pub fn new(spec: &'static LocalOcrModel, model: &str, endpoint: &str) -> Result<Self> {
        Ok(Self {
            spec,
            model: valid_model(model)?.to_owned(),
            endpoint: loopback_endpoint(endpoint)?.to_owned(),
        })
    }
}

/// Registers every local OCR extension. Whether its model answers is found out
/// when it is asked. One invalid setting does not keep the other extension from
/// registering; the rejected ones are returned with the reason.
pub fn register() -> Vec<(&'static str, devdesk_domain::Error)> {
    MODELS
        .into_iter()
        .filter_map(|spec| {
            let (model, endpoint) = settings(spec, |name| std::env::var(name).ok());
            match LocalOcrExtension::new(spec, &model, &endpoint) {
                Ok(extension) => {
                    let _ = devdesk_core::register_platform_extension(Arc::new(extension));
                    None
                }
                Err(error) => Some((spec.reference, error)),
            }
        })
        .collect()
}

/// The model and endpoint to offer: the operator's settings, else the built-in ones.
fn settings(spec: &LocalOcrModel, var: impl Fn(&str) -> Option<String>) -> (String, String) {
    let or = |name: &str, default: &str| {
        var(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.to_owned())
    };
    (
        or(spec.model_env, spec.default_model),
        or(spec.endpoint_env, DEFAULT_ENDPOINT),
    )
}

/// The settings an isolated trial Host needs to offer the same local OCR models,
/// so trials recognize with the engines production uses. Nothing else passes.
pub fn trial_env() -> Vec<(&'static str, std::ffi::OsString)> {
    MODELS
        .into_iter()
        .flat_map(|spec| [spec.model_env, spec.endpoint_env])
        .filter_map(|name| std::env::var_os(name).map(|value| (name, value)))
        .collect()
}

/// Profile ids the offered local OCR models add to OCR selection.
pub fn profile_ids(models: &[Value]) -> Vec<&str> {
    models
        .iter()
        .filter_map(|m| m["profile"].as_str())
        .collect()
}

fn valid_model(model: &str) -> Result<&str> {
    if !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
    {
        Ok(model)
    } else {
        Err(err("invalid_params", "本地 OCR 模型名称无效"))
    }
}

/// `http://127.0.0.1[:port]/path` or `http://[::1][:port]/path` only.
pub fn loopback_endpoint(endpoint: &str) -> Result<&str> {
    let rest = endpoint.strip_prefix("http://").unwrap_or_default();
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((host, tail)) => (host, tail.strip_prefix(':')),
            None => ("", None),
        },
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0));
    if matches!(host, "127.0.0.1" | "::1")
        && port_ok
        && rest.len() > authority.len()
        && endpoint.len() <= 256
        && !endpoint
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        Ok(endpoint)
    } else {
        Err(err(
            "invalid_params",
            "本地 OCR 服务地址须为回环 HTTP 地址，如 http://127.0.0.1:11434/api/chat",
        ))
    }
}

impl PlatformExtension for LocalOcrExtension {
    fn id(&self) -> &str {
        self.spec.id
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![BuiltinExtensionManifest::embedded_descriptor(
            self.spec.manifest,
            &[],
        )]
    }

    fn text_recognition(&self) -> Option<Value> {
        let mut engine = json!({
            "kind": "local_model",
            "extension": self.spec.reference,
            "profile": self.spec.id,
            "provider": "ollama",
            "model": self.model,
            "endpoint": self.endpoint,
            "prompt": self.spec.prompt,
            "deployment": "local",
            "capabilities": ["image-input"],
            "cost_micros": 0,
        });
        if let Some(think) = self.spec.think {
            engine["think"] = json!(think);
        }
        Some(engine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_endpoints_are_accepted() {
        for ok in [
            "http://127.0.0.1:11434/api/chat",
            "http://[::1]:11434/api/chat",
            "http://127.0.0.1/api/chat",
        ] {
            assert!(loopback_endpoint(ok).is_ok(), "{ok}");
        }
        for bad in [
            "https://127.0.0.1:11434/api/chat",
            "http://localhost:11434/api/chat",
            "http://10.0.0.2:11434/api/chat",
            "http://127.0.0.1.example.com/api/chat",
            "http://127.0.0.1:11434",
            "http://127.0.0.1:0/api/chat",
            "http://127.0.0.1:11434/api/chat x",
        ] {
            assert!(loopback_endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_engine_names_the_model_and_its_loopback_service() {
        let extension =
            LocalOcrExtension::new(&GLM_OCR, "glm-ocr:latest", DEFAULT_ENDPOINT).unwrap();
        let engine = extension.text_recognition().unwrap();
        assert_eq!(engine["model"], "glm-ocr:latest");
        assert_eq!(engine["endpoint"], DEFAULT_ENDPOINT);
        assert_eq!(engine["kind"], "local_model");
        assert_eq!(engine["prompt"], "Text Recognition:");
        assert_eq!(engine["profile"], "ocr.local");
        assert!(engine.get("think").is_none());
        assert_eq!(extension.descriptors()[0].reference(), "ocr.local/1");
        assert!(LocalOcrExtension::new(&GLM_OCR, "bad model", DEFAULT_ENDPOINT).is_err());
    }

    #[test]
    fn lighton_is_told_to_transcribe_without_thinking() {
        let extension =
            LocalOcrExtension::new(&LIGHTON_OCR, "maternion/LightOnOCR-3:4b", DEFAULT_ENDPOINT)
                .unwrap();
        assert_eq!(extension.id(), "ocr.lighton");
        let engine = extension.text_recognition().unwrap();
        assert_eq!(engine["model"], "maternion/LightOnOCR-3:4b");
        assert_eq!(engine["extension"], "ocr.lighton/1");
        assert_eq!(engine["profile"], "ocr.lighton");
        assert_eq!(engine["prompt"], "Transcribe the text in this image.");
        assert_eq!(engine["think"], false);
        assert_eq!(extension.descriptors()[0].reference(), "ocr.lighton/1");
        assert!(
            LocalOcrExtension::new(&LIGHTON_OCR, "m", "http://192.168.1.2:11434/api/chat").is_err()
        );
    }

    #[test]
    fn the_host_offers_its_models_without_any_setting() {
        assert_eq!(
            settings(&GLM_OCR, |_| None),
            ("glm-ocr:latest".into(), DEFAULT_ENDPOINT.into())
        );
        for spec in MODELS {
            let (model, endpoint) = settings(spec, |_| Some("  ".into()));
            assert!(LocalOcrExtension::new(spec, &model, &endpoint).is_ok());
        }
        let renamed = settings(&GLM_OCR, |name| {
            (name == GLM_OCR.model_env).then(|| "glm-ocr:bf16".into())
        });
        assert_eq!(renamed.0, "glm-ocr:bf16");
    }

    #[test]
    fn a_contract_chooses_the_engines_and_glm_ocr_is_the_default() {
        assert_eq!(chosen_engines(&json!({})), ["ocr.local/1"]);
        assert_eq!(chosen_engines(&json!({"ocr": []})), ["ocr.local/1"]);
        assert_eq!(
            chosen_engines(&json!({"ocr": ["ocr.lighton/1", "tesseract"]})),
            ["ocr.lighton/1", "tesseract"]
        );
        let offered = [LocalOcrExtension::new(&GLM_OCR, "m", DEFAULT_ENDPOINT)
            .unwrap()
            .text_recognition()
            .unwrap()];
        assert_eq!(
            offered_engine("ocr.local/1", &offered).unwrap(),
            json!({"kind": "local_model", "profile": "ocr.local"})
        );
        assert!(offered_engine("ocr.lighton/1", &offered).is_none());
        assert_eq!(
            offered_engine("tesseract", &[]).unwrap(),
            json!({"kind": "tesseract"})
        );
    }

    #[test]
    fn every_model_has_its_own_manifest_settings_and_profile() {
        let mut seen = std::collections::BTreeSet::new();
        for spec in MODELS {
            let manifest = BuiltinExtensionManifest::parse(spec.manifest).unwrap();
            assert_eq!(manifest.reference(), spec.reference);
            assert_eq!(spec.reference, format!("{}/1", spec.id));
            let settings: Vec<_> = manifest
                .environment
                .iter()
                .map(|s| s.name.as_str())
                .collect();
            assert_eq!(settings, [spec.model_env, spec.endpoint_env]);
            for name in [spec.id, spec.model_env, spec.endpoint_env] {
                assert!(seen.insert(name), "{name} is shared");
            }
        }
        let models = MODELS
            .into_iter()
            .map(|spec| {
                LocalOcrExtension::new(spec, "m:1", DEFAULT_ENDPOINT)
                    .unwrap()
                    .text_recognition()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(profile_ids(&models), ["ocr.local", "ocr.lighton"]);
    }
}
