//! Bind retries to the last actual outbox revision, including a stopped
//! delivery that no longer appears in the pending set.
use super::*;
use crate::{workflow_commits::WorkflowCommit, workflow_resources::WorkflowResources};
use devdesk_domain::StepDefinition;

fn receipt(root: &str, request_key: &str, latest: &Value, ticket: &Value) -> Result<Value> {
    require(
        ticket["root"] == root
            && ticket["id"] == latest["id"]
            && ticket["request"]["request_key"] == request_key
            && ticket["request"]["revision"] == latest["revision"],
        "重试前的委托修订不匹配，请核对原票",
    )?;
    let mut view = json!({"request_key":request_key,"request_revision":latest["revision"],"delegation_id":latest["id"],
        "status":ticket["status"],"service_stop":ticket["service_stop"].as_bool(),
        "delivery":ticket["delivery"].as_str(),"report_digest":ticket["report_digest"]});
    if let Some(reason) = stop_reason(ticket) {
        view["stop_reason"] = json!(reason);
    }
    if ticket["status"] == "accepted" {
        let report = &ticket["report"];
        require(
            report["status"] == "completed"
                && ticket["report_digest"] == configuration_hash(report),
            "已签收回报摘要不一致",
        )?;
        view["accepted_at"] = ticket["accepted_at"].clone();
        // Only return references from the accepted delivery, never the
        // recipient's artifacts, discussion, identity or raw tool payloads.
        if let Some(ports) = report["outputs"].as_object() {
            for (port, record) in ports {
                view["outputs"][port] = json!({"execution_id":record["execution_id"],
                    "output_id":record["output_id"],"input_digest":record["input_digest"]});
            }
        }
    }
    Ok(view)
}

/// Why a delegation stopped without a usable report, so a delivery review can
/// state the failure and a retry can address it. Bounded and text only.
fn stop_reason(ticket: &Value) -> Option<String> {
    if !matches!(
        ticket["status"].as_str(),
        Some("failed" | "cancelled" | "rejected" | "expired")
    ) {
        return None;
    }
    ["reason", "error", "summary", "message"]
        .iter()
        .find_map(|k| {
            ticket["report"][k]
                .as_str()
                .or_else(|| ticket[k].as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .map(|s| s.chars().take(500).collect())
}

/// A producer can finish hours before adoption. Freeze the receiver's
/// actual receipt on the consuming step, including its very first attempt.
pub(crate) fn attach_receipts(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    step: &StepDefinition,
    context: &mut Value,
) -> Result<()> {
    if step.tags.iter().any(|t| t == "delegation-join") {
        let mut observed = json!({});
        record_latest(commit, resources, step, &mut observed)?;
        if let Some(receipts) = observed.get("latest_delegations") {
            context["delegation_receipts"] = receipts.clone();
        }
    }
    if resources.record.id == resources.instance.root_instance_id
        && let Some(reader) = commit.engine.domain_reader.as_ref()
    {
        let root = WorkflowHeaderFacts {
            record: resources.record.clone(),
            header: resources.header.clone(),
            instance: resources.instance.clone(),
        };
        if step.tags.iter().any(|t| t == "service-status:receipt")
            && let Some(view) = reader.workflow_service_status(commit.engine, &root)?
        {
            context["service_status"] = view;
        }
        match reader.step_facts(commit.engine, &root, step)? {
            Some(facts) => context["platform_facts"] = facts,
            None => {
                if let Some(fields) = context.as_object_mut() {
                    fields.remove("platform_facts");
                }
            }
        }
    }
    super::attach_service_results(commit, resources, context)
}

pub(crate) fn record_latest(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
    step: &StepDefinition,
    instruction: &mut Value,
) -> Result<()> {
    let instance = &resources.instance;
    if !step.access.tool_refs.iter().any(|id| {
        instance
            .plan
            .definitions
            .get(id)
            .is_some_and(|d| d.data["qualified_name"] == "query.workflow_delegation")
    }) {
        return Ok(());
    }
    let root = &instance.root_instance_id;
    let index = commit
        .engine
        .store
        .read_resources(&[key(&format!("root:{root}"))])?
        .remove(0);
    commit.witness([version(&index)])?;
    let data = value(&index);
    let Some(latest) = data["latest_by_key"].as_object() else {
        return Ok(());
    };
    let keys = latest
        .values()
        .map(|item| {
            item["id"]
                .as_str()
                .map(|id| key(&format!("out:{id}")))
                .ok_or_else(|| err("storage", "委托缺少编号"))
        })
        .collect::<Result<Vec<_>>>()?;
    if keys.is_empty() {
        return Ok(());
    }
    let rows = commit.engine.store.read_resources(&keys)?;
    commit.witness(rows.iter().map(version))?;
    let receipts = latest
        .iter()
        .zip(rows.iter())
        .map(|((name, item), row)| receipt(root, name, item, &value(row)))
        .collect::<Result<Vec<_>>>()?;
    instruction["latest_delegations"] = json!(receipts);
    instruction["check_before_offer"] = json!(
        "Check the matching latest revision above against query.workflow_delegation before any action. Earlier accepted reports do not establish the status of a later revision. Do not reissue pending, failed or cancelled work without reconciling it and verifying current authority."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adopted_ports_require_matching_report_and_omit_bodies() {
        let report = json!({"status":"completed","outputs":{"result":{"output_id":"out","execution_id":"run","input_digest":"in","value":"private"}}});
        let mut t = json!({"id":"d","root":"r","request":{"revision":2,"request_key":"k"},
            "status":"accepted","report":report,"report_digest":configuration_hash(&report),"reviewer":"private"});
        let latest = json!({"id":"d","revision":2});
        let view = receipt("r", "k", &latest, &t).unwrap();
        assert_eq!(view["outputs"]["result"]["output_id"], "out");
        assert!(!view.to_string().contains("private"));
        t["report"]["outputs"]["result"]["output_id"] = json!("other");
        assert!(receipt("r", "k", &latest, &t).is_err());
    }
    #[test]
    fn a_stopped_delegation_exposes_a_bounded_reason() {
        let t = json!({"root":"r","id":"d","request":{"request_key":"k","revision":1},
            "status":"failed","report":{"status":"failed","reason":"x".repeat(900)}});
        let latest = json!({"id":"d","revision":1});
        let view = receipt("r", "k", &latest, &t).unwrap();
        assert_eq!(view["stop_reason"].as_str().unwrap().chars().count(), 500);
        let live = json!({"root":"r","id":"d","request":{"request_key":"k","revision":1},"status":"running"});
        assert!(
            receipt("r", "k", &latest, &live)
                .unwrap()
                .get("stop_reason")
                .is_none()
        );
    }
    #[test]
    fn last_stopped_revision_is_visible_without_transferring_the_request() {
        let current = json!({"id":"new","revision":3});
        let t = json!({"root":"r","id":"new","request":{"request_key":"k","revision":3,
            "data":{"secret":"withheld"}},"delivery":"planning_cancelled","status":"cancelled","service_stop":true});
        let v = receipt("r", "k", &current, &t).unwrap();
        assert_eq!(v["request_revision"], 3);
        assert_eq!(v["service_stop"], true);
        assert!(!v.to_string().contains("withheld"));
        assert!(receipt("other", "k", &current, &t).is_err());
        assert!(receipt("r", "k", &json!({"id":"old","revision":2}), &t).is_err());
    }
}
