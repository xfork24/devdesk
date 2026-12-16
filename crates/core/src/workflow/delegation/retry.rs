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
    Ok(
        json!({"request_key":request_key,"request_revision":latest["revision"],"delegation_id":latest["id"],
        "status":ticket["status"],"service_stop":ticket["service_stop"].as_bool(),
        "delivery":ticket["delivery"].as_str(),"report_digest":ticket["report_digest"]}),
    )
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
