//! What a domain package asks of the kernel, and what this Host answers.
use crate::{handler_registry, rpc_contracts};
use devdesk_domain::{ImprovementAsset, ImprovementCapability, Result, err};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap, sync::OnceLock};

pub const PACKAGE_FORMAT: u32 = 2;
pub const DOMAIN_PROTOCOL: u32 = 3;

/// The Host-wide improvement capability compiled into the detailed catalog.
pub fn agent_improvement_descriptor() -> Result<&'static ImprovementCapability> {
    static DESCRIPTOR: OnceLock<Result<ImprovementCapability>> = OnceLock::new();
    DESCRIPTOR
        .get_or_init(|| {
            let descriptor: ImprovementCapability =
                serde_json::from_slice(include_bytes!("agent_improvement.json"))
                    .map_err(|error| {
                        err("internal", format!("Invalid agent_improvement.json: {error}"))
                    })?;
            let targets = &descriptor.targets;
            if descriptor.schema_version != 1
                || ![
                    ImprovementAsset::Workflow,
                    ImprovementAsset::Skill,
                    ImprovementAsset::Platform,
                ]
                .iter()
                .all(|target| targets.contains(target))
                || targets
                    .iter()
                    .enumerate()
                    .any(|(index, target)| targets[..index].contains(target))
            {
                return Err(err(
                    "internal",
                    "Invalid agent_improvement.json: expected version 1 and unique supported targets",
                ));
            }
            Ok(descriptor)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The kernel surface a package depends on. Its build tool derives the lists from the package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requires {
    /// The lowest Host version the package runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handlers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rpc: Vec<String>,
}

/// What one extension group provides on this Host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExtensionCapabilities {
    pub id: Cow<'static, str>,
    pub version: u32,
    /// Platform tool handlers only a package requiring this group may call.
    pub handlers: Vec<Cow<'static, str>>,
    /// Kernel inputs only such a package may declare for its handlers.
    pub core_inputs: Vec<Cow<'static, str>>,
    pub hooks: Vec<Cow<'static, str>>,
    /// Workflow inputs a workflow may declare this group the provider of.
    pub provided_inputs: Vec<Cow<'static, str>>,
}

impl ExtensionCapabilities {
    /// The name a package writes in `requires.extensions`.
    pub fn reference(&self) -> String {
        format!("{}/{}", self.id, self.version)
    }
}

/// The surface this Host provides: the answer to every entry of [Requires].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub host_version: String,
    pub package_format: u32,
    pub domain_protocol: u32,
    pub platform_handlers: Vec<Cow<'static, str>>,
    /// Kernel inputs available to every package.
    pub core_inputs: Vec<Cow<'static, str>>,
    pub extensions: Vec<ExtensionCapabilities>,
    pub rpc: Vec<String>,
}

/// Versioned description of the assembled Host. Availability here does not
/// grant permission to a package, project or session.
#[derive(Serialize)]
pub struct CapabilityDiscovery {
    schema_version: u32,
    handlers: BTreeMap<Cow<'static, str>, HandlerDiscovery>,
    rpc: BTreeMap<String, RpcDiscovery>,
}

#[derive(Serialize)]
struct HandlerDiscovery {
    layer: &'static str,
    extension: Option<String>,
    read_only_agent_call: bool,
    requires_network: bool,
    requires_runtime_lease: bool,
    reconciliation: handler_registry::ReconciliationKind,
}

#[derive(Serialize)]
struct RpcDiscovery {
    layer: &'static str,
    extension: Option<String>,
    access: Option<rpc_contracts::Access>,
    scope: Option<String>,
    precondition: Option<String>,
}

impl Capabilities {
    pub fn current() -> Self {
        let registry = handler_registry::read_global();
        Self::from_registry(&registry, &rpc_contracts::inventory())
    }

