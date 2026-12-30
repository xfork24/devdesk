//! What the delegations of one root let its manager do: sign a report, or send a corrected
//! request after the receiver stopped. The stop reason travels to the new request as
//! `previous_attempt`, so the receiver fixes the cause and not the wording.
use crate::{workflow_commits::WorkflowHeaderFacts, workflow_delegation as delegation, *};
use std::collections::BTreeMap;

struct Ticket {
    id: String,
    revision: u64,
    value: Value,
}

pub(crate) struct Delegations(Vec<Ticket>);

pub(crate) fn read(engine: &Engine, root: &str) -> Result<Delegations> {
    let Some(index) = delegation::get(engine, &format!("root:{root}"))? else {
        return Ok(Delegations(vec![]));
    };
    let mut tickets = BTreeMap::new();
    let latest = index.value["latest_by_key"]
        .as_object()
        .into_iter()
        .flat_map(|latest| latest.values())
        .filter_map(|item| item["id"].as_str());
    let pending = index.value["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for id in latest.chain(pending) {
        if tickets.contains_key(id) {
            continue;
        }
        let Some(row) = delegation::get(engine, &format!("out:{id}"))? else {
            continue;
        };
        if row.value["root"] == root {
            tickets.insert(
                id.to_owned(),
                Ticket {
                    id: id.to_owned(),
                    revision: row.revision,
                    value: row.value,
                },
            );
        }
    }
    Ok(Delegations(tickets.into_values().collect()))
}

/// The receiver's own words for why it stopped. Without them the ticket says so, because
/// a bare status is not something a corrected request can answer.
pub(crate) fn stopped_because(ticket: &Value) -> String {
    let said = ["reason", "error", "diagnostic", "summary", "message"]
        .iter()
        .find_map(|key| {
            [&ticket["report"][key], &ticket[key]]
                .into_iter()
                .find_map(|value| {
                    value
                        .as_str()
                        .or_else(|| value["message"].as_str())
                        .filter(|text| !text.trim().is_empty())
                        .map(str::to_owned)
                })
        });
    said.unwrap_or_else(|| {
        format!(
            "接收方以 {} 结束，回报没有写原因。先用 query.workflow_delegation 核对回报和进度，再写处理办法",
            ticket["status"].as_str().unwrap_or("未知状态")
        )
    })
}

fn stopped(ticket: &Value) -> bool {
    matches!(
        ticket["status"].as_str(),
        Some("failed" | "cancelled" | "rejected" | "expired")
    )
}

fn label(ticket: &Value) -> Value {
    ticket["service_origin"]["service"]
        .as_str()
        .or_else(|| ticket["request"]["entry"].as_str())
        .map_or(Value::Null, |name| json!(name))
}

impl Delegations {
    /// Moves when any delegation of the root does.
    pub(crate) fn fingerprint(&self) -> String {
        let states = self
            .0
            .iter()
            .map(|ticket| {
                (
                    &ticket.id,
                    &ticket.value["status"],
                    &ticket.value["report_digest"],
                    &ticket.value["question"]["id"],
                    &ticket.value["last_answer"]["question_id"],
                )
            })
            .collect::<Vec<_>>();
        configuration_hash(&states)
    }

    /// A request that this step sent and that nobody stopped.
    pub(crate) fn sent_by(&self, execution: &str) -> bool {
        self.0
            .iter()
            .any(|ticket| ticket.value["execution"] == execution && !stopped(&ticket.value))
    }

    /// What a repair of the issuing step has to carry about the stopped request.
    pub(crate) fn previous_attempt(&self, execution: &str) -> Option<Value> {
        self.0
            .iter()
            .find(|ticket| ticket.value["execution"] == execution && stopped(&ticket.value))
            .map(|ticket| {
                json!({"delegation_id":ticket.id,"request_key":ticket.value["request"]["request_key"],
                    "request_revision":ticket.value["request"]["revision"],
                    "previous_attempt":{"stopped_because":stopped_because(&ticket.value),
                        "how_to_fix":"写给接收方的具体改法：改哪一处、依据哪条已签条款、怎样算修好"}})
            })
    }

    pub(crate) fn entries(
        &self,
        engine: &Engine,
        root: &WorkflowHeaderFacts,
    ) -> Result<Vec<Value>> {
        let instance = &root.instance;
        let mut entries = vec![];
        for ticket in &self.0 {
            let value = &ticket.value;
            if value["status"] == "reported" && value["report_digest"].is_string() {
                entries.push(json!({"kind":"delegation_report","operation":"workflow.delegation.adopt",
                    "delegation_id":ticket.id,"to":label(value),
                    "arguments":{"delegation_id":ticket.id,"expected_revision":ticket.revision,
                        "report_digest":value["report_digest"]},
                    "check_first":"用 query.workflow_delegation 核对完成状态、约定端口、来源和产物证据",
                    "why":"接收方已回报，等待签收。签收不代表业务或上线审批"}));
            }
            if value["status"] == "waiting_input"
                && value["service_origin"].is_object()
                && value["question"]["allow_supervisor"] == true
            {
                entries.push(json!({"kind":"delegation_question","operation":"workflow.service",
                    "delegation_id":ticket.id,"to":label(value),"question":value["question"]["question"],
                    "arguments":{"action":"answer","delegation_id":ticket.id,
                        "expected_revision":ticket.revision,"question_id":value["question"]["id"]},
                    "fill":{"answer":"只依据已签条款或已有材料作答","evidence":"答案的出处"},
                    "why":"接收方在等主管答复"}));
            }
            if !stopped(value) {
                continue;
            }
            let Some(issuer) = instance.steps.iter().find(|step| {
                value["execution"] == step.id
                    && matches!(
                        step.status,
                        StepExecutionStatus::Completed | StepExecutionStatus::AwaitingAcceptance
                    )
            }) else {
                continue;
            };
            let revision = root.step(engine, &issuer.id)?.step.revision;
            entries.push(self.reissue(root, issuer, ticket, revision));
        }
        Ok(entries)
    }

