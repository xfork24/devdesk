//! Pure domain rules, source contracts and validation. No I/O, no unsafe.
#![forbid(unsafe_code)]
#[path = "execution/service_step.rs"]
mod service_step;
pub use service_step::*;
#[path = "configuration/standards.rs"]
mod standards;
pub use standards::*;
#[path = "configuration/agent_rsi.rs"]
mod agent_rsi;
#[path = "configuration/source.rs"]
mod source;
pub use agent_rsi::*;
#[path = "agents/experience.rs"]
mod agent_experience;
pub use agent_experience::*;
#[path = "agents/lesson.rs"]
mod agent_lesson;
pub use agent_lesson::*;
pub use source::*;
#[path = "execution/integrations.rs"]
mod integrations;
pub use integrations::*;
#[path = "configuration/configuration.rs"]
mod configuration;
pub use configuration::*;
#[path = "workflow/improvement.rs"]
mod improvement;
#[path = "workflow/improvement_data.rs"]
mod improvement_data;
pub use improvement_data::ImprovementRequestData;
#[path = "workflow/improvement_meta.rs"]
mod improvement_meta;
pub use improvement_meta::*;
#[path = "workflow/paired_evaluation.rs"]
mod paired_evaluation;
pub use paired_evaluation::*;
#[path = "workflow/orchestration.rs"]
mod orchestration;
#[path = "configuration/template_catalog.rs"]
mod template_catalog;
mod workflow;
pub use improvement::*;
#[path = "workflow/workflow_time.rs"]
mod workflow_time;
pub use workflow_time::*;
#[path = "workflow/approval_grant.rs"]
mod approval_grant;
pub use approval_grant::*;
#[path = "workflow/workflow_failure.rs"]
mod workflow_failure;
pub use workflow_failure::*;
#[path = "workflow/workflow_change.rs"]
mod workflow_change;
pub use orchestration::*;
pub use template_catalog::*;
pub use workflow::*;
pub use workflow_change::*;
#[path = "workflow/structural_improvement.rs"]
mod structural_improvement;
pub use structural_improvement::{
    StructuralGrant, StructuralProposal, amendable_tool, appended_arguments,
};
#[path = "delivery/deliverable.rs"]
mod deliverable;
pub use deliverable::*;
mod agent_task;
pub use agent_task::*;
#[path = "permissions/permission.rs"]
mod permission;
pub use permission::*;
mod permission_profile;
pub use permission_profile::*;
#[path = "execution/execution.rs"]
mod execution;
pub use execution::*;
#[path = "execution/provider_limit.rs"]
mod provider_limit;
pub use provider_limit::*;
#[path = "execution/runtime.rs"]
mod runtime;
pub use runtime::*;
mod model_usage;
pub use model_usage::*;
mod model_provider;
pub use model_provider::*;
#[path = "agents/agents.rs"]
mod agents;
pub use agents::*;
mod agent_context;
#[path = "agents/messages.rs"]
mod messages;
pub use agent_context::*;
pub use messages::*;
#[path = "agents/conversation.rs"]
mod conversation;
pub use conversation::*;
#[path = "delivery/artifact.rs"]
mod artifact;
pub use artifact::*;
#[path = "configuration/governance.rs"]
mod governance;
pub use governance::*;
#[path = "configuration/records.rs"]
mod configuration_records;
pub use configuration_records::ConfigurationRecords;
// Pure domain model: no I/O or adapter dependencies.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Id = String;

mod error;
mod records;
pub use error::*;
pub use records::*;