    pub fn current_with_discovery() -> (Self, CapabilityDiscovery) {
        let registry = handler_registry::read_global();
        let contracts = rpc_contracts::inventory();
        let capabilities = Self::from_registry(&registry, &contracts);
        let handlers = capabilities
            .platform_handlers
            .iter()
            .filter_map(|name| {
                let semantics = registry.handler_semantics(name)?;
                let extension = registry
                    .group_of_handler(name)
                    .map(|group| group.reference());
                Some((
                    name.clone(),
                    HandlerDiscovery {
                        layer: if extension.is_some() { "L1" } else { "L0" },
                        extension,
                        read_only_agent_call: semantics.read_only_agent_call,
                        requires_network: semantics.requires_network,
                        requires_runtime_lease: semantics.requires_runtime_lease,
                        reconciliation: semantics.reconciliation,
                    },
                ))
            })
            .collect();
        let rpc = capabilities
            .rpc
            .iter()
            .map(|method| {
                let contract = contracts.get(method);
                (
                    method.clone(),
                    RpcDiscovery {
                        layer: if rpc_contracts::kernel_inventory().contains_key(method) {
                            "L0"
                        } else {
                            "L1"
                        },
                        extension: registry.rpc_extension(method).map(str::to_owned),
                        access: contract.map(|entry| entry.access),
                        scope: contract.map(|entry| entry.scope.clone()),
                        precondition: contract.map(|entry| entry.precondition.clone()),
                    },
                )
            })
            .collect();
        (
            capabilities,
            CapabilityDiscovery {
                schema_version: 1,
                handlers,
                rpc,
            },
        )
    }

    fn from_registry(
        registry: &handler_registry::PlatformRegistry,
        contracts: &BTreeMap<String, rpc_contracts::MethodContract>,
    ) -> Self {
        Self {
            host_version: env!("CARGO_PKG_VERSION").into(),
            package_format: PACKAGE_FORMAT,
            domain_protocol: DOMAIN_PROTOCOL,
            platform_handlers: registry.handler_names(),
            core_inputs: registry.core_inputs().to_vec(),
            extensions: registry
                .extensions()
                .iter()
                .map(|group| ExtensionCapabilities {
                    id: group.id.clone(),
                    version: group.version,
                    handlers: group.handler_names(),
                    core_inputs: group.core_inputs.clone(),
                    hooks: group.hooks.iter().map(|hook| hook.name.clone()).collect(),
                    provided_inputs: group
                        .provided_inputs
                        .iter()
                        .map(|input| input.name.clone())
                        .collect(),
                })
                .collect(),
            rpc: contracts
                .keys()
                .cloned()
                .chain(registry.extension_rpcs().cloned())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
        }
    }

    /// The package is written for the format and protocol this Host speaks.
    pub fn admit(&self, format: u32, protocol: u32) -> Result<()> {
        if format != self.package_format || protocol != self.domain_protocol {
            return Err(err(
                "domain_protocol_unsupported",
                format!(
                    "领域包使用格式 {format}、协议 {protocol}；本 Host 只接受格式 {}、协议 {}",
                    self.package_format, self.domain_protocol
                ),
            ));
        }
        Ok(())
    }

    /// Every entry of `requires` exists on this Host. Each failure names what is missing.
    pub fn negotiate(&self, requires: &Requires) -> Result<()> {
        if let Some(minimum) = &requires.host
            && !version_at_least(&self.host_version, minimum)?
        {
            return Err(err(
                "host_version_unsupported",
                format!(
                    "领域包要求 Host 版本不低于 {minimum}；本 Host 是 {}",
                    self.host_version
                ),
            ));
        }
        let absent = missing(&requires.handlers, &self.platform_handlers);
        if !absent.is_empty() {
            return Err(err(
                "handler_unsupported",
                format!("本 Host 没有这些平台处理器：{}", absent.join("、")),
            ));
        }
        let absent = missing(
            &requires.extensions,
            &self
                .extensions
                .iter()
                .map(ExtensionCapabilities::reference)
                .collect::<Vec<_>>(),
        );
        if !absent.is_empty() {
            return Err(err(
                "extension_unavailable",
                format!("本 Host 没有这些扩展组：{}", absent.join("、")),
            ));
        }
        let absent = missing(&requires.rpc, &self.rpc);
        if !absent.is_empty() {
            return Err(err(
                "rpc_unsupported",
                format!("本 Host 没有这些 RPC：{}", absent.join("、")),
            ));
        }
        Ok(())
    }
}

/// The required names the Host does not provide.
fn missing(required: &[String], provided: &[impl AsRef<str>]) -> Vec<String> {
    required
        .iter()
        .filter(|name| {
            !provided
                .iter()
                .any(|provided| provided.as_ref() == name.as_str())
        })
        .cloned()
        .collect()
}

