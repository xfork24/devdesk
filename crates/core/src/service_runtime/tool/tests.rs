//! Definitions a deployment may use, and what becomes of one call.
use super::{calls::*, *};

fn definition() -> Value {
    json!({
        "kind":"atomic","description":"领用库存",
        "parameters":{"type":"object","additionalProperties":false,"required":["item","count"],
            "properties":{
                "item":{"type":"string","enum":["bolt","nut"]},
                "count":{"type":"integer","minimum":1,"maximum":3},
                "why":{"type":"string","maxLength":40}}},
        "resources":["bolt","nut","issued"],
        "changes":[{"resource":{"parameter":"item"},"delta":{"parameter":"count","times":-1}},
            {"resource":"issued","delta":{"parameter":"count"}}],
        "reason":"why","max_calls":2
    })
}
fn inventory() -> Value {
    json!({"bolt":5,"nut":5,"issued":0,"secret":9})
}
fn stock() -> Value {
    json!({"bolt":{"available":5,"revision":1},"nut":{"available":1,"revision":4},
        "issued":{"available":0,"revision":1}})
}
fn checked(value: &Value) -> Result<()> {
    check(value, &inventory(), |_| true)
}
fn round() -> Value {
    json!({"id":"r","round":{"id":"one","role":"clerk","turn":1,"input":{},
        "binding":{"principal":"agent","tools":{"issue":definition()}}}})
}
fn ask(r: &mut Value, parameters: Value, stock: &Value) -> Result<String> {
    let tool = Tool::read(&definition())?;
    let moves = tool.moves(&parameters, |_, _| Ok(()))?;
    propose(r, "issue", &tool, &parameters, moves, stock, 10).map(|(id, _)| id)
}
fn person(name: &str) -> Value {
    json!({"principal":name,"role":"approver"})
}
fn call<'a>(r: &'a mut Value, id: &str) -> &'a mut Value {
    &mut r["round"]["calls"][id]
}
fn approve(r: &mut Value, id: &str, who: &str) -> Result<Value> {
    let digest = subject(r, id)["digest"].clone();
    decide(r, id, &digest, person(who), None, 20).map(|(made, _)| made)
}

#[test]
fn a_definition_that_some_call_could_break_is_refused() {
    checked(&definition()).unwrap();
    checked(&json!({"kind":"input"})).unwrap();
    let broken: [(&str, Value, &str); 15] = [
        (
            "/parameters",
            json!({"type":"object","properties":{},"additionalProperties":false,"patternProperties":{".*":{}}}),
            "列出全部参数",
        ),
        (
            "/changes/0/resource/parameter",
            json!("thing"),
            "thing 不存在",
        ),
        (
            "/changes/0/delta/parameter",
            json!("item"),
            "type 不是 integer",
        ),
        (
            "/changes/1/resource",
            json!("secret"),
            "resources 之外的 secret",
        ),
        ("/changes/1/resource", json!("bolt "), "resources 之外"),
        (
            "/parameters/properties/item/enum",
            json!(["bolt", "secret"]),
            "之外的 secret",
        ),
        (
            "/parameters/properties/item",
            json!({"type":"string","maxLength":9}),
            "enum",
        ),
        (
            "/parameters/properties/count",
            json!({"type":"integer","minimum":1}),
            "maximum",
        ),
        (
            "/parameters/properties/why",
            json!({"type":"string"}),
            "maxLength 或 enum",
        ),
        (
            "/parameters/properties/why",
            json!({"type":"object"}),
            "type 须为",
        ),
        (
            "/parameters/required",
            json!(["item"]),
            "count 须列入 required",
        ),
        (
            "/parameters/additionalProperties",
            json!(true),
            "additionalProperties",
        ),
        (
            "/resources",
            json!(["bolt", "nut", "issued", "gold"]),
            "agent_inventory",
        ),
        ("/max_calls", json!(0), "max_calls"),
        (
            "/changes/0/delta/times",
            json!(i64::MAX),
            "得不出有效的数量",
        ),
    ];
    for (path, value, reason) in broken {
        let mut wrong = definition();
        *wrong.pointer_mut(path).unwrap() = value;
        let error = checked(&wrong).expect_err(path);
        assert_eq!(error.code, "invalid_agent_tool");
        assert!(error.message.contains(reason), "{path}: {}", error.message);
    }
    let mut extra = definition();
    extra["address"] = json!("https://example.test");
    assert!(checked(&extra).unwrap_err().message.contains("address"));
    assert!(check(&definition(), &inventory(), |_| false).is_err());
}