pub fn valid_dag(nodes: &[(String, Vec<String>)]) -> Result<()> {
    topological(nodes).map(|_| ())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topological_preserves_first_ready_input_order_for_every_small_graph() {
        // All directed graphs on four nodes, including cycles and disconnected
        // components, are compared with the original first-ready traversal.
        let edges: Vec<_> = (0..4)
            .flat_map(|from| {
                (0..4)
                    .filter(move |to| from != *to)
                    .map(move |to| (from, to))
            })
            .collect();
        for mask in 0_u32..1 << edges.len() {
            let mut nodes: Vec<_> = (0..4).map(|i| (i.to_string(), Vec::new())).collect();
            for (bit, &(from, to)) in edges.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    nodes[to].1.push(from.to_string());
                }
            }
            let mut expected = Vec::new();
            while let Some((key, _)) = nodes.iter().find(|(key, deps)| {
                !expected.contains(key) && deps.iter().all(|dep| expected.contains(dep))
            }) {
                expected.push(key.clone());
            }
            match topological(&nodes) {
                Ok(actual) => {
                    assert_eq!(expected.len(), nodes.len(), "graph {mask}");
                    assert_eq!(actual, expected, "graph {mask}");
                }
                Err(error) => {
                    assert!(expected.len() < nodes.len(), "graph {mask}");
                    assert_eq!(error.code, "blocked");
                }
            }
        }
    }

    #[test]
    fn topological_handles_a_long_reverse_chain() {
        const CHAIN: usize = 5000;
        let nodes: Vec<_> = (0..CHAIN)
            .rev()
            .map(|i| {
                (
                    i.to_string(),
                    if i == 0 {
                        vec![]
                    } else {
                        vec![(i - 1).to_string()]
                    },
                )
            })
            .collect();
        assert_eq!(
            topological(&nodes).unwrap(),
            (0..CHAIN).map(|i| i.to_string()).collect::<Vec<_>>()
        );
        for nodes in [
            vec![("a".into(), vec![]), ("a".into(), vec![])],
            vec![("a".into(), vec!["a".into()])],
            vec![
                ("a".into(), vec!["b".into(), "b".into()]),
                ("b".into(), vec![]),
            ],
        ] {
            assert_eq!(topological(&nodes).unwrap_err().code, "blocked");
        }
    }

    #[test]
    fn rejects_cycles_and_missing_dependencies() {
        assert!(
            valid_dag(&[
                ("a".into(), vec!["b".into()]),
                ("b".into(), vec!["a".into()])
            ])
            .is_err()
        );
        assert!(valid_dag(&[("a".into(), vec!["missing".into()])]).is_err());
    }
    #[test]
    fn allows_parallel_dag() {
        assert!(
            valid_dag(&[
                ("a".into(), vec![]),
                ("b".into(), vec![]),
                ("c".into(), vec!["a".into(), "b".into()])
            ])
            .is_ok()
        );
    }
    #[test]
    fn only_current_provenance_is_accepted() {
        assert!(serde_json::from_str::<Origin>("\"simulated\"").is_err());
        assert_eq!(
            serde_json::from_str::<Origin>("\"external\"").unwrap(),
            Origin::External
        );
    }
}

#[path = "configuration/configuration_graph.rs"]
mod configuration_graph;
pub use configuration_graph::*;
#[path = "configuration/configuration_usages.rs"]
mod configuration_usages;
pub use configuration_usages::*;
#[path = "execution/execution_recipe.rs"]
mod execution_recipe;
pub use execution_recipe::*;
#[path = "workflow/auto_plan.rs"]
mod auto_plan;
#[path = "workflow/obligations.rs"]
mod obligations;
#[path = "workflow/workflow_driver.rs"]
mod workflow_driver;
pub use auto_plan::*;
pub use obligations::{Obligation, ObligationWaiver, obligations};
pub use workflow_driver::*;
#[path = "delivery/row_coverage.rs"]
mod row_coverage;
#[path = "delivery/spec_checks.rs"]
mod spec_checks;
pub use row_coverage::*;
pub use spec_checks::*;

#[cfg(test)]
mod error_diagnostic_tests {
    use super::*;
    #[test]
    fn pre_effect_validation_errors_become_automatically_retryable_failures() {
        let error = err(
            "schema_validation",
            "数据不符合契约: $。缺少必填字段 workspace",
        )
        .technical_not_applied();
        let failure =
            WorkflowFailure::from_error(&error, "call".into(), ExecutionFailureKind::Technical);
        assert_eq!(failure.effect, ExecutionFailureEffect::NotApplied);
        // Without a disposition the same error is an unknown effect and needs a human.
        let unknown = WorkflowFailure::from_error(
            &err("schema_validation", "x"),
            "call".into(),
            ExecutionFailureKind::Technical,
        );
        assert_eq!(unknown.effect, ExecutionFailureEffect::Unknown);
    }
    #[test]
    fn retryable_conflicts_exclude_unknown_or_applied_effects_and_keep_diagnostics() {
        let conflict = err("revision_conflict", "stale step").with_context("prepare step", serde_json::json!({"workflow_instance_id":"root","execution_id":"step","expected_revision":1,"actual_revision":2}));
        assert!(conflict.retryable_conflict());
        assert!(
            err("storage_busy", "short transaction")
                .technical_not_applied()
                .retryable_conflict()
        );
        assert!(!conflict.clone().technical_unknown().retryable_conflict());
        let mut applied = conflict.clone();
        applied.execution_failure = Some(ExecutionFailureDisposition {
            kind: ExecutionFailureKind::Technical,
            effect: ExecutionFailureEffect::Applied,
        });
        assert!(!applied.retryable_conflict());
        assert!(!err("storage", "broken database").retryable_conflict());
        let value = serde_json::to_value(&conflict).unwrap();
        assert!(
            value["location"]["file"]
                .as_str()
                .unwrap()
                .ends_with("lib.rs")
        );
        assert!(value["location"]["line"].as_u64().unwrap() > 0);
        assert_eq!(value["context"][0]["details"]["actual_revision"], 2);
        let old: Error = serde_json::from_value(
            serde_json::json!({"code":"revision_conflict","message":"old error"}),
        )
        .unwrap();
        assert!(old.retryable_conflict());
        assert!(old.location.is_none());
    }
}
