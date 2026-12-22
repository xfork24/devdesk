//! Runs a person submitted as silent. The manager script only copies what the platform
//! offers; the opinion comes from a stand-in Host whose answer each test sets.
use super::manager_actions::{
    Move, Script, agent_step, call, controller, drive, inspect, managed_by, offered, records,
};
use super::*;
use devdesk_core::extension_runtime::WorkflowHeaderFacts;
use std::sync::Mutex;

type During = Box<dyn FnOnce(&Engine) + Send>;

/// Judges the reviewed step the way a Host does, except where a test overrides it.
#[derive(Default)]
struct Judge {
    overlay: Mutex<Value>,
    during: Mutex<Option<During>>,
    origin: Mutex<Option<ApprovalGrant>>,
}
impl ports::DomainReader for Judge {
    fn read(&self, _: &str, _: &str, _: Value) -> Result<Value> {
        Ok(json!({"allowed":true}))
    }
    fn acceptance_opinion(
        &self,
        engine: &Engine,
        instance: &str,
        execution: &str,
        fresh: bool,
    ) -> Result<Option<Value>> {
        if fresh && let Some(during) = self.during.lock().unwrap().take() {
            during(engine);
        }
        let facts = WorkflowHeaderFacts::read(engine, instance)?;
        let steps = &facts.instance.steps;
        let run = steps.iter().find(|step| step.id == execution).unwrap();
        let review = steps.iter().find(|step| step.step == "review").unwrap();
        let mut opinion = json!({"schema_version":1,"decision_point":run.step,
            "subject":{"root_instance_id":instance,"execution_id":run.id,"output_id":run.outputs["result"],"revision":1},
            "criteria":[{"id":"K1","verdict":"passed","evidence":["独立评审已核对"]}],
            "blocking":[],"deferred":[],"conclusion":"accept","reasons":["评审通过"],
            "reviewers":[{"role":"r","agent_revision_id":review.agent_revision_id,"execution_id":review.id}],
            "computed_at":fresh as u64});
        for (key, value) in self
            .overlay
            .lock()
            .unwrap()
            .as_object()
            .into_iter()
            .flatten()
        {
            opinion[key] = value.clone();
        }
        Ok(Some(opinion))
    }
    fn approval_grant_origin(&self, _: &Engine, _: &GrantOrigin) -> Result<Option<ApprovalGrant>> {
        Ok(self.origin.lock().unwrap().clone())
    }
    fn confirmation_block_reason(
        &self,
        _: &Engine,
        _: &devdesk_core::extension_runtime::WorkflowResources,
    ) -> Option<String> {
        (self.overlay.lock().unwrap()["conclusion"] == "reject").then(|| "缺少一项依据".into())
    }
}

fn person(e: &Engine) -> InvocationContext {
    InvocationContext::operator(e.store.project_id(), "keeper".into(), "host")
}
fn grant(request: &str) -> ApprovalGrant {
    serde_json::from_value(
        json!({"mode":"silent","granted_by":{"subject_id":"keeper","source":"host"},
        "granted_at":1,"request_id":request,"covers_delegations":true,"revoked_at":null}),
    )
    .unwrap()
}

/// Copies the first offer each time, optionally altering the decision call.
fn copying(alter: impl Fn(&mut Value) + Send + Sync + 'static) -> Arc<Script> {
    Script::new(
        move |turn| {
            let ended = turn.replies.last().is_some_and(|reply| {
                reply.structured_content.as_ref().is_some_and(|value| {
                    matches!(
                        value["status"].as_str(),
                        Some("waiting" | "stopped" | "pending_events")
                    )
                })
            });
            if ended {
                return Move::End;
            }
            if turn.replies.len() % 2 == 1 {
                return inspect(turn);
            }
            let actions = offered(turn);
            match actions["available"][0].clone() {
                Value::Null => call(&actions["wait"], json!({"summary":"没有可做的动作"})),
                mut entry => {
                    if entry["operation"] == "workflow.decision.accept" {
                        alter(&mut entry);
                    }
                    call(&entry, json!({"reason":"K1 有依据"}))
                }
            }
        },
        |_, _| {
            json!({"status":"completed","summary":"完成","outputs":{"result":{"approve":true}}})
                .to_string()
        },
    )
}

