//! A seat belongs to the original reviewer. A vote is counted only while
//! both the holder and the person who acted still have their exact grants.
use super::*;
use std::collections::BTreeSet;

pub(super) fn rule(
    commit: &mut WorkflowCommit<'_>,
    resources: &WorkflowResources,
) -> Result<Value> {
    let id = &resources.execution.step;
    if resources.record.id == resources.instance.root_instance_id {
        let admission = one(
            commit.engine.store.as_ref(),
            "governance",
            &format!("workflow-plan-admission:{}", resources.record.id),
        )?;
        commit.witness([version(&admission)])?;
        if admission.value.is_some() {
            let proof = restored(commit.engine, &admission)?;
            require(
                proof.immutable && proof.r#type == "workflow_plan_admission",
                "原规划依据无效",
            )?;
            if let Some(confirmed) = proof.data["request"]["rules"]["draft"]["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["id"] == id.as_str() && r["decision_by"].is_string())
            {
                return Ok(confirmed.clone());
            }
        }
    }
    let Some(step) = resources
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|step| &step.key == id)
    else {
        return Err(err("storage", "决定步骤不存在"));
    };
    let mut tags = step
        .tags
        .iter()
        .filter_map(|t| t.strip_prefix("business-decision:"));
    let Some(tag) = tags.next() else {
        return Ok(Value::Null);
    };
    let policy: Value = serde_json::from_str(tag)
        .map_err(|_| err("invalid_configuration", "冻结的审批职责格式错误"))?;
    require(
        tags.next().is_none()
            && policy["id"] == id.as_str()
            && step.confirmation == ConfirmationPolicy::Human
            && policy["decision_by"]
                .as_str()
                .is_some_and(|p| !p.trim().is_empty())
            && (policy["within_minutes"].is_null()
                || policy["within_minutes"]
                    .as_u64()
                    .is_some_and(|v| (1..=525600).contains(&v)))
            && (policy["reviewers"].is_null() || policy["reviewers"].is_array())
            && (policy["minimum_approvals"].is_null() || policy["reviewers"].is_array())
            && (policy["escalation"].is_null() || policy["within_minutes"].is_u64()),
        "冻结的审批职责无效或与步骤不符",
    )?;
    Ok(policy)
}

pub(super) fn restricted(request: &Value) -> bool {
    request["reviewers"].is_array()
        || request["decision_deadline"].is_u64()
        || request["decision_by"]
            .as_str()
            .is_some_and(|role| role != "project_operator")
}

pub(super) fn freeze(
    commit: &mut WorkflowCommit<'_>,
    resources: Option<&WorkflowResources>,
    request: &mut Value,
) -> Result<()> {
    let mut from_rule = false;
    if let Some(resources) = resources {
        let rule = rule(commit, resources)?;
        from_rule = restricted(&rule);
        for key in [
            "decision_by",
            "reviewers",
            "minimum_approvals",
            "escalation",
        ] {
            if !rule[key].is_null() {
                require(
                    request.get(key).is_none_or(|v| *v == rule[key]),
                    "请求不符合已确认的决定职责",
                )?;
                request[key] = rule[key].clone();
            }
        }
        if let Some(minutes) = rule["within_minutes"].as_u64() {
            let deadline = now() + minutes * 60_000;
            require(
                request
                    .get("decision_deadline")
                    .is_none_or(|v| v.as_u64().is_some_and(|t| t <= deadline)),
                "不得延长规则决定期限",
            )?;
            if request.get("decision_deadline").is_none() {
                request["decision_deadline"] = json!(deadline);
            }
        }
        if restricted(request) {
            let open = one(
                commit.engine.store.as_ref(),
                "workflow_step_decisions",
                &resources.execution.id,
            )?;
            commit.witness([version(&open)])?;
            require(
                !open
                    .value
                    .iter()
                    .flat_map(|v| v.as_array())
                    .flatten()
                    .any(|d| {
                        restricted(&d["data"]["request"])
                            && d["data"]["plan_revision_id"]
                                == resources.instance.active_plan_revision_id
                    }),
                "原产物已有受限的决定，请先处理原决定",
            )?;
        }
    }
    let ctx = commit.context;
    let role = request
        .get("decision_by")
        .map(|_| text(request, "decision_by"))
        .transpose()?;
    let can_propose = |name: &str| {
        ctx.operator_identity()
            .is_none_or(|op| name != op.subject_id)
            && (from_rule
                && ctx.reviewers.is_none()
                && !matches!(ctx.actor(), WorkflowActor::Human)
                || ctx.has_reviewer(name, request))
    };
    if let Some(seats) = request.get("reviewers") {
        let seats = seats
            .as_array()
            .ok_or_else(|| err("invalid_params", "需要会签人清单"))?;
        let mut ids = BTreeSet::new();
        require(
            (1..=32).contains(&seats.len())
                && seats
                    .iter()
                    .all(|id| id.as_str().is_some_and(|s| ids.insert(s) && can_propose(s))),
            "会签人必须是不同且独立的在任审批人",
        )?;
        let minimum = request
            .get("minimum_approvals")
            .map_or(Some(seats.len() as u64), Value::as_u64)
            .filter(|n| (1..=seats.len() as u64).contains(n))
            .ok_or_else(|| err("invalid_params", "会签人数无效"))?;
        request["minimum_approvals"] = json!(minimum);
    } else {
        require(request.get("minimum_approvals").is_none(), "须指定会签人")?;
        if role.as_deref().is_some_and(|r| r != "project_operator") && !from_rule {
            require(
                ctx.reviewers.as_ref().is_some_and(|rs| {
                    rs.iter()
                        .any(|s| s["subject_id"].as_str().is_some_and(can_propose))
                }),
                "该岗位暂无独立审批人",
            )?;
        }
    }
    if let Some(deadline) = request.get("decision_deadline") {
        require(
            deadline.as_u64().is_some_and(|t| t > now()),
            "决定截止时间必须晚于现在",
        )?;
    }
    if request.get("escalation").is_some() {
        let target = text(request, "escalation")?;
        require(
            request.get("decision_deadline").is_some()
                && ctx
                    .operator_identity()
                    .is_none_or(|o| o.subject_id != target)
                && (from_rule && ctx.reviewers.is_none()
                    || ctx.has_reviewer(&target, &Value::Null)),
            "升级人须为独立审批人并有明确时限",
        )?;
    }
    Ok(())
}

