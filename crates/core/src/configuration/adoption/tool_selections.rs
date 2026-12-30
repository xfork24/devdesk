//! Tool revisions a kernel behavior accepts, by purpose.
//!
//! Some behavior belongs to particular published revisions of a tool (the render path of
//! `material.process:4`, the managed `package.prepare:2`, the tools of the Agent context
//! protocol v1). Which revisions those are is configuration: the factory catalog's defaults
//! declare them under `tool_selections`, and the adapter that embeds the catalog installs it
//! (`install_configuration_bundle`). Publishing a revision that keeps a behavior means adding
//! it there, not changing code.
//!
//! Reading before the catalog is installed fails with `configuration_required` rather than
//! answering "not selected": every store and factory initialization installs it first.
use crate::*;

/// Whether `reference` is selected for `purpose` in the given catalog defaults.
fn selected_in(defaults: &Value, purpose: &str, reference: &str) -> bool {
    defaults["tool_selections"][purpose]
        .as_array()
        .is_some_and(|revisions| revisions.iter().any(|r| r == reference))
}

/// Whether `reference` is a tool revision the installed factory catalog selects for `purpose`.
/// An unknown purpose selects nothing.
pub fn tool_selected(purpose: &str, reference: Option<&str>) -> Result<bool> {
    let defaults = &crate::templates::bundle()?.defaults;
    Ok(reference.is_some_and(|reference| selected_in(defaults, purpose, reference)))
}

/// The revisions the installed factory catalog selects for `purpose`.
pub fn tool_selection(purpose: &str) -> Result<Vec<Id>> {
    let defaults = &crate::templates::bundle()?.defaults;
    Ok(defaults["tool_selections"][purpose]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(str::to_owned))
        .collect())
}

/// The agent the platform itself uses for `duty`, by its identity without the revision. It is
/// declared under `platform_agents` of the factory catalog and follows no project setting.
pub fn platform_agent(duty: &str) -> Result<Id> {
    let defaults = &crate::templates::bundle()?.defaults;
    defaults["platform_agents"][duty]
        .as_str()
        .and_then(|reference| reference.rsplit_once(':'))
        .map(|(identity, _)| identity.to_owned())
        .ok_or_else(|| {
            err(
                "configuration_required",
                format!("出厂目录没有为 {duty} 指定平台 Agent"),
            )
        })
}

/// The tool definitions selected for `purpose`, decoded from the installed factory catalog.
pub fn selected_tools(purpose: &str) -> Result<Vec<ToolDefinition>> {
    let bundle = crate::templates::bundle()?;
    tool_selection(purpose)?
        .iter()
        .map(|reference| {
            bundle
                .entries
                .iter()
                .find(|record| record.id == *reference && record.r#type == "tool")
                .ok_or_else(|| {
                    err(
                        "invalid_template",
                        format!("出厂目录为 {purpose} 选定的工具 {reference} 不存在"),
                    )
                })?
                .decode()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_purposes_name_published_tool_revisions() {
        let defaults: Value =
            serde_json::from_str(include_str!("../../../../../kernel/core/defaults.json")).unwrap();
        for purpose in [
            "material.process.local_render",
            "material.process.plan_render",
            "package.prepare.managed",
            "package.prepare.holdout",
            "agent_context.v1",
            "spec.lint.workflow_step",
        ] {
            let revisions = defaults["tool_selections"][purpose].as_array().unwrap();
            assert!(!revisions.is_empty(), "{purpose}");
            assert!(
                revisions
                    .iter()
                    .all(|r| r.as_str().is_some_and(|r| r.contains(':'))),
                "{purpose}: {revisions:?}"
            );
        }
        assert!(selected_in(
            &defaults,
            "package.prepare.holdout",
            "builtin-tool-package-prepare:1"
        ));
        assert!(!selected_in(
            &defaults,
            "package.prepare.managed",
            "builtin-tool-package-prepare:1"
        ));
        assert!(!selected_in(
            &defaults,
            "no.such.purpose",
            "builtin-tool-package-prepare:2"
        ));
    }
}