struct Case {
    _directory: tempfile::TempDir,
    e: Engine,
    root: Id,
    manager: Id,
    judge: Arc<Judge>,
}
impl Case {
    /// `write` produces, `review` checks and waits for the decision, `after` depends on it.
    fn new(script: &Arc<Script>, review: Value) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut step = agent_step(
            "review",
            "software-development.role-reviewer:2",
            json!({"dependencies":["write"],"confirmation":"human"}),
        );
        for (key, value) in review.as_object().into_iter().flatten() {
            step[key] = value.clone();
        }
        let analyst = "software-development.role-analyst:2";
        let document = json!({"schema_version":6,"stages":[{"key":"work","name":"Work"}],"steps":[
            agent_step("write", analyst, json!({})), step,
            agent_step("after", analyst, json!({"dependencies":["review"]}))]});
        let (mut e, root, manager) = managed_by(
            directory.path(),
            script,
            document,
            "software-development.agent-gpt-6-2-sol-team-manager:26",
        );
        let judge = Arc::new(Judge::default());
        e.domain_reader = Some(judge.clone());
        Self {
            _directory: directory,
            e,
            root,
            manager,
            judge,
        }
    }
    fn silent(self) -> Self {
        self.e
            .grant_approval(&self.root, grant("request"), "grant", &person(&self.e))
            .unwrap();
        self
    }
    fn say(&self, overlay: Value) {
        *self.judge.overlay.lock().unwrap() = overlay;
    }
    fn during(&self, change: impl FnOnce(&Engine) + Send + 'static) {
        *self.judge.during.lock().unwrap() = Some(Box::new(change));
    }
    fn step(&self, key: &str) -> Value {
        let run = runtime(&self.e, &self.root)["runtime"].clone();
        run["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["step"] == key)
            .unwrap()
            .clone()
    }
    /// The codes of the refused decision calls, in order.
    fn refusals(&self) -> Vec<String> {
        records(&self.e, "controller_tool_call")
            .iter()
            .filter(|row| row.data["method"] == "workflow.decision.accept")
            .filter_map(|row| row.data["error"]["code"].as_str().map(str::to_owned))
            .collect()
    }
    /// Drives until the reviewed step waits for its decision and the manager rests.
    fn settle(&self) {
        for _ in 0..60 {
            drive(&self.e, 5);
            let state = controller(&self.e, &self.manager);
            let resting = matches!(
                state["run_state"].as_str(),
                Some("waiting" | "needs_attention")
            );
            if resting && self.step("review")["status"] == "waiting_confirmation" {
                return;
            }
        }
        panic!("{}", self.trace());
    }
    fn until(&self, reached: impl Fn(&Self) -> bool) {
        for _ in 0..300 {
            if reached(self) {
                return;
            }
            drive(&self.e, 1);
        }
        panic!("{}", self.trace());
    }
    fn trace(&self) -> String {
        let mut text = String::new();
        for row in records(&self.e, "controller_tool_call") {
            let data = &row.data;
            text += &format!("{} {} {}\n", data["method"], data["status"], data["error"]);
        }
        for key in ["write", "review", "after"] {
            let step = self.step(key);
            text += &format!("{key} {} {}\n", step["status"], step["reason"]);
        }
        let state = controller(&self.e, &self.manager);
        let actions = self
            .e
            .query("query.orchestration", &json!({"id":self.manager}), 1)
            .map(|view| view["decisions"].clone());
        text + &format!("{} {} {actions:?}", state["run_state"], state["reason"])
    }
    fn undecided(&self) {
        assert!(records(&self.e, "workflow_confirmation").is_empty());
        assert_eq!(self.step("review")["status"], "waiting_confirmation");
    }
}