fn matches_position(identity: &Value, policy: &Value) -> bool {
    policy["decision_by"]
        .as_str()
        .is_none_or(|p| p == "project_operator" || identity["membership"]["position_id"] == p)
}

impl InvocationContext {
    fn has_reviewer(&self, id: &str, policy: &Value) -> bool {
        self.reviewers
            .iter()
            .flatten()
            .any(|r| r["subject_id"] == id && matches_position(r, policy))
    }

    /// Build authorization and display from the same policy and directory snapshot.
    pub(crate) fn decision_options(
        &self,
        request: &Value,
        data: &Value,
        requester: &Value,
    ) -> Value {
        let actor = json!(self.operator_identity());
        let subject = &actor["subject_id"];
        let time = now();
        let active = |op: &Value| self.reviewers.iter().flatten().any(|r| r == op);
        let independent = self.can_sign_human_decision()
            && (self.reviewers.is_none() || active(&actor))
            && (subject != requester || actor["grant"].is_null());
        let named = request["reviewers"].as_array();
        let independent = independent
            && (self.reviewers.is_some() || (named.is_none() && request["escalation"].is_null()));
        let eligible = independent && matches_position(&actor, request);
        let seat = named.is_none_or(|ids| ids.contains(subject));
        let expired = request["decision_deadline"]
            .as_u64()
            .is_some_and(|deadline| time >= deadline);
        let transfers = data["delegations"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, d)| {
                d["until"].as_u64().is_some_and(|until| until > time)
                    && active(&d["operator"])
                    && d["to"]
                        .as_str()
                        .is_some_and(|id| self.has_reviewer(id, request))
            });
        let direct = transfers
            .clone()
            .find(|(id, _)| subject == id.as_str())
            .map(|(_, v)| v);
        let proxy = transfers.clone().find(|(_, d)| d["to"] == *subject);
        let holder = proxy
            .map(|(_, d)| &d["operator"]["subject_id"])
            .unwrap_or(subject);
        let votes = data["votes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let valid = votes.iter().enumerate().rev().filter(|(_, v)| {
            if data["status"] != "pending" {
                return v["counted"] == true;
            }
            v["approved"] == true
                && active(&v["operator"])
                && (v["holder"] == v["operator"]["subject_id"]
                    || transfers.clone().any(|(id, d)| {
                        v["holder"] == id.as_str()
                            && d["to"] == v["operator"]["subject_id"]
                            && v["delegation"] == *d
                    }))
        });
        let mut seats = BTreeSet::new();
        let mut people = BTreeSet::new();
        let counted: Vec<_> = valid
            .filter(|(_, v)| {
                seats.insert(v["holder"].as_str().unwrap_or_default().to_owned())
                    && people.insert(
                        v["operator"]["subject_id"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    )
            })
            .map(|(i, _)| i)
            .collect();
        let voted = counted.iter().any(|&i| {
            votes[i]["holder"] == *holder || votes[i]["operator"]["subject_id"] == *subject
        });
        let open = data["status"] == "pending";
        let can_delegate =
            open && eligible && !expired && seat && named.is_some() && !voted && direct.is_none();
        let can_revoke = open && eligible && !expired && direct.is_some();
        let can_decide = open
            && if expired {
                independent
                    && (request["escalation"] == *subject
                        || (request["escalation"].is_null() && eligible && seat))
            } else {
                eligible && !voted && ((seat && direct.is_none()) || proxy.is_some())
            };
        let transfer = direct.or_else(|| proxy.map(|(_, d)| d));
        json!({"can_decide":can_decide, "can_delegate":can_delegate,"can_revoke":can_revoke,
            "minimum_approvals":request["minimum_approvals"].as_u64().unwrap_or(1),"approvals":counted.len(),"counted":counted,
            "delegated_by":transfer.map(|d|&d["operator"]["subject_id"]),"delegated_to":transfer.map(|d|&d["to"]),
            "delegate_until":transfer.map(|d|&d["until"]),"requires_escalation":open && expired})
    }
}