    fn reissue(
        &self,
        root: &WorkflowHeaderFacts,
        issuer: &StepExecution,
        ticket: &Ticket,
        revision: u64,
    ) -> Value {
        let attempt = self.previous_attempt(&issuer.id).unwrap_or(Value::Null);
        json!({"kind":"delegation_stopped","operation":"workflow.step.rework",
            "instance_id":root.record.id,"step":issuer.step,"execution_id":issuer.id,
            "delegation_id":ticket.id,"to":label(&ticket.value),
            "arguments":{"instance_id":root.record.id,"plan_revision_id":root.instance.active_plan_revision_id,
                "expected_revision":root.record.revision,"control_version":root.instance.control_version,
                "step":issuer.step,"execution_id":issuer.id,"expected_step_revision":revision},
            "fill":{"reason":"写明停因、改法和核验方法。发件岗把它写进新修订的 previous_attempt.stopped_because 与 how_to_fix"},
            "corrected_request":attempt,
            "why":"接收方已停止，没有可签收的交付。同一签署范围内由原发件步骤发出修正后的下一修订，不新建委托键，不重新签署"})
    }

    pub(crate) fn waiting(&self) -> Vec<Value> {
        self.0
            .iter()
            .filter(|ticket| {
                !stopped(&ticket.value)
                    && !matches!(
                        ticket.value["status"].as_str(),
                        Some("accepted" | "reported")
                    )
            })
            .map(|ticket| {
                let asked = ticket.value["status"] == "waiting_input";
                let held = &ticket.value["held_up"];
                let mut row = json!({"kind":"delegation","delegation_id":ticket.id,"to":label(&ticket.value),
                    "execution_id":ticket.value["execution"],"status":ticket.value["status"],
                    "missing":if asked {"接收方提问的答复"} else {"接收方的回报"},
                    "source":if asked {"委托方负责人或已签材料"} else {"接收方"},
                    "provider_wait":ticket.value["provider_wait"],
                    "mover":"delegation",
                    "unblocked_by":"委托状态变化时由平台投递 delegation_update"});
                if held.is_object() {
                    row["held_up"] = held.clone();
                    row["missing"] = json!("解决 held_up 说明的原因");
                    row["unblocked_by"] = json!(
                        "原因消除后原委托继续，状态变化由平台投递 delegation_update。交接失败由平台自动重试，多次不成会撤回委托并给出原因。原因出在委托内容时，撤回后改正再发；出在平台、环境或接收方主管时，如实上报原因，不要重复发单"
                    );
                }
                row
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stopped_ticket(value: Value) -> Delegations {
        Delegations(vec![Ticket {
            id: "ticket".into(),
            revision: 5,
            value,
        }])
    }

    #[test]
    fn a_stopped_delegation_hands_its_concrete_reason_to_the_corrected_request() {
        let tickets = stopped_ticket(json!({"status":"failed","execution":"issuer",
            "request":{"request_key":"build","revision":2},
            "report":{"status":"failed","reason":"第 3 条用例预期与已签规则矛盾"}}));
        let attempt = tickets.previous_attempt("issuer").unwrap();
        assert_eq!(
            attempt["previous_attempt"]["stopped_because"],
            "第 3 条用例预期与已签规则矛盾"
        );
        assert_eq!(attempt["request_revision"], 2);
        assert!(tickets.previous_attempt("another").is_none());
        assert!(tickets.waiting().is_empty());
    }

    #[test]
    fn a_stop_without_words_says_that_the_reason_is_missing() {
        let because = stopped_because(&json!({"status":"expired","report":null}));
        assert!(because.contains("expired") && because.contains("query.workflow_delegation"));
        let nested =
            stopped_because(&json!({"status":"failed","error":{"message":"发布凭据失效"}}));
        assert_eq!(nested, "发布凭据失效");
    }

    #[test]
    fn a_running_delegation_is_a_wait_with_an_owner() {
        let waiting = stopped_ticket(json!({"status":"running","execution":"issuer"})).waiting();
        assert_eq!(waiting[0]["source"], "接收方");
        let asked =
            stopped_ticket(json!({"status":"waiting_input","execution":"issuer"})).waiting();
        assert_eq!(asked[0]["missing"], "接收方提问的答复");
    }
}