#[test]
fn a_silent_run_finishes_without_a_person_and_says_who_decided() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({})).silent();
    for _ in 0..60 {
        drive(&case.e, 5);
        if runtime(&case.e, &case.root)["runtime"]["status"] == "completed" {
            break;
        }
    }
    assert_eq!(case.refusals(), Vec::<String>::new());
    assert_eq!(
        runtime(&case.e, &case.root)["runtime"]["status"],
        "completed",
        "{} {}",
        case.trace(),
        script.wakeups().last().unwrap()["possible_actions"]
    );
    let decided = records(&case.e, "workflow_confirmation");
    assert_eq!(decided.len(), 1);
    let data = &decided[0].data;
    assert_eq!(data["actor"]["kind"], "delegate");
    assert_eq!(data["actor"]["controller_id"], case.manager);
    assert_eq!(data["actor"]["on_behalf_of"]["subject_id"], "keeper");
    assert!(data["operator"].is_null(), "never a person's signature");
    assert_eq!(data["opinion"]["conclusion"], "accept");
    let history = records(&case.e, "workflow_pending_decision");
    assert_eq!(history.len(), 1, "nobody was asked");
    assert_eq!(history[0].data["decided_by"]["kind"], "delegate");
    assert!(records(&case.e, "workflow_human_decision").is_empty());
    let step: StepExecution = serde_json::from_value(case.step("review")).unwrap();
    assert!(case.e.confirmation_stands(&case.root, data, &step).unwrap());
    // Revoking later ends the authority, not the decisions it carried.
    let mut forged = data.clone();
    forged["at"] = json!(now_ms() + 60_000);
    let revoked = case
        .e
        .revoke_approval(&case.root, "revoke", &person(&case.e));
    assert!(
        revoked.is_err(),
        "a finished run has nothing left to revoke"
    );
    forged["actor"]["on_behalf_of"]["subject_id"] = json!("someone");
    assert!(
        !case
            .e
            .confirmation_stands(&case.root, &forged, &step)
            .unwrap()
    );
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn a_run_without_a_grant_still_asks_a_person() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({}));
    case.settle();
    case.undecided();
    let asked = records(&case.e, "workflow_pending_decision");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].data["status"], "pending");
    let stored = case.e.store.snapshot().unwrap();
    let root = stored.configuration(&case.root).unwrap();
    assert!(root.data.get("approval_grant").is_none());
}

#[test]
fn only_the_person_who_submitted_can_grant_and_only_a_person_can_revoke() {
    let script = Script::new(|_| Move::Hold, |_, _| unreachable!());
    let case = Case::new(&script, json!({}));
    let project = case.e.store.project_id();
    let refused = |grant: ApprovalGrant, context: &InvocationContext| {
        let error = case.e.grant_approval(&case.root, grant, &id(), context);
        error.unwrap_err().code
    };
    let manager = InvocationContext::workflow(
        WorkflowActor::Controller {
            controller_id: case.manager.clone(),
            session_id: "s".into(),
            turn_id: "t".into(),
            epoch: 1,
        },
        project.clone(),
    );
    assert_eq!(refused(grant("r"), &manager), "permission_denied");
    let frame = InvocationContext::domain_frame(project.clone(), "package".into());
    assert_eq!(refused(grant("r"), &frame), "permission_denied");
    let other = InvocationContext::operator(project, "other".into(), "host");
    refused(grant("r"), &other);
    let mut ended = grant("r");
    ended.revoked_at = Some(5);
    refused(ended, &person(&case.e));
    let case = case.silent();
    assert_eq!(
        case.e
            .revoke_approval(&case.root, "no", &manager)
            .unwrap_err()
            .code,
        "permission_denied"
    );
    let ended = case
        .e
        .revoke_approval(&case.root, "yes", &person(&case.e))
        .unwrap();
    let again = case
        .e
        .grant_approval(&case.root, grant("request"), "again", &person(&case.e))
        .unwrap();
    assert_eq!(again, ended, "a repeated submission revives nothing");
    assert!(!case.e.silent_run(&case.root).unwrap());
}

#[test]
fn nobody_but_the_manager_of_the_granted_root_can_decide() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({})).silent();
    case.say(json!({"conclusion":"needs_decision"}));
    case.settle();
    case.say(Value::Null);
    let run = case.step("review");
    let project = case.e.store.project_id();
    for actor in [
        WorkflowActor::Human,
        WorkflowActor::Driver {
            driver_id: "d".into(),
            epoch: 1,
        },
        WorkflowActor::Segment {
            authorization_id: "s".into(),
        },
        WorkflowActor::Controller {
            controller_id: "another".into(),
            session_id: "s".into(),
            turn_id: "t".into(),
            epoch: 1,
        },
    ] {
        let command = Command {
            command_id: id(),
            target: Some(case.root.clone()),
            expected_revision: Some(1),
            payload: json!({"execution_id":run["id"],"input_digest":run["input_digest"],"outputs":run["outputs"],"reason":"r"}),
        };
        let context = InvocationContext::workflow(actor, project.clone());
        assert!(
            case.e
                .execute_in_context("workflow.decision.accept", command, &context)
                .is_err()
        );
    }
    case.undecided();
}

