//! Bind a source installation to actual, registered platform calls. The caller
//! authorizes the service and cost limits, never a particular defect or oracle.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceApproval {
    preset: String,
    #[serde(default)]
    include_rpc: bool,
    selection_ref: Id,
    release: release::ReleaseGrant,
    reviewer_ref: Id,
    max_tokens: u64,
    max_elapsed_ms: u64,
}

impl Engine {
    pub(super) fn source_approval(&self, project: &str, payload: &Value) -> Result<Value> {
        let approval = SourceApproval::deserialize(payload)
            .map_err(|e| err("invalid_params", e.to_string()))?;
        approval.release.require_source_profile(self, project)?;
        let (receiver, mode) = self.receiving_policy(project)?;
        require(
            approval.preset == "source"
                && receiver.selection_ref.as_ref() == Some(&approval.selection_ref)
                && mode == "agent_auto"
                && receiver.proposer_ref != approval.reviewer_ref
                && approval.max_tokens > 0
                && approval.max_elapsed_ms > 0,
            "请核对新的源码接收项目、调度、独立评审与预算",
        )?;
        let coverage = self.personal_coverage(project)?;
        require(
            coverage["roles"].as_array().is_some_and(|roles| {
                roles
                    .iter()
                    .any(|r| r["agent_ref"] == approval.reviewer_ref)
            }),
            "源码独立评审人须是当前项目的已绑定岗位",
        )?;
        if approval.include_rpc {
            require(
                !crate::rpc_contracts::inventory().is_empty(),
                "当前 Host 没有已注册的 RPC 目录",
            )?;
        }
        let mut policy = json!(receiver);
        policy["selection_ref"] = json!(approval.selection_ref);
        policy["matching"]["auto_route"] = json!(true);
        policy["platform"]["release"] = json!(approval.release);
        policy["evaluation"] = json!({"reviewer_ref":approval.reviewer_ref,"review_workflow_ref":"@kernel",
           "max_tokens":approval.max_tokens,"max_elapsed_ms":approval.max_elapsed_ms,"repetitions":3});
        Ok(policy)
    }
}

pub(super) fn discovery_grant(data: &Value) -> bool {
    matches!(
        data["source_scope"].as_str(),
        Some("handler_discovery" | "handler_rpc_discovery")
    )
}

impl ImprovementPolicy {
    pub(super) fn source_scope(&self) -> bool {
        self.delegation.as_ref().is_some_and(discovery_grant)
    }

    pub(super) fn check_source_scope(&self, engine: &Engine) -> Result<()> {
        require(
            self.policy_id == receiver::RECEIVER
                && self.matching.auto_route
                && self.requires_human_decision()
                && self.release().is_some_and(|r| {
                    engine
                        .artifacts
                        .host_image()
                        .is_some_and(|(sha, _)| sha == r.baseline.sha256)
                }),
            "源码授权必须绑定当前运行的 Host、自动立项及独立切换审批",
        )
    }
}

fn cases(
    finding: &Value,
    mut names: Vec<String>,
    seed: &str,
    rpc: bool,
) -> Vec<ImprovementVerificationCase> {
    let Some(name) = finding["place"]
        .as_str()
        .and_then(|v| v.strip_prefix("tool:"))
    else {
        return vec![];
    };
    if finding["category"] != "platform"
        || finding["signal"] != "call_refused"
        || !names.iter().any(|v| v == name)
    {
        return vec![];
    }
    names.sort();
    names.dedup();
    names.retain(|v| v != name);
    names.sort_by_cached_key(|v| configuration_hash(&(seed, v)));
    names.insert(0, name.to_owned());
    names
        .into_iter()
        .filter_map(|handler| {
            let inputs = BTreeMap::from([
                ("group".into(), json!(if rpc { "rpc" } else { "handlers" })),
                ("name".into(), json!(handler)),
            ]);
            let mut checks = ["available", "described", "protected"]
                .map(|field| ImprovementOutputCheck {
                    step: "discovery".into(),
                    port: "result".into(),
                    pointer: format!("/{field}"),
                    op: CheckOp::Equals,
                    equals: json!(true),
                })
                .to_vec();
            if rpc {
                let contract = crate::rpc_contracts::contract(&handler)?;
                for (field, value) in [
                    ("access", json!(contract.access)),
                    ("scope", json!(contract.scope)),
                    ("precondition", json!(contract.precondition)),
                ] {
                    checks.push(ImprovementOutputCheck {
                        step: "discovery".into(),
                        port: "result".into(),
                        pointer: format!("/{field}"),
                        op: CheckOp::Equals,
                        equals: value,
                    });
                }
            }
            Some(ImprovementVerificationCase {
                key: configuration_hash(&inputs),
                inputs,
                class: None,
                baseline_passes: Some(true),
                checks,
            })
        })
        .collect()
}

fn select(
    pool: Vec<ImprovementVerificationCase>,
    hidden: &[ResourceSnapshot],
) -> Vec<ImprovementVerificationCase> {
    let mut selected = vec![];
    for (mut case, marker) in pool.into_iter().zip(hidden) {
        case.class = Some(match selected.len() {
            0 => {
                case.baseline_passes = Some(false);
                EvaluationClass::Original
            }
            1 | 2 if marker.revision == 0 && marker.value.is_none() => EvaluationClass::Holdout,
            1 | 2 => continue,
            _ => EvaluationClass::Retained,
        });
        selected.push(case);
        if selected.len() == 5 {
            return selected;
        }
    }
    vec![]
}

