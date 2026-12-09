//! Extension groups are kernel-provided capabilities that only some domains need.
//! A domain package binds its own handlers to the hooks a group declares.
use crate::{Result, ports::DomainReader};
use devdesk_domain::{err, require};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hook {
    pub name: &'static str,
    /// The kernel input a handler bound to this hook declares.
    pub core: Option<&'static str>,
}

/// A workflow input an extension group fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvidedInput {
    pub name: &'static str,
    /// Extension-defined provider key (for example `"verification_configuration"`).
    pub source: &'static str,
}

use crate::handler_registry::{ExtensionDescriptor, registered_group_for_resource};

pub fn extension_group(reference: &str) -> Option<ExtensionDescriptor> {
    crate::handler_registry::registered_extension_group(reference)
}

/// Whether a kernel input of this name exists on this Host.
pub fn core_input_known(input: &str) -> bool {
    crate::handler_registry::registered_core_input_known(input)
}

/// The group providing a platform tool handler; `None` for a kernel-wide handler.
pub fn group_of_handler(handler: &str) -> Option<ExtensionDescriptor> {
    crate::handler_registry::registered_group_of_handler(handler)
}

/// Project connection fields for a repository-backed workspace extension.
pub fn git_connection(connection: &Value) -> Result<(String, String)> {
    let field = |name: &str, missing: &str| {
        connection[name]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| err("domain_contract", missing))
    };
    Ok((
        field("repository", "连接缺少仓库")?,
        field("mainline", "连接缺少目标分支")?,
    ))
}

/// How the group fills a workflow input it is declared to provide.
pub fn input_provider(group: &str, input: &str) -> Option<&'static str> {
    crate::handler_registry::registered_input_provider(group, input)
}

/// The group a kernel input belongs to; `None` for a kernel-wide input.
pub fn group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    crate::handler_registry::registered_group_of_core_input(input)
}

/// Supplemental instructions for the author of the frozen independent test recipe.
pub(crate) fn test_authoring_guidance(
    domain: &Arc<dyn DomainReader>,
    project: &str,
) -> Result<Option<(String, String)>> {
    let Some(group) = registered_group_for_resource("authoring_guidance") else {
        return Ok(None);
    };
    let guidance = domain.resource(project, &group, "authoring_guidance", "independent_red")?;
    if let Some((_, content)) = &guidance {
        require(
            !content.trim().is_empty() && content.len() <= 8192,
            "独立测试自检说明为空或超过内容预算",
        )?;
    }
    Ok(guidance)
}