#[test]
fn a_grant_of_another_root_decides_nothing_here() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({}));
    let other = start(&case.e, document());
    case.e
        .grant_approval(&other, grant("other"), "grant", &person(&case.e))
        .unwrap();
    assert!(case.e.silent_run(&other).unwrap());
    assert!(!case.e.silent_run(&case.root).unwrap());
    case.settle();
    case.undecided();
}

#[test]
fn a_revocation_during_the_decision_wins() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({})).silent();
    let (root, keeper) = (case.root.clone(), person(&case.e));
    case.during(move |e| {
        e.revoke_approval(&root, "revoke", &keeper).unwrap();
    });
    case.settle();
    case.undecided();
    assert_eq!(case.refusals(), ["approval_grant_inactive"]);
    let asked = records(&case.e, "workflow_pending_decision");
    assert_eq!(asked.len(), 1, "the run goes on as an interactive one");
    assert_eq!(asked[0].data["status"], "pending");
}

#[test]
fn a_message_that_arrives_during_the_decision_is_read_first() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({})).silent();
    let manager = case.manager.clone();
    case.during(move |e| {
        cmd(
            e,
            "orchestration.input",
            Some(&manager),
            json!({"input":"先等一下，核对附件"}),
        )
        .unwrap();
    });
    case.until(|case| !case.refusals().is_empty());
    // The message also changes the manager's own record, so either check may see it first.
    assert!(matches!(
        case.refusals()[0].as_str(),
        "revision_conflict" | "unread_messages"
    ));
    assert!(records(&case.e, "workflow_confirmation").is_empty());
}

#[test]
fn evidence_that_arrives_during_the_decision_is_judged_again() {
    let script = copying(|_| {});
    let case = Case::new(&script, json!({})).silent();
    let (root, judge) = (case.root.clone(), case.judge.clone());
    case.during(move |e| {
        let plan = runtime(e, &root)["runtime"]["active_plan_revision_id"].clone();
        cmd(e, "workflow.materials.import", Some(&root), json!({"plan_revision_id":plan,
            "delivery_ref":"fixture-delivery-object:1","value":{"found":"反例"},"source":"核对","reason":"新证据"})).unwrap();
        *judge.overlay.lock().unwrap() =
            json!({"conclusion":"needs_decision","reasons":["反例是否在范围内"]});
    });
    case.settle();
    case.undecided();
    assert_eq!(case.refusals(), ["person_required"]);
}

#[test]
fn a_decision_on_an_older_opinion_or_output_is_refused() {
    for (key, value, code) in [
        (
            "opinion_digest",
            json!("read before the last review"),
            "opinion_changed",
        ),
        ("outputs", json!({"result":"older"}), "blocked"),
    ] {
        let script = copying(move |entry| entry["arguments"][key] = value.clone());
        let case = Case::new(&script, json!({})).silent();
        case.until(|case| !case.refusals().is_empty());
        case.undecided();
        assert_eq!(
            case.refusals().first().map(String::as_str),
            Some(code),
            "{key}"
        );
    }
}