/// Numeric `major.minor.patch` comparison. A pre-release or build suffix is not compared;
/// a version that is not three numbers at most cannot be negotiated.
fn version_at_least(actual: &str, minimum: &str) -> Result<bool> {
    let numbers = |version: &str| {
        let mut parts = [0u64; 3];
        let core = version.split(['-', '+']).next().unwrap_or_default();
        if core.split('.').count() > 3 {
            return Err(err(
                "host_version_unsupported",
                format!("无法比较 Host 版本 {version}"),
            ));
        }
        for (slot, part) in parts.iter_mut().zip(core.split('.')) {
            *slot = part.parse().map_err(|_| {
                err(
                    "host_version_unsupported",
                    format!("无法比较 Host 版本 {version}"),
                )
            })?;
        }
        Ok(parts)
    };
    Ok(numbers(actual)? >= numbers(minimum)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically_up_to_the_patch_component() {
        for (actual, minimum) in [
            ("0.6.0", "0.6.0"),
            ("0.6.1", "0.6.0"),
            ("0.7.0", "0.6.9"),
            ("1.0.0", "0.99.99"),
            ("0.6", "0.6.0"),
        ] {
            assert!(
                version_at_least(actual, minimum).unwrap(),
                "{actual} >= {minimum}"
            );
        }
        for (actual, minimum) in [("0.10.0", "0.9.0"), ("10.0.0", "9.0.0")] {
            assert!(
                version_at_least(actual, minimum).unwrap(),
                "{actual} >= {minimum}"
            );
        }
        for (actual, minimum) in [("0.5.9", "0.6.0"), ("0.6.0", "0.6.1"), ("0.9.0", "0.10.0")] {
            assert!(
                !version_at_least(actual, minimum).unwrap(),
                "{actual} < {minimum}"
            );
        }
        assert!(version_at_least("dev", "0.6.0").is_err());
        assert!(version_at_least("0.6.0", "next").is_err());
    }

    #[test]
    fn negotiation_names_what_the_host_lacks() {
        let capabilities = Capabilities::current();
        capabilities.admit(PACKAGE_FORMAT, DOMAIN_PROTOCOL).unwrap();
        assert_eq!(
            capabilities
                .admit(PACKAGE_FORMAT - 1, DOMAIN_PROTOCOL)
                .unwrap_err()
                .code,
            "domain_protocol_unsupported"
        );
        capabilities.negotiate(&Requires::default()).unwrap();
        let requires = Requires {
            host: Some("0.0.1".into()),
            handlers: vec![capabilities.platform_handlers[0].to_string()],
            extensions: capabilities
                .extensions
                .iter()
                .map(ExtensionCapabilities::reference)
                .collect(),
            rpc: vec![capabilities.rpc[0].clone()],
        };
        capabilities.negotiate(&requires).unwrap();
        // Dynamic extension registration publishes handlers, core inputs, hooks and provided inputs.
        let _ = crate::register_extension(crate::ExtensionDescriptor {
            id: "sample.ext".into(),
            version: 1,
            handlers: vec![crate::RegisteredHandler {
                name: "sample.ext.op".into(),
                semantics: crate::ToolSemantics::standard(),
            }],
            core_inputs: vec!["sample.ext.snapshot".into()],
            core_input_selections: vec!["sample.ext.snapshot".into()],
            hooks: vec![crate::extensions::Hook {
                name: "sample_hook".into(),
                core: Some("sample.ext.snapshot".into()),
            }],
            resources: vec![],
            provided_inputs: vec![crate::extensions::ProvidedInput {
                name: "sample_config".into(),
                source: "sample_provider".into(),
            }],
            protected_workspace_paths: vec![],
            privileged: false,
        });
        let capabilities = Capabilities::current();
        let ext = capabilities
            .extensions
            .iter()
            .find(|group| group.id == "sample.ext")
            .unwrap();
        assert_eq!(ext.reference(), "sample.ext/1");
        assert!(ext.handlers.iter().any(|value| value == "sample.ext.op"));
        assert!(
            ext.core_inputs
                .iter()
                .any(|value| value == "sample.ext.snapshot")
        );
        assert!(ext.hooks.iter().any(|value| value == "sample_hook"));
        assert_eq!(ext.provided_inputs, ["sample_config"]);
        let too_new = Requires {
            host: Some("999.0.0".into()),
            ..Default::default()
        };
        assert_eq!(
            capabilities.negotiate(&too_new).unwrap_err().code,
            "host_version_unsupported"
        );
        let handler = Requires {
            handlers: vec!["workflow.teleport".into()],
            ..Default::default()
        };
        assert_eq!(
            capabilities.negotiate(&handler).unwrap_err().code,
            "handler_unsupported"
        );
        let group = Requires {
            extensions: vec!["engineering.git/9".into()],
            ..Default::default()
        };
        assert_eq!(
            capabilities.negotiate(&group).unwrap_err().code,
            "extension_unavailable"
        );
        let rpc = Requires {
            rpc: vec!["query.nowhere".to_owned()],
            ..Default::default()
        };
        assert_eq!(
            capabilities.negotiate(&rpc).unwrap_err().code,
            "rpc_unsupported"
        );
    }
}