pub(super) fn vote(
    commit: &WorkflowCommit<'_>,
    data: &mut Value,
    approved: bool,
    reason: &str,
) -> Result<bool> {
    let ctx = commit.context;
    let payload = &commit.command.payload;
    let request = &data["request"];
    let transfer = commit.method == "workflow.decision.resolve"
        && (payload.get("delegate_to").is_some() || payload.get("revoke_delegation").is_some());
    if !restricted(request) && !transfer {
        return Ok(false);
    }
    let options = ctx.decision_options(request, data, &data["operator"]["subject_id"]);
    let operator = json!(ctx.operator_identity());
    let subject = text(&operator, "subject_id")?;
    let at = now();
    let mut event = json!({"operator":operator,"at":at,"reason":reason});
    if transfer {
        let revoke = payload["revoke_delegation"] == true;
        require(
            if revoke {
                options["can_revoke"] == true
            } else {
                options["can_delegate"] == true
            },
            "此人不能转交或撤回该决定",
        )?;
        if revoke {
            event["revoked"] = data["delegations"][&subject].take();
        } else {
            let to = text(payload, "delegate_to")?;
            let until = payload["delegate_until"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "须指定代理期限"))?;
            require(
                at < until
                    && until <= at + 86_400_000
                    && request["decision_deadline"]
                        .as_u64()
                        .is_none_or(|d| until <= d)
                    && data["operator"]["subject_id"] != to
                    && ctx.has_reviewer(&to, request)
                    && !request["reviewers"]
                        .as_array()
                        .is_some_and(|ids| ids.contains(&json!(to)))
                    && !data["delegations"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .any(|(_, d)| d["to"] == to && d["until"].as_u64().is_some_and(|t| t > at)),
                "受托人须独立在任、未占用其他席位，且授权期限不超过一天和决定截止",
            )?;
            event["to"] = json!(to);
            event["until"] = json!(until);
            data["delegations"][&subject] = event.clone();
        }
        let history = data
            .as_object_mut()
            .unwrap()
            .entry("transfer_history")
            .or_insert(json!([]))
            .as_array_mut()
            .unwrap();
        require(history.len() < 128, "代理变更次数超过限制")?;
        history.push(event);
        return Ok(true);
    }
    require(
        options["can_decide"] == true && (!approved || options["requires_escalation"] != true),
        "无有效签署资格、已表态或决定已超时",
    )?;
    let holder = options["delegated_by"].as_str().unwrap_or(&subject);
    event["holder"] = json!(holder);
    event["approved"] = json!(approved);
    if holder != subject {
        event["delegation"] = data["delegations"][holder].clone();
    }
    let votes = data
        .as_object_mut()
        .unwrap()
        .entry("votes")
        .or_insert(json!([]))
        .as_array_mut()
        .unwrap();
    require(votes.len() < 128, "表态次数超过限制")?;
    for (index, vote) in votes.iter_mut().enumerate() {
        vote["counted"] = json!(
            options["counted"]
                .as_array()
                .is_some_and(|indices| indices.contains(&json!(index)))
        );
    }
    event["counted"] = json!(approved);
    votes.push(event);
    Ok(approved
        && options["approvals"].as_u64().unwrap_or(0) + 1
            < options["minimum_approvals"].as_u64().unwrap_or(1))
}
