use super::*;
use std::cell::RefCell;

/// Answers like the Host and keeps what it was asked.
struct Host {
    asked: RefCell<Vec<(String, Value)>>,
    receiver: Value,
    repair: Value,
    sources: Value,
    revision: u64,
    /// The digest of the issue the receiving project accepted first in this round.
    accepted: &'static str,
}

impl Host {
    fn new() -> Self {
        Self {
            asked: RefCell::default(),
            receiver: json!({"policy_id":"receiver","revision":4,"ready":true,"title":"源码"}),
            repair: json!({"digest":"d1","issue":{"cause":"x"}}),
            sources: json!({"platform":{"repository":"o/platform","project_id":"q"},
                "process":{"repository":"o/package","reason":"没有项目连接 o/package"}}),
            revision: 3,
            accepted: "d1",
        }
    }
    fn answer(&self, method: &str, params: Value) -> Result<Value> {
        self.asked
            .borrow_mut()
            .push((method.into(), params.clone()));
        Ok(match (method, params["view"].as_str()) {
            (QUERY, Some("experience")) => {
                json!({"revision":7,"data":RsiPreferences::new_project()})
            }
            (QUERY, Some("finding")) => {
                json!({"id":params["id"],"revision":self.revision,"data":{"category":"platform"},"repair":self.repair})
            }
            (QUERY, Some("source_projects")) => self.sources.clone(),
            (QUERY, Some("receiver")) => self.receiver.clone(),
            (QUERY, Some("findings")) if params["project_id"] == "broken" => {
                return Err(err("storage", "离线"));
            }
            (QUERY, Some("findings")) => {
                json!({"items":[{"id":"f1","data":{"cause":"原因","status":"classified","latest":"evidence"}}]})
            }
            (CONFIGURE, _) => json!({"revision":9}),
            (DECIDE, _) if params["payload"]["repair"].is_object() => {
                json!({"request_id":"request-1","digest":self.accepted})
            }
            _ => json!({"accepted":true}),
        })
    }
    fn plan(&self, operation: &str, input: Value) -> Result<Value> {
        plan(&|m, p| self.answer(m, p), operation, "op", &input)
    }
}

#[test]
fn every_operation_is_discoverable_and_described() {
    let mut rows = vec![];
    register(&mut rows);
    let operations: Vec<_> = rows
        .iter()
        .map(|r| r["operation"].as_str().unwrap())
        .collect();
    assert_eq!(
        operations,
        ["overview", "inspect", "preferences", "decide", "hand_over"]
    );
    let host = Host::new();
    for row in rows {
        assert_eq!(row["route"], "improvement");
        // A registered operation is never answered as unknown.
        let answer = host.plan(row["operation"].as_str().unwrap(), json!({}));
        assert!(answer.is_ok() || answer.unwrap_err().code != "unsupported");
    }
}

#[test]
fn reading_is_limited_to_the_named_views() {
    let host = Host::new();
    let ok = host
        .plan(
            "inspect",
            json!({"project_id":"p","view":"findings","status":"waiting"}),
        )
        .unwrap();
    assert_eq!(ok["kind"], "read");
    assert!(
        host.plan(
            "inspect",
            json!({"project_id":"p","view":"rollback_preview"})
        )
        .is_err()
    );
    assert!(host.plan("inspect", json!({"view":"findings"})).is_err());
}

#[test]
fn preferences_change_only_the_named_settings_of_the_read_revision() {
    let host = Host::new();
    let planned = host
        .plan(
            "preferences",
            json!({"project_id":"p","changes":{"auto_adopt":true,"observe":false}}),
        )
        .unwrap();
    let params = &planned["params"];
    assert_eq!(params["expected_revision"], 7);
    let mut expected = json!(RsiPreferences::new_project());
    expected["auto_adopt"] = json!(true);
    expected["observe"] = json!(false);
    assert_eq!(params["payload"]["preferences"], expected);
    for changes in [
        json!({}),
        json!({"observe":"yes"}),
        json!({"budget_unlimited":true}),
        json!({"repair_project":"q"}),
    ] {
        assert!(
            host.plan("preferences", json!({"project_id":"p","changes":changes}))
                .is_err()
        );
    }
}

#[test]
fn a_decision_names_the_finding_revision_the_operator_reviews() {
    let host = Host::new();
    let decision =
        json!({"action":"judge","category":"external","disposition":"none","reason":"额度用尽"});
    let planned = host
        .plan(
            "decide",
            json!({"project_id":"p","finding_id":"f1","decision":decision}),
        )
        .unwrap();
    assert_eq!(planned["kind"], "change");
    assert_eq!(planned["params"]["target"], "f1");
    assert_eq!(planned["params"]["expected_revision"], 3);
    assert_eq!(planned["params"]["payload"]["finding"], decision);
    // Linking a request by hand would skip the acceptance of the other project.
    let forged = json!({"action":"hand_over","project_id":"q","request_id":"r","digest":"d"});
    assert!(
        host.plan(
            "decide",
            json!({"project_id":"p","finding_id":"f1","decision":forged})
        )
        .is_err()
    );
}