#[test]
fn the_form_without_parameters_says_what_to_write() {
    let old = json!({"kind":"atomic","changes":[{"resource":"bolt","expected":1,"delta":-1}]});
    let text = checked(&old).unwrap_err().message;
    for word in ["expected", "parameters", "resources", "max_calls"] {
        assert!(text.contains(word), "{text}");
    }
}

#[test]
fn parameters_reach_only_what_the_definition_names() {
    let tool = Tool::read(&definition()).unwrap();
    let ok = |_: &Value, _: &Value| Ok(());
    let moves = tool
        .moves(&json!({"item":"nut","count":2,"why":"issued +5"}), ok)
        .unwrap();
    let shown: Vec<_> = moves
        .iter()
        .map(|m| (m.resource.as_str(), m.delta))
        .collect();
    assert_eq!(shown, [("nut", -2), ("issued", 2)]);
    // Even a validator that lets everything pass opens nothing else.
    for bad in [
        json!({"item":"secret","count":1}),
        json!({"item":"nut","count":1.0}),
        json!({"item":"nut","count":"1"}),
        json!({"count":1}),
        json!({"item":"issued","count":1}),
    ] {
        let error = tool.moves(&bad, ok).unwrap_err();
        assert_eq!(error.code, "invalid_tool_parameters", "{bad}");
    }
}

#[test]
fn the_same_effect_is_the_same_call() {
    let mut r = round();
    let first = ask(&mut r, json!({"item":"bolt","count":1,"why":"a"}), &stock()).unwrap();
    let again = ask(&mut r, json!({"item":"bolt","count":1,"why":"b"}), &stock()).unwrap();
    assert_eq!(first, again);
    assert_eq!(call(&mut r, &first)["reason"], "a");
    let other = ask(&mut r, json!({"item":"bolt","count":2}), &stock()).unwrap();
    assert_ne!(first, other);
    let error = ask(&mut r, json!({"item":"bolt","count":3}), &stock()).unwrap_err();
    assert_eq!(error.code, "tool_calls_exhausted");
    let mut r = round();
    let error = ask(&mut r, json!({"item":"nut","count":2}), &stock()).unwrap_err();
    assert_eq!(error.code, "insufficient_capacity");
    assert!(error.message.contains("nut 现有 1"));
    assert!(r["round"]["calls"].is_null());
}

#[test]
fn an_approval_counts_for_what_was_seen_and_for_nothing_else() {
    let mut r = round();
    let mut now = stock();
    let id = ask(&mut r, json!({"item":"bolt","count":1}), &now).unwrap();
    let old = subject(&r, &id)["digest"].clone();
    now["issued"] = json!({"available":7,"revision":2});
    assert_eq!(refresh(call(&mut r, &id), &now, true, 11).unwrap(), None);
    let error = decide(&mut r, &id, &old, person("a"), None, 12).unwrap_err();
    assert_eq!(error.code, "approval_mismatch");
    assert!(write(call(&mut r, &id)).is_err());
    let made = approve(&mut r, &id, "a").unwrap();
    assert_eq!(approve(&mut r, &id, "a").unwrap(), made);
    assert_eq!(
        approve(&mut r, &id, "b").unwrap_err().code,
        "approval_conflict"
    );
    let group = write(call(&mut r, &id)).unwrap();
    assert_eq!(
        group["changes"][1],
        json!({"resource":"issued","expected":2,"delta":1})
    );
    // Nothing moved, so it still counts. Then somebody else writes.
    assert_eq!(refresh(call(&mut r, &id), &now, true, 21).unwrap(), None);
    now["issued"] = json!({"available":9,"revision":3});
    assert_eq!(
        refresh(call(&mut r, &id), &now, true, 22).unwrap(),
        Some(MOVED)
    );
    let seen = call(&mut r, &id).clone();
    assert_eq!(
        (&seen["state"], &seen["revision"]),
        (&json!("pending"), &json!(2))
    );
    assert_eq!(
        (&seen["changes"][1]["before"], &seen["changes"][1]["after"]),
        (&json!(9), &json!(10))
    );
    assert_eq!(seen["earlier"][0]["reason"], MOVED);
    assert_eq!(answer(&id, &seen)["asked_again"], MOVED);
}

