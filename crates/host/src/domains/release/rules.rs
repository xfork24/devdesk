//! The acceptance rules, registered once in
//! `schemas/service-acceptance-rules.json` and described in
//! `docs/design/service-package-acceptance.md`. A check cites its rule here, so
//! every refusal carries the rule id. A variant no check constructs is a
//! compiler warning, which the style gate turns into an error.
use crate::material_processor::material_operations;
use devdesk_domain::Result;
use serde_json::Value;
use std::sync::LazyLock;

static REGISTRY: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../schemas/service-acceptance-rules.json"
    ))
    .expect("the acceptance rule registry is valid JSON")
});

macro_rules! rules {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(in crate::domains) enum Rule { $($name),+ }
        impl Rule {
            pub(in crate::domains) fn id(self) -> &'static str {
                match self { $(Self::$name => stringify!($name)),+ }
            }
        }
        #[cfg(test)]
        const IDS: &[&str] = &[$(stringify!($name)),+];
    };
}

rules!(
    R1, R2, R3, R4, R5, R6, R7, R8, R9, R10, R11, S1, S2, S3, S4, S5, S6, S7, S8, S9, S10, S11,
    S12, S13, S14, S15, S16, S17, S18, S19, S20, P1, P2, P3, E1, E2, E3, E4, E5, E6, E7, E8, E9,
    E10, E11, E12, E13,
);

impl Rule {
    /// The refusal text with the rule it comes from.
    pub(in crate::domains) fn issue(self, message: impl AsRef<str>) -> String {
        let message = message.as_ref();
        if message.starts_with('[') && message.contains(self.id()) {
            message.to_owned()
        } else {
            format!("[{}] {message}", self.id())
        }
    }

    /// The same result; a refusal names this rule.
    pub(in crate::domains) fn cite<T>(self, checked: Result<T>) -> Result<T> {
        checked.map_err(|mut error| {
            error.message = self.issue(&error.message);
            error
        })
    }

    pub(in crate::domains) fn require(self, holds: bool, message: impl Into<String>) -> Result<()> {
        self.cite(devdesk_domain::require(holds, message.into()))
    }
}