#[test]
fn only_an_accepting_opinion_reaches_the_manager_as_a_decision() {
    let rejected = json!({"conclusion":"reject","blocking":[{"id":"K1","reason":"缺少一项依据","responsible_step":"write"}]});
    for (overlay, reason) in [
        (rejected, None),
        (
            json!({"conclusion":"needs_decision","reasons":["按哪一版口径"]}),
            Some("按哪一版口径"),
        ),
        (
            json!({"criteria":[{"id":"K1","verdict":"not_reviewed","evidence":[]}]}),
            Some("判据 K1"),
        ),
        (
            json!({"deferred":[{"item":"稍后核对","owner_step":"nowhere"}]}),
            Some("没有后续步骤"),
        ),
    ] {
        let script = copying(|_| {});
        let case = Case::new(&script, json!({})).silent();
        case.say(overlay.clone());
        if reason.is_some() {
            case.settle();
        } else {
            case.until(|case| {
                let calls = records(&case.e, "controller_tool_call");
                calls
                    .iter()
                    .any(|row| row.data["method"] == "workflow.step.rework")
            });
        }
        assert!(
            records(&case.e, "workflow_confirmation").is_empty(),
            "{overlay}"
        );
        assert!(
            records(&case.e, "workflow_pending_decision").is_empty(),
            "nobody is asked"
        );
        assert!(
            case.refusals().is_empty(),
            "it was never offered: {overlay}"
        );
        let state = controller(&case.e, &case.manager);
        match reason {
            Some(reason) => {
                assert_eq!(state["run_state"], "needs_attention", "{state}");
                assert!(
                    state["reason"].as_str().unwrap().contains(reason),
                    "{state}"
                );
            }
            None => assert_eq!(state["status"], "active", "{state}"),
        }
    }
}

#[test]
fn a_step_kept_for_a_person_stops_a_silent_run_with_its_rule() {
    let script = copying(|_| {});
    let case = Case::new(
        &script,
        json!({"tags":["decision-authority:human:章程第四条"]}),
    )
    .silent();
    case.settle();
    case.undecided();
    let state = controller(&case.e, &case.manager);
    assert_eq!(state["run_state"], "needs_attention");
    assert!(state["reason"].as_str().unwrap().contains("章程第四条"));
    // A person can still decide it, exactly as in an interactive run.
    let run = case.step("review");
    cmd(
        &case.e,
        "workflow.step.confirm",
        Some(&case.root),
        json!({"execution_id":run["id"],
        "input_digest":run["input_digest"],"outputs":run["outputs"],"reason":"同意"}),
    )
    .unwrap();
    assert_eq!(
        records(&case.e, "workflow_confirmation")[0].data["actor"]["kind"],
        "human"
    );
}

#[test]
fn a_reviewer_who_also_produced_the_work_cannot_support_a_decision() {
    let script = copying(|_| {});
    let role =
        json!({"executor":{"type":"agent","role_ref":"software-development.role-analyst:2"}});
    let case = Case::new(&script, role).silent();
    case.settle();
    case.undecided();
    assert_eq!(
        case.refusals().first().map(String::as_str),
        Some("separation_of_duties")
    );
}

#[test]
fn delegated_work_decides_under_its_delegators_grant_until_that_is_revoked() {
    for revoked in [false, true] {
        let script = copying(|_| {});
        let case = Case::new(&script, json!({}));
        let owner = runtime(&case.e, &case.root)["runtime"]["owner_id"].clone();
        let put = |key: String, value: Value| {
            case.e
                .store
                .extension_state_put(workflow_delegation::NAMESPACE, &key, None, &value)
                .unwrap();
        };
        put(
            format!("parent:{}", owner.as_str().unwrap()),
            json!({"id":"ticket"}),
        );
        put(
            "in:ticket".into(),
            json!({"id":"ticket","source":"delegator","root":"delegating-root","status":"running"}),
        );
        *case.judge.origin.lock().unwrap() = Some(grant("request"));
        let seen = case
            .e
            .effective_approval_grant(&case.root)
            .unwrap()
            .unwrap();
        assert_eq!(seen.inherited_from.unwrap().project_id, "delegator");
        if revoked {
            let judge = case.judge.clone();
            case.during(move |_| {
                let mut ended = grant("request");
                ended.revoked_at = Some(now_ms());
                *judge.origin.lock().unwrap() = Some(ended);
            });
        }
        case.until(|case| {
            !case.refusals().is_empty() || !records(&case.e, "workflow_confirmation").is_empty()
        });
        if revoked {
            case.undecided();
            assert_eq!(case.refusals(), ["approval_grant_inactive"]);
            let here = case.e.revoke_approval(&case.root, "r", &person(&case.e));
            assert_eq!(here.unwrap_err().code, "approval_grant_inherited");
        } else {
            let decided = records(&case.e, "workflow_confirmation").remove(0);
            let origin = &decided.data["actor"]["grant"]["inherited_from"];
            assert_eq!(origin["root_instance_id"], "delegating-root");
        }
    }
}
