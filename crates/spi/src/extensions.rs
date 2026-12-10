//! Extension groups are kernel-provided capabilities that only some domains need.
//! A domain package binds its own handlers to the hooks a group declares.
use crate::handler_registry::ExtensionDescriptor;
use devdesk_domain::{Result, err};
use serde_json::Value;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hook {
    pub name: Cow<'static, str>,
    /// The kernel input a handler bound to this hook declares.
    pub core: Option<Cow<'static, str>>,
}

/// A workflow input an extension group fills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvidedInput {
    pub name: Cow<'static, str>,
    /// Extension-defined provider key (for example `"external_provider_config"`).
    pub source: Cow<'static, str>,
}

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
pub fn input_provider(group: &str, input: &str) -> Option<Cow<'static, str>> {
    crate::handler_registry::registered_input_provider(group, input)
}

/// The group a kernel input belongs to; `None` for a kernel-wide input.
pub fn group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    crate::handler_registry::registered_group_of_core_input(input)
}