#[test]
fn a_hand_over_is_accepted_by_the_target_before_the_finding_records_it() {
    let mut host = Host::new();
    let input = json!({"project_id":"p","finding_id":"f1"});
    let ready = host.plan("hand_over", input.clone()).unwrap();
    // The project follows from the repository. Nobody names it.
    assert_eq!(ready["target"], "q");
    assert_eq!(ready["repository"], "o/platform");
    let mut named = input.clone();
    named["target_project_id"] = json!("other");
    assert!(host.plan("hand_over", named).is_err());
    assert!(ready.get("accepting_policy").is_none());
    host.receiver = json!({"policy_id":"receiver","revision":0,"ready":false,"title":"源码",
        "selection_ref":"s:2","policy":{"enabled":true}});
    let planned = host.plan("hand_over", input.clone()).unwrap();
    assert_eq!(
        planned["accepting_policy"]["payload"]["selection_ref"],
        "s:2"
    );
    host.asked.borrow_mut().clear();
    let done = deliver(&|m, p| host.answer(m, p), "op", &planned).unwrap();
    assert_eq!(done["request_id"], "request-1");
    let asked = host.asked.borrow();
    let methods: Vec<_> = asked.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(methods, [QUERY, CONFIGURE, DECIDE, DECIDE]);
    assert_eq!(asked[2].1["project_id"], "q");
    assert_eq!(asked[2].1["expected_revision"], 9);
    assert_eq!(asked[3].1["project_id"], "p");
    assert_eq!(
        asked[3].1["payload"]["finding"],
        json!({"action":"hand_over","project_id":"q","request_id":"request-1","digest":"d1"})
    );
    drop(asked);
    // An earlier try was accepted but never recorded here, and the issue moved on since: the
    // finding records what was accepted.
    host.accepted = "d0";
    deliver(&|m, p| host.answer(m, p), "again", &planned).unwrap();
    let linked = host.asked.borrow().last().unwrap().1.clone();
    assert_eq!(linked["payload"]["finding"]["digest"], "d0");
    host.receiver = json!({"ready":false,"reason":"该项目不能承接平台改进"});
    assert_eq!(
        host.plan("hand_over", input.clone()).unwrap_err().message,
        "该项目不能承接平台改进"
    );
    host.sources["platform"] = json!({"reason":"没有项目连接 o/platform"});
    assert_eq!(
        host.plan("hand_over", input.clone()).unwrap_err().message,
        "没有项目连接 o/platform"
    );
    host.repair = Value::Null;
    assert!(host.plan("hand_over", input).is_err());
}

#[test]
fn a_finding_that_changed_during_the_approval_is_not_left_half_handed_over() {
    let mut host = Host::new();
    let input = json!({"project_id":"p","finding_id":"f1"});
    let planned = host.plan("hand_over", input).unwrap();
    // It was counted once more: the same content, under its present revision.
    host.revision = 5;
    host.asked.borrow_mut().clear();
    deliver(&|m, p| host.answer(m, p), "op", &planned).unwrap();
    let linked = host.asked.borrow().last().unwrap().1.clone();
    assert_eq!(linked["expected_revision"], 5);
    // Its content changed, or it no longer waits for a repair: nobody is asked to accept it.
    for repair in [json!({"digest":"d2"}), Value::Null] {
        host.repair = repair;
        host.asked.borrow_mut().clear();
        let refused = deliver(&|m, p| host.answer(m, p), "op", &planned).unwrap_err();
        assert_eq!(refused.code, "revision_conflict");
        assert!(host.asked.borrow().iter().all(|(m, _)| m == QUERY));
    }
}

#[test]
fn the_overview_shows_every_project_even_when_one_cannot_be_read() {
    let host = Host::new();
    let seen = overview(
        &|m, p| host.answer(m, p),
        &[("broken".into(), json!("甲")), ("fine".into(), json!("乙"))],
    );
    assert_eq!(seen["projects"][0]["unavailable"]["code"], "storage");
    assert_eq!(seen["projects"][1]["title"], "乙");
    let first = &seen["projects"][1]["waiting"][0];
    assert_eq!(first["finding_id"], "f1");
    assert_eq!(first["cause"], "原因");
    assert!(first.get("latest").is_none());
}
