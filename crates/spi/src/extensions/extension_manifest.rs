//! Manifests of the built-in L1 extensions (`kernel/<extension>/extension.json`).
//!
//! A built-in extension declares its identity, the capabilities it needs and the kernel inputs,
//! hooks and resources it contributes in JSON, like a signed external extension does; only the
//! handlers come from code, as the registrations the extension crate collects next to its
//! implementations. The identity rules are shared with external manifests
//! ([`validate_extension_identity`]), so both loading paths accept the same ids and versions.
use crate::extensions::{Hook, ProvidedInput};
use crate::handler_registry::{ExtensionDescriptor, HandlerRegistration};
use devdesk_domain::{Result, err, require};
use serde::Deserialize;
use std::{borrow::Cow, collections::BTreeSet};

/// The manifest format both built-in and external extensions use.
pub const EXTENSION_MANIFEST_FORMAT: u32 = 1;

fn is_ident(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && value.as_bytes()[0].is_ascii_alphanumeric()
}

/// Id, version and compatible versions, as every extension manifest must declare them.
pub fn validate_extension_identity(id: &str, version: u32, satisfies: &[u32]) -> Result<()> {
    require(is_ident(id) && version >= 1, "扩展 id 或 version 无效")?;
    require(
        satisfies.len() <= 8
            && satisfies.iter().all(|older| (1..version).contains(older))
            && satisfies.iter().collect::<BTreeSet<_>>().len() == satisfies.len(),
        "扩展声明的兼容版本须互不相同，且低于本版本",
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestHook {
    pub name: String,
    #[serde(default)]
    pub core: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestProvidedInput {
    pub name: String,
    pub source: String,
}

/// A Host setting the extension reads, documented for operators.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSetting {
    pub name: String,
    pub description: String,
    /// Without it the extension is not registered at all.
    #[serde(default)]
    pub enables: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinExtensionManifest {
    pub format: u32,
    pub id: String,
    pub version: u32,
    pub description: String,
    /// The extension grants privileged Host capabilities (source control, Docker, external
    /// execution), so install-time permission review flags it.
    #[serde(default)]
    pub privileged: bool,
    /// Some handler may use the network. Required when any registered handler may.
    #[serde(default)]
    pub requires_network: bool,
    /// Some handler runs containers.
    #[serde(default)]
    pub requires_docker: bool,
    #[serde(default)]
    pub environment: Vec<EnvironmentSetting>,
    #[serde(default)]
    pub core_inputs: Vec<String>,
    #[serde(default)]
    pub core_input_selections: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<ManifestHook>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub provided_inputs: Vec<ManifestProvidedInput>,
    #[serde(default)]
    pub protected_workspace_paths: Vec<String>,
    #[serde(default)]
    pub satisfies: Vec<u32>,
}

impl BuiltinExtensionManifest {
    /// Parses and validates an embedded manifest.
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|e| err("invalid_configuration", format!("内置扩展清单无效：{e}")))?;
        require(
            manifest.format == EXTENSION_MANIFEST_FORMAT,
            "内置扩展清单格式版本不受支持（仅支持 format=1）",
        )?;
        validate_extension_identity(&manifest.id, manifest.version, &manifest.satisfies)?;
        require(
            !manifest.description.trim().is_empty(),
            "内置扩展清单需要说明",
        )?;
        require(
            manifest
                .core_input_selections
                .iter()
                .all(|input| manifest.core_inputs.contains(input)),
            "内置扩展只能为自己声明的内核输入要求选择",
        )?;
        Ok(manifest)
    }

    /// The descriptor of a manifest compiled into the Host together with its handlers. Both
    /// are build inputs, and a unit test of each extension checks them, so a failure here is
    /// a build defect rather than a runtime condition.
    pub fn embedded_descriptor(
        text: &str,
        handlers: &[HandlerRegistration],
    ) -> ExtensionDescriptor {
        Self::parse(text)
            .and_then(|manifest| manifest.descriptor(handlers))
            .unwrap_or_else(|error| panic!("内置扩展清单与处理器注册不一致：{}", error.message))
    }

    pub fn reference(&self) -> String {
        format!("{}/{}", self.id, self.version)
    }

    /// The descriptor the registry receives: this manifest plus the handlers the extension
    /// registered next to their code. Rejects a manifest that hides a handler's network use
    /// and a verifier that belongs to another group.
    pub fn descriptor(&self, handlers: &[HandlerRegistration]) -> Result<ExtensionDescriptor> {
        let reference = self.reference();
        for handler in handlers {
            require(
                handler.contract.is_consistent(),
                format!("处理器 {} 的实现契约自相矛盾", handler.id),
            )?;
            require(
                self.requires_network || !handler.contract.semantics.requires_network,
                format!(
                    "扩展 {reference} 的处理器 {} 可能联网，清单必须声明 requires_network",
                    handler.id
                ),
            )?;
        }
        let owned = |items: &[String]| -> Vec<Cow<'static, str>> {
            items.iter().cloned().map(Cow::Owned).collect()
        };
        Ok(ExtensionDescriptor {
            id: Cow::Owned(self.id.clone()),
            version: self.version,
            handlers: handlers
                .iter()
                .map(HandlerRegistration::registered)
                .collect(),
            core_inputs: owned(&self.core_inputs),
            core_input_selections: owned(&self.core_input_selections),
            hooks: self
                .hooks
                .iter()
                .map(|hook| Hook {
                    name: Cow::Owned(hook.name.clone()),
                    core: hook.core.clone().map(Cow::Owned),
                })
                .collect(),
            resources: owned(&self.resources),
            provided_inputs: self
                .provided_inputs
                .iter()
                .map(|input| ProvidedInput {
                    name: Cow::Owned(input.name.clone()),
                    source: Cow::Owned(input.source.clone()),
                })
                .collect(),
            protected_workspace_paths: owned(&self.protected_workspace_paths),
            privileged: self.privileged,
            satisfies: self.satisfies.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler_registry::{HandlerContract, ToolCategory, ToolSemantics};

    crate::handler_registrations! {
        const NETWORKED = [
            "sample.fetch" => HandlerContract::external(&[ToolCategory::DataPlane]).with(
                ToolSemantics { requires_network: true, ..ToolSemantics::standard() }
            ),
        ];
    }

    #[test]
    fn a_manifest_must_declare_the_network_its_handlers_may_use() {
        let quiet = BuiltinExtensionManifest::parse(
            r#"{"format":1,"id":"sample.ext","version":1,"description":"sample"}"#,
        )
        .unwrap();
        let error = quiet.descriptor(NETWORKED).unwrap_err();
        assert!(
            error.message.contains("requires_network"),
            "{}",
            error.message
        );
        let open = BuiltinExtensionManifest::parse(
            r#"{"format":1,"id":"sample.ext","version":1,"description":"sample","requires_network":true}"#,
        )
        .unwrap();
        let descriptor = open.descriptor(NETWORKED).unwrap();
        assert_eq!(descriptor.reference(), "sample.ext/1");
        assert_eq!(descriptor.handler_names(), ["sample.fetch"]);
        assert!(
            BuiltinExtensionManifest::parse(
                r#"{"format":1,"id":"sample.ext","version":2,"description":"s","satisfies":[2]}"#
            )
            .is_err()
        );
    }
}