impl Engine {
    pub(super) fn discovery_policy(
        &self,
        project: &str,
        policy: &ImprovementPolicy,
        finding: &Value,
        seed: &str,
    ) -> Result<Option<ImprovementPolicy>> {
        policy.check_source_scope(self)?;
        policy
            .release()
            .ok_or_else(|| err("configuration_required", "缺少源码发布授权"))?
            .require_source_profile(self, project)?;
        let scope = Scope::project(project);
        // An RPC and a tool may share a spelling. The origin, never the
        // model's explanation, determines which directory can be checked.
        let Some(name) = finding["place"]
            .as_str()
            .and_then(|s| s.strip_prefix("tool:"))
        else {
            return Ok(None);
        };
        let Some(latest) = finding["latest"].as_str() else {
            return Ok(None);
        };
        let signal = restored(self, &one(self.store.as_ref(), "governance", latest)?)?;
        let source = &signal.data["source"];
        if signal.r#type != observer::SIGNAL
            || !signal.immutable
            || signal.scope != scope
            || signal.data["finding_id"] != seed
            || signal.data["place"] != finding["place"]
            || signal.data["kind"] != "call_refused"
            || source["kind"] != "governance"
        {
            return Ok(None);
        }
        let call = one(self.store.as_ref(), "governance", &text(source, "id")?)?;
        if call.value.is_none() {
            return Ok(None);
        }
        let call = restored(self, &call)?;
        if call.scope != scope || !call.data["error"].is_object() {
            return Ok(None);
        }
        let rpc = match call.r#type.as_str() {
            "controller_tool_call"
                if call.data["method"] == name
                    && policy
                        .delegation
                        .as_ref()
                        .is_some_and(|d| d["source_scope"] == "handler_rpc_discovery") =>
            {
                true
            }
            "platform_call"
                if call.data["handler"] == name
                    && call.data["preflight"]["binding"]["session_id"].is_string() =>
            {
                false
            }
            _ => return Ok(None),
        };
        let names = if rpc {
            crate::rpc_contracts::inventory().into_keys().collect()
        } else {
            crate::platform_handlers()
        };
        let pool = cases(finding, names, seed, rpc);
        if pool.len() < 5 {
            return Ok(None);
        }
        let keys: Vec<_> = pool
            .iter()
            .map(|c| ResourceKey::new("governance", exposure_key(&scope, c)))
            .collect();
        let markers = self.store.read_resources(&keys)?;
        require(
            markers.len() == keys.len() && markers.iter().zip(&keys).all(|(m, k)| m.resource == *k),
            "无法确认样本暴露记录",
        )?;
        let mut bound = policy.clone();
        bound.verification_cases = select(pool, &markers);
        if bound.verification_cases.is_empty() {
            return Ok(None);
        }
        bound
            .evaluation
            .as_ref()
            .ok_or_else(|| err("configuration_required", "缺少独立配对评审"))?
            .validate(&bound.verification_cases)?;
        Ok(Some(bound))
    }
}

#[test]
fn only_registered_platform_calls_can_originate_source_measurements() {
    let names: Vec<_> = (0..7).map(|i| format!("a.b{i}")).collect();
    let mut finding = json!({"category":"platform","signal":"call_refused","place":"tool:a.b0"});
    let pool = cases(&finding, names.clone(), "seed", false);
    assert_eq!(pool.len(), 7);
    let markers: Vec<_> = pool
        .iter()
        .enumerate()
        .map(|(i, c)| ResourceSnapshot {
            resource: ResourceKey::new("governance", &c.key),
            revision: u64::from(i == 1),
            value: None,
        })
        .collect();
    let seen = pool[1].key.clone();
    let suite = select(pool, &markers);
    assert_eq!(suite.len(), 5);
    assert_eq!(suite[0].inputs["name"], "a.b0");
    assert_eq!(suite[0].baseline_passes, Some(false));
    assert!(suite.iter().all(|c| c.key != seen));
    finding["category"] = json!("process");
    assert!(cases(&finding, names.clone(), "seed", false).is_empty());
    finding["category"] = json!("platform");
    finding["place"] = json!("tool:not.registered");
    assert!(cases(&finding, names, "seed", false).is_empty());
}

#[test]
fn rpc_cases_use_registered_contracts_without_replaying_mutations() {
    let finding =
        json!({"category":"platform","signal":"call_refused","place":"tool:workflow.start"});
    let names = crate::rpc_contracts::inventory().into_keys().collect();
    let pool = cases(&finding, names, "seed", true);
    assert!(pool.len() >= 5);
    let first = &pool[0];
    assert_eq!(first.inputs["name"], "workflow.start");
    assert_eq!(first.inputs["group"], "rpc");
    assert_eq!(first.inputs.len(), 2);
    assert_eq!(first.checks.len(), 6);
    assert!(
        first
            .checks
            .iter()
            .any(|c| c.pointer == "/access" && c.equals == "mutation")
    );
    assert!(!discovery_grant(&json!({})));
    assert!(discovery_grant(
        &json!({"source_scope":"handler_rpc_discovery"})
    ));
    assert!(discovery_grant(
        &json!({"source_scope":"handler_discovery"})
    ));
}
