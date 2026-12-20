//! Built-in local text-recognition extension (`ocr.local/1`).
//!
//! Offers a local OCR model service (for example GLM-OCR served by Ollama on
//! loopback) to the platform's material processing. The L0 `recognize`
//! operation tries it first in the `local` chain and keeps Apple Vision and
//! Tesseract as fallbacks; a package that must have it declares
//! `requires.extensions: ["ocr.local/1"]`.
//!
//! The Host enables it with `DEVDESK_LOCAL_OCR_MODEL` (for example
//! `glm-ocr:latest`) and optionally `DEVDESK_LOCAL_OCR_ENDPOINT` (default
//! `http://127.0.0.1:11434/api/chat`). Only loopback endpoints are accepted, so
//! crops of sealed materials never leave the machine through this extension.
use devdesk_core::{ExtensionDescriptor, PlatformExtension};
use devdesk_domain::{Result, err};
use serde_json::{Value, json};
use std::sync::Arc;

pub const EXTENSION_ID: &str = "ocr.local";
pub const EXTENSION_REF: &str = "ocr.local/1";
pub const MODEL_ENV: &str = "DEVDESK_LOCAL_OCR_MODEL";
pub const ENDPOINT_ENV: &str = "DEVDESK_LOCAL_OCR_ENDPOINT";
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:11434/api/chat";
/// GLM-OCR's task prompt for plain text recognition.
const PROMPT: &str = "Text Recognition:";

pub struct LocalOcrExtension {
    model: String,
    endpoint: String,
}

impl LocalOcrExtension {
    pub fn new(model: &str, endpoint: &str) -> Result<Self> {
        Ok(Self {
            model: valid_model(model)?.to_owned(),
            endpoint: loopback_endpoint(endpoint)?.to_owned(),
        })
    }
}

/// Registers `ocr.local/1` when the Host names a local OCR model. Without the
/// setting nothing is registered and `recognize` keeps its built-in engines.
pub fn register_from_env() -> Result<()> {
    let Ok(model) = std::env::var(MODEL_ENV) else {
        return Ok(());
    };
    let endpoint = std::env::var(ENDPOINT_ENV).unwrap_or_else(|_| DEFAULT_ENDPOINT.into());
    let extension = LocalOcrExtension::new(model.trim(), endpoint.trim())?;
    let _ = devdesk_core::register_platform_extension(Arc::new(extension));
    Ok(())
}

/// The settings an isolated trial Host needs to offer the same local OCR model,
/// so trials recognize with the engine production uses. Nothing else passes.
pub fn trial_env() -> Vec<(&'static str, std::ffi::OsString)> {
    [MODEL_ENV, ENDPOINT_ENV]
        .into_iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (name, value)))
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
        EXTENSION_ID
    }

    fn descriptors(&self) -> Vec<ExtensionDescriptor> {
        vec![ExtensionDescriptor {
            id: EXTENSION_ID.into(),
            version: 1,
            handlers: Vec::new(),
            core_inputs: Vec::new(),
            core_input_selections: Vec::new(),
            hooks: Vec::new(),
            resources: Vec::new(),
            provided_inputs: Vec::new(),
            protected_workspace_paths: Vec::new(),
            privileged: false,
            satisfies: Vec::new(),
        }]
    }

    fn text_recognition(&self) -> Option<Value> {
        Some(json!({
            "kind": "local_model",
            "extension": EXTENSION_REF,
            "provider": "ollama",
            "model": self.model,
            "endpoint": self.endpoint,
            "prompt": PROMPT,
            "deployment": "local",
            "capabilities": ["image-input"],
            "cost_micros": 0,
        }))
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
        let extension = LocalOcrExtension::new("glm-ocr:latest", DEFAULT_ENDPOINT).unwrap();
        let engine = extension.text_recognition().unwrap();
        assert_eq!(engine["model"], "glm-ocr:latest");
        assert_eq!(engine["endpoint"], DEFAULT_ENDPOINT);
        assert_eq!(engine["kind"], "local_model");
        assert_eq!(extension.descriptors()[0].reference(), EXTENSION_REF);
        assert!(LocalOcrExtension::new("bad model", DEFAULT_ENDPOINT).is_err());
    }
}