#[test]
fn an_approval_ends_with_the_right_of_its_approver_and_with_the_turn() {
    let mut r = round();
    let id = ask(&mut r, json!({"item":"bolt","count":1}), &stock()).unwrap();
    let first = subject(&r, &id)["digest"].clone();
    approve(&mut r, &id, "a").unwrap();
    assert_eq!(
        refresh(call(&mut r, &id), &stock(), false, 30).unwrap(),
        Some(REVOKED)
    );
    // The balances are the same as before, yet the old answer does not fit the new question.
    assert_eq!(
        decide(&mut r, &id, &first, person("a"), None, 31)
            .unwrap_err()
            .code,
        "approval_mismatch"
    );
    approve(&mut r, &id, "b").unwrap();
    end_turn(&mut r["round"], false, 40);
    assert!(waiting(&r["round"]));
    assert_eq!(call(&mut r, &id)["earlier"][1]["reason"], TURN_ENDED);
}

#[test]
fn an_agent_that_leaves_to_wait_keeps_the_answer_that_came_meanwhile() {
    let mut r = round();
    let id = ask(&mut r, json!({"item":"bolt","count":1}), &stock()).unwrap();
    let asked = call(&mut r, &id)["asked_at"].as_u64().unwrap();
    r["round"]["claimed_at"] = json!(asked);
    approve(&mut r, &id, "a").unwrap();
    assert!(crate::service_runtime::turn::awaited(&r["round"]));
    end_turn(&mut r["round"], true, 40);
    assert_eq!(call(&mut r, &id)["state"], "approved");
    // The next turn knew of the approval and leaves without having used it.
    r["round"]["claimed_at"] = json!(asked + 1);
    assert!(!crate::service_runtime::turn::awaited(&r["round"]));
    end_turn(&mut r["round"], true, 50);
    assert!(waiting(&r["round"]));
}

#[test]
fn a_refusal_is_final_and_reaches_the_agent() {
    let mut r = round();
    let id = ask(&mut r, json!({"item":"bolt","count":1}), &stock()).unwrap();
    let digest = subject(&r, &id)["digest"].clone();
    let no = |r: &mut Value, why| decide(r, &id, &digest, person("a"), Some(why), 20);
    let made = no(&mut r, "盘点中").unwrap();
    assert!(made.1);
    assert_eq!(no(&mut r, "盘点中").unwrap(), (made.0, false));
    assert_eq!(no(&mut r, "别的").unwrap_err().code, "approval_conflict");
    assert_eq!(
        approve(&mut r, &id, "a").unwrap_err().code,
        "approval_conflict"
    );
    let told = answer(&id, call(&mut r, &id));
    assert_eq!(
        (&told["status"], &told["reason"]),
        (&json!("rejected"), &json!("盘点中"))
    );
    assert!(!waiting(&r["round"]));
}

#[test]
fn a_change_without_cover_can_be_refused_but_not_approved() {
    let mut r = round();
    let id = ask(&mut r, json!({"item":"nut","count":1}), &stock()).unwrap();
    let mut now = stock();
    now["nut"] = json!({"available":0,"revision":5});
    refresh(call(&mut r, &id), &now, true, 11).unwrap();
    assert_eq!(call(&mut r, &id)["changes"][0]["after"], -1);
    assert_eq!(
        approve(&mut r, &id, "a").unwrap_err().code,
        "insufficient_capacity"
    );
    let digest = subject(&r, &id)["digest"].clone();
    decide(&mut r, &id, &digest, person("a"), Some("没有库存"), 12).unwrap();
}

#[test]
fn a_rollback_gives_back_what_the_request_added_and_keeps_the_rest() {
    let group = |delta: i64| json!([{"resource":"bolt","delta":delta}]);
    let undo = remember(&Value::Null, &group(-2)).unwrap();
    let undo = remember(&undo, &group(-1)).unwrap();
    // Others have written in between and after it.
    let now = json!({"bolt":{"available":40,"revision":9}});
    assert_eq!(
        inverse(&undo, &now).unwrap(),
        json!([{"resource":"bolt","delta":3,"expected":9,"before":40,"after":43}])
    );
    let even = remember(&undo, &group(3)).unwrap();
    assert_eq!(inverse(&even, &now).unwrap(), json!([]));
    // What a request wrote before tools took parameters is still owed, and nothing unreadable
    // counts as nothing.
    let old = json!({"bolt":{"resource":"bolt","delta":2,"expected":4}});
    assert_eq!(inverse(&old, &now).unwrap()[0]["delta"], 2);
    let both = remember(&old, &group(-1)).unwrap();
    assert_eq!(inverse(&both, &now).unwrap()[0]["delta"], 3);
    let unknown = inverse(&json!({"bolt":"two"}), &now).unwrap_err();
    assert_eq!(unknown.code, "invalid_delta");
}
