//! What a free-form agent_auto plan may name as a Tool or child Workflow node.
//!
//! The planner composes nodes freely, but the kernel executes Tool nodes itself, so the
//! reachable set is bounded: tools and child workflows the selected base workflow already
//! uses, plus data-plane tools. Controller / administration tools stay out of reach unless
//! the base workflow itself runs them.
use crate::*;
use std::collections::BTreeSet;

/// Management-plane tool namespaces. A plan node must not drive workflows, configuration,
/// packages or agents of the platform unless the base workflow already does so.
const MANAGEMENT_TOOL_PREFIXES: [&str; 6] = [
    "workflow.",
    "configuration.",
    "package.",
    "query.",
    "agent.",
    "harness.",
];

/// Tool and child-workflow references used by the executors of the base workflow.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct BaseExecutors {
    pub tools: BTreeSet<Id>,
    pub workflows: BTreeSet<Id>,
}

pub(crate) fn base_executors(doc: Option<&WorkflowDefinition>) -> BaseExecutors {
    let mut found = BaseExecutors::default();
    for step in doc.into_iter().flat_map(|d| &d.steps) {
        match &step.executor {
            StepExecutor::Tool { tool_ref, .. } => {
                found.tools.insert(tool_ref.clone());
            }
            StepExecutor::Workflow { workflow_ref, .. } => {
                found.workflows.insert(workflow_ref.clone());
            }
            StepExecutor::Agent { .. } | StepExecutor::Control => {}
        }
    }
    found
}

/// A kernel-executed tool (platform or domain) a plan node may reference.
pub(crate) fn plan_tool_allowed(
    tool_id: &str,
    qualified_name: Option<&str>,
    base: &BaseExecutors,
) -> bool {
    base.tools.contains(tool_id)
        || !qualified_name.is_some_and(|name| {
            MANAGEMENT_TOOL_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
}

/// A child workflow a plan node may reference: only those the base workflow already delegates to.
pub(crate) fn plan_workflow_allowed(workflow_id: &str, base: &BaseExecutors) -> bool {
    base.workflows.contains(workflow_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn management_tools_are_not_plan_reachable_by_default() {
        let base = BaseExecutors::default();
        for name in [
            "workflow.cancel",
            "workflow.step.dispatch",
            "configuration.change.apply",
            "package.release",
            "query.workflow_delegation",
            "agent.message",
        ] {
            assert!(!plan_tool_allowed("any:1", Some(name), &base), "{name}");
        }
    }

    #[test]
    fn data_plane_tools_stay_reachable() {
        let base = BaseExecutors::default();
        for name in [
            "workspace.current",
            "workspace.checkpoint",
            "git.delivery.merge",
            "tests.run",
            "material.process",
            "entities.create",
            "project.records.list",
            "spec.lint",
        ] {
            assert!(plan_tool_allowed("any:1", Some(name), &base), "{name}");
        }
        assert!(plan_tool_allowed("domain-tool:2", None, &base));
    }

    #[test]
    fn a_management_tool_the_base_workflow_runs_stays_reachable() {
        let base = BaseExecutors {
            tools: BTreeSet::from(["builtin-tool-package-release:1".to_owned()]),
            ..Default::default()
        };
        assert!(plan_tool_allowed(
            "builtin-tool-package-release:1",
            Some("package.release"),
            &base
        ));
        assert!(!plan_tool_allowed(
            "builtin-tool-package-prepare:2",
            Some("package.prepare"),
            &base
        ));
    }

    #[test]
    fn only_child_workflows_of_the_base_are_reachable() {
        let base = BaseExecutors {
            workflows: BTreeSet::from(["task-development:18".to_owned()]),
            ..Default::default()
        };
        assert!(plan_workflow_allowed("task-development:18", &base));
        assert!(!plan_workflow_allowed("feature-development:22", &base));
        assert!(!plan_workflow_allowed(
            "task-development:18",
            &BaseExecutors::default()
        ));
    }

    #[test]
    fn no_base_workflow_means_no_base_executors() {
        assert_eq!(base_executors(None), BaseExecutors::default());
    }
}
