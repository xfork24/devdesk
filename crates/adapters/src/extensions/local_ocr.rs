//! Built-in local text-recognition extensions (`ocr.local/1`, `ocr.lighton/1`).
//!
//! Each offers one local OCR model service on loopback to the platform's
//! material processing:
//!
//! - `ocr.local/1`: GLM-OCR (0.9B), `DEVDESK_LOCAL_OCR_MODEL` (for example
//!   `glm-ocr:latest`), prompted with `Text Recognition:`.
//! - `ocr.lighton/1`: LightOnOCR-3, `DEVDESK_LIGHTON_OCR_MODEL` (for example
//!   `maternion/LightOnOCR-3:4b`), told to transcribe, with thinking turned off.
//!
//! The L0 `recognize` operation tries the enabled models first in the `local`
//! chain, in this order, and keeps Apple Vision and Tesseract as fallbacks.
//! Each extension also offers a profile of its own id that uses only its model.
//! A package that must have one declares `requires.extensions: ["<ref>"]`.
//!
//! Each model has an optional endpoint setting (default
//! `http://127.0.0.1:11434/api/chat`). Only loopback endpoints are accepted, so
//! crops of sealed materials never leave the machine through these extensions.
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
    model_env: "DEVDESK_LIGHTON_OCR_MODEL",
    endpoint_env: "DEVDESK_LIGHTON_OCR_ENDPOINT",
    prompt: "Transcribe the text in this image.",
    think: Some(false),
};

/// Built-in local OCR extensions, in the order the `local` chain tries them.
pub const MODELS: [&LocalOcrModel; 2] = [&GLM_OCR, &LIGHTON_OCR];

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

/// Registers each local OCR extension whose model the Host names. Without the
/// setting nothing is registered for it and `recognize` keeps its other engines.
/// One invalid setting does not keep the other extension from registering; the
/// rejected ones are returned with the reason.
pub fn register_from_env() -> Vec<(&'static str, devdesk_domain::Error)> {
    MODELS
        .into_iter()
        .filter_map(|spec| {
            let model = std::env::var(spec.model_env).ok()?;
            let endpoint =
                std::env::var(spec.endpoint_env).unwrap_or_else(|_| DEFAULT_ENDPOINT.into());
            match LocalOcrExtension::new(spec, model.trim(), endpoint.trim()) {
                Ok(extension) => {
                    let _ = devdesk_core::register_platform_extension(Arc::new(extension));
                    None
                }
                Err(error) => Some((spec.reference, error)),
            }
        })
        .collect()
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