/// The registered rules of one group, in the order they are reported.
pub(super) fn group(name: &'static str) -> impl Iterator<Item = &'static Value> {
    REGISTRY["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |rule| rule["group"] == name)
}

/// The registry row of a rule id, or null for an id it does not list.
pub(super) fn rule_row(id: &str) -> &'static Value {
    static NONE: Value = Value::Null;
    REGISTRY["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|rule| rule["id"] == id)
        .unwrap_or(&NONE)
}

/// What the platform really accepts in one call of a material operation, or
/// null for a name the platform does not have.
pub(super) use crate::material_processor::material_operations::operation as platform_operation;

pub(super) fn platform_operations() -> Vec<&'static str> {
    material_operations::names().collect()
}

/// Whether the operation returns values a person may have to correct.
pub(super) fn uncertain(operation: &str) -> bool {
    platform_operation(operation)["uncertain"] == true
}

/// Whether the signed service may call an operation with uncertain results.
pub(super) fn returns_uncertain_values(schema: &Value) -> bool {
    schema["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(uncertain)
}

/// The evidence a step needs before it is dispatched, in the order it is reported.
pub(super) fn step_evidence(step: &str) -> &'static [Value] {
    REGISTRY["step_evidence"][step]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// What the trial runner tries after the public cases of a service, in its order.
pub(super) fn trial_scenarios() -> &'static [Value] {
    REGISTRY["trial_scenarios"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The (effect, target) pairs through which a service calls a platform RPC.
pub(super) fn service_operation_effects(target: &str) -> Vec<&'static str> {
    REGISTRY["service_operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["target"] == target)
        .filter_map(|row| row["effect"].as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::gaps::Owner;
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;

    const DOCUMENT: &str = include_str!("../../../../../docs/design/service-package-acceptance.md");

    fn block(name: &str) -> &'static str {
        let begin = format!("<!-- {name}:begin -->");
        let end = format!("<!-- {name}:end -->");
        let (_, rest) = DOCUMENT.split_once(&begin).expect(name);
        rest.split_once(&end).expect(name).0.trim()
    }

    #[test]
    fn the_document_tables_state_exactly_the_registered_rules() {
        let mut seen = BTreeSet::new();
        for group in ["delivery", "design", "platform", "evidence"] {
            let want: Vec<String> = REGISTRY["rules"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["group"] == group)
                .map(|r| {
                    let cell = |key: &str| {
                        r[key]
                            .as_str()
                            .filter(|s| !s.trim().is_empty() && !s.contains('|'))
                            .unwrap_or_else(|| panic!("{}: {key}", r["id"]))
                    };
                    assert!(seen.insert(cell("id")), "duplicate {}", r["id"]);
                    cell("checked_by");
                    format!(
                        "| {} | {} | {} | {} | {} | {} |",
                        cell("id"),
                        cell("title"),
                        cell("field"),
                        cell("reason"),
                        cell("owner"),
                        cell("fix")
                    )
                })
                .collect();
            let stated: Vec<&str> = block(&format!("rules-{group}")).lines().skip(2).collect();
            assert_eq!(stated, want, "{group}");
        }
        assert_eq!(seen.len(), REGISTRY["rules"].as_array().unwrap().len());
    }

    #[test]
    fn every_registered_rule_has_a_check_and_every_check_a_registered_rule() {
        let registered: BTreeSet<&str> = REGISTRY["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert_eq!(registered, IDS.iter().copied().collect());
        // Each id is cited by production code, not only by the enum or a test.
        let sources = [
            include_str!("../release.rs"),
            include_str!("acceptance_criteria.rs"),
            include_str!("case_files.rs"),
            include_str!("delivered.rs"),
            include_str!("dispatch.rs"),
            include_str!("evidence.rs"),
            include_str!("gaps.rs"),
            include_str!("handover.rs"),
            include_str!("lifecycle.rs"),
            include_str!("lifecycle/definition_check.rs"),
            include_str!("lifecycle/draft_lint.rs"),
            include_str!("lifecycle/main_table.rs"),
            include_str!("lifecycle/operation_calls.rs"),
            include_str!("lifecycle/signed_workbook.rs"),
            include_str!("quality.rs"),
            include_str!("service_trial.rs"),
            include_str!("verdicts.rs"),
            include_str!("../handoff/reviews.rs"),
        ];
        for id in IDS {
            let cited = |text: &str| {
                text.match_indices(&format!("Rule::{id}"))
                    .any(|(at, found)| {
                        !text[at + found.len()..].starts_with(|c: char| c.is_ascii_digit())
                    })
            };
            assert!(sources.iter().any(|s| cited(s)), "no check cites {id}");
        }
    }

    #[test]
    fn the_document_lists_the_registered_step_evidence_under_known_rules() {
        for step in ["acceptance", "handover"] {
            let stated: Vec<&str> = block(&format!("step-evidence-{step}"))
                .lines()
                .skip(2)
                .collect();
            let want: Vec<String> = step_evidence(step)
                .iter()
                .map(|item| {
                    let cell = |key: &str| item[key].as_str().filter(|s| !s.is_empty()).expect(key);
                    assert!(IDS.contains(&cell("rule")));
                    assert_eq!(Owner::of(item).id(), cell("owner"));
                    format!(
                        "| `{}` | {} | {} | {} | {} | {} | {} |",
                        cell("id"),
                        cell("rule"),
                        cell("title"),
                        cell("applies"),
                        Owner::of(item).title(),
                        cell("source"),
                        cell("unblocked_by")
                    )
                })
                .collect();
            assert!(!want.is_empty());
            assert_eq!(stated, want, "{step}");
        }
    }

    #[test]
    fn the_document_states_the_registered_ranges_case_kinds_and_scenarios() {
        for (name, op) in REGISTRY["platform_operations"].as_object().unwrap() {
            let (min, max) = (&op["files_per_call"]["min"], &op["files_per_call"]["max"]);
            let range = match max.as_u64() {
                None => format!("不少于 {min}"),
                Some(_) if min == max => min.to_string(),
                Some(max) => format!("{min}–{max}"),
            };
            let row = format!(
                "| `{name}` | {range} | {} | {} |",
                material_operations::required_text(name),
                if uncertain(name) { "是" } else { "否" }
            );
            assert!(block("platform-operations").contains(&row), "{row}");
        }
        for kind in REGISTRY["case_kinds"].as_array().unwrap() {
            let row = format!(
                "| `{}` | {} | {} |",
                kind["kind"].as_str().unwrap(),
                kind["title"].as_str().unwrap(),
                kind["derived_from"].as_str().unwrap()
            );
            assert!(block("case-kinds").contains(&row), "{row}");
        }
        let stated: Vec<&str> = block("trial-scenarios").lines().skip(2).collect();
        let want: Vec<String> = trial_scenarios()
            .iter()
            .map(|row| {
                let cell = |key: &str| row[key].as_str().filter(|s| !s.is_empty()).expect(key);
                format!(
                    "| `{}` | {} | {} | {} |",
                    cell("id"),
                    cell("title"),
                    cell("applies"),
                    cell("checks")
                )
            })
            .collect();
        assert!(!want.is_empty());
        assert_eq!(stated, want);
    }

    /// The registry is the design-time copy of what the Host enforces. Each
    /// operation is called with one file too few and one too many.
    #[test]
    fn registered_ranges_are_the_ones_the_host_enforces() {
        let root = tempfile::tempdir().unwrap();
        let w = crate::workspace::Workspace::open_with_adapters(
            root.path(),
            crate::test_runtime::adapters(),
        )
        .unwrap();
        let project = w
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"ranges"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = w.project_engine(Some(&project)).unwrap();
        let refused = |operation: &str, files: u64| {
            let materials: Vec<Value> = (0..files)
                .map(|i| json!({"material_id":format!("m{i}"),"sha256":"0".repeat(64)}))
                .collect();
            crate::material_processor::process(
                &engine,
                &project,
                &json!({"command_id":devdesk_core::id(),"operation":operation,"materials":materials}),
            )
            .err()
            .is_some_and(|e| e.message.contains("材料数量超出"))
        };
        let known: BTreeSet<String> = crate::material_processor::catalog(false)["services"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["operations"].as_array().unwrap())
            .map(|op| op.as_str().unwrap().to_owned())
            .collect();
        let registered = REGISTRY["platform_operations"].as_object().unwrap();
        assert_eq!(registered.keys().cloned().collect::<BTreeSet<_>>(), known);
        for (name, op) in registered {
            let min = op["files_per_call"]["min"].as_u64().unwrap();
            if min > 0 {
                assert!(refused(name, min - 1), "{name}: {}", min - 1);
                assert!(!refused(name, min), "{name}: {min}");
            }
            if let Some(max) = op["files_per_call"]["max"].as_u64() {
                assert!(refused(name, max + 1), "{name}: {}", max + 1);
            }
        }
    }

    #[test]
    fn registered_service_operations_are_the_ones_the_host_runs() {
        for row in REGISTRY["service_operations"].as_array().unwrap() {
            let part = |effect: &str| {
                json!({"id":"demo","businesses":[],"requires":{"rpc":[row["target"]]},
                    "services":[{"id":"demo.s","version":1,"title":"t","handler":"h","modes":["none"],
                        "input_schema":{},"operations":{"act":{"kind":row["kind"],"target":row["target"],
                            "effect":effect,"fixed":{"type_ref":"demo.item:1"}}}}]})
            };
            let refused = |effect: &str| {
                devdesk_adapters::domain_packages::manifest_part_issues(&part(effect))
                    .iter()
                    .any(|i| i.contains("不是平台可执行的服务操作"))
            };
            assert!(!refused(row["effect"].as_str().unwrap()), "{row}");
            assert!(refused("unregistered"), "{row}");
        }
    }

    #[test]
    fn a_refusal_names_its_rule_once() {
        let error = Rule::S4
            .cite(Rule::S4.require(false, "服务标识不符"))
            .unwrap_err();
        assert_eq!(error.message, "[S4] 服务标识不符");
        assert!(Rule::S4.require(true, "").is_ok());
        assert!(uncertain("recognize") && !uncertain("sheet_write") && !uncertain("unknown"));
    }
}
