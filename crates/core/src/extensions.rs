//! Extension groups are kernel-provided capabilities that only some domains need.
//! A domain package binds its own handlers to the hooks a group declares.
use crate::{Result, ports, ports::DomainReader};
use devdesk_domain::{
    ChangeRequestCreation, ChangeRequestParams, TestRunner, VerificationDiscovery,
    WorkspaceSlotKind, err, require,
};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hook {
    pub name: &'static str,
    /// The kernel input a handler bound to this hook declares.
    pub core: Option<&'static str>,
}

/// Where the value of a provided workflow input comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvidedSource {
    /// The test configuration selected for the project the workflow runs in.
    VerificationConfiguration,
}

/// A workflow input an extension group fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProvidedInput {
    pub name: &'static str,
    pub source: ProvidedSource,
}

use crate::handler_registry::{
    ExtensionDescriptor, registered_group_for_hook, registered_group_for_resource,
};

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
pub fn input_provider(group: &str, input: &str) -> Option<ProvidedSource> {
    crate::handler_registry::registered_input_provider(group, input)
}

/// The group a kernel input belongs to; `None` for a kernel-wide input.
pub fn group_of_core_input(input: &str) -> Option<ExtensionDescriptor> {
    crate::handler_registry::registered_group_of_core_input(input)
}

/// The branch a package names for a workspace slot of `owner`; `None` when it binds no policy.
pub(crate) fn worktree_branch(
    domain: &Arc<dyn DomainReader>,
    project: &str,
    owner: &str,
    kind: WorkspaceSlotKind,
) -> Result<Option<String>> {
    let Some(group) = registered_group_for_hook("worktree_branch") else {
        return Ok(None);
    };
    let Some(value) = domain.hook(
        project,
        &group,
        "worktree_branch",
        json!({"owner": owner, "kind": kind}),
    )?
    else {
        return Ok(None);
    };
    require(
        value["owner"] == owner && value["kind"] == json!(kind),
        "领域策略改变了工作副本归属",
    )?;
    value["branch"]
        .as_str()
        .filter(|branch| {
            !branch.is_empty()
                && branch.len() <= 240
                && !branch.starts_with('-')
                && !branch.chars().any(char::is_control)
        })
        .map(|branch| Some(branch.to_owned()))
        .ok_or_else(|| err("invalid_domain_package", "领域策略返回了无效的分支"))
}

/// The title and body a package writes for a delivery publication; `None` when it binds no policy.
pub(crate) fn pull_request_creation(
    domain: &Arc<dyn DomainReader>,
    request: &ChangeRequestParams,
) -> Result<Option<ChangeRequestCreation>> {
    let Some(group) = registered_group_for_hook("pull_request_creation") else {
        return Ok(None);
    };
    let Some(value) = domain.hook(
        &request.project,
        &group,
        "pull_request_creation",
        json!({"request": request, "marker": request.marker()}),
    )?
    else {
        return Ok(None);
    };
    let creation: ChangeRequestCreation =
        serde_json::from_value(value).map_err(|error| err("domain_contract", error.to_string()))?;
    creation.validate(request)?;
    Ok(Some(creation))
}

/// The reporter a package publishes for a test runner; `None` when it publishes none.
pub(crate) fn test_reporter(
    domain: &Arc<dyn DomainReader>,
    project: &str,
    runner: &TestRunner,
) -> Result<Option<ports::TestReporter>> {
    let Some(group) = registered_group_for_resource("reporters") else {
        return Ok(None);
    };
    let key = json!(runner);
    Ok(domain
        .resource(project, &group, "reporters", key.as_str().unwrap_or(""))?
        .map(|(digest, content)| ports::TestReporter { digest, content }))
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

/// The test entries a package recognizes in a tracked snapshot; `None` when it binds no policy.
pub(crate) fn project_test_discovery(
    domain: &Arc<dyn DomainReader>,
    git: &dyn ports::Git,
    project: &str,
    mainline: &str,
) -> Result<Option<VerificationDiscovery>> {
    let Some(group) = registered_group_for_hook("test_discovery") else {
        return Ok(None);
    };
    let Some((path, revision)) = git.registered_revision(project, mainline)? else {
        return Ok(domain
            .has_hook(project, &group, "test_discovery")?
            .then(VerificationDiscovery::default));
    };
    let Some(value) = domain.hook(
        project,
        &group,
        "test_discovery",
        json!({"path": path, "revision": revision}),
    )?
    else {
        return Ok(None);
    };
    let result: VerificationDiscovery =
        serde_json::from_value(value).map_err(|error| err("domain_contract", error.to_string()))?;
    require(
        result.revision.as_deref() == Some(revision.as_str()),
        "测试入口改变了原 Git 修订",
    )?;
    result.configuration.validate()?;
    Ok(Some(result))
}
