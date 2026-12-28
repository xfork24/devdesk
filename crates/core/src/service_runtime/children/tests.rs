use super::{private::*, *};

fn child(key: &str, revision: u64, status: &str) -> Value {
    json!({"id":format!("{key}{revision}"),"call_key":key,"call_revision":revision,"status":status,
        "step":0,"told":true})
}

fn names(calls: &[(&str, u64)]) -> Vec<Value> {
    calls
        .iter()
        .map(|(key, n)| json!({"call_key":key,"call_revision":n}))
        .collect()
}

#[test]
fn a_step_names_one_child_or_a_list() {
    let one = json!({"kind":"call","call_key":"a","call_revision":1});
    assert!(group(&one).unwrap().is_none());
    assert!(
        group(&json!({"kind":"business","calls":3}))
            .unwrap()
            .is_none()
    );
    let list = json!({"kind":"call","until":"first","calls":[
        {"call_key":"a","call_revision":1,"service":"s"},{"call_key":"b","call_revision":2}]});
    let found = group(&list).unwrap().unwrap();
    assert_eq!(found.until, Until::First);
    assert_eq!(
        found.calls[0],
        json!({"kind":"call","call_key":"a","call_revision":1,"service":"s"}),
        "each is the step of its own it could have been"
    );
    for wrong in [
        json!({"kind":"call","calls":[]}),
        json!({"kind":"call","calls":{}}),
        json!({"kind":"call","calls":[{"call_key":"a"}]}),
        json!({"kind":"call","calls":[{"call_key":"","call_revision":1}]}),
        json!({"kind":"call","calls":names(&[("a", 1), ("a", 2)])}),
        json!({"kind":"call","calls":names(&[("a", 1)]),"until":"some"}),
        json!({"kind":"call","calls":names(&[("a", 1)]),"service":"s"}),
    ] {
        let refused = group(&wrong).unwrap_err();
        assert_eq!(refused.code, "domain_service_protocol", "{wrong}");
    }
}

#[test]
fn the_parent_goes_on_when_all_or_the_first_have_come_to_rest() {
    for (statuses, all, first) in [
        (["running", "running"], false, false),
        (["completed", "running"], false, true),
        (["failed", "waiting_interaction"], true, true),
        (["cancelled", "blocked"], false, true),
        (["queued", "cancelling"], false, false),
    ] {
        let statuses = statuses.map(|s| json!(s));
        let calls = names(&[("a", 1), ("b", 1)]);
        assert_eq!(satisfied(&waits(&calls, Until::All, false), &statuses), all);
        let one = waits(&calls, Until::First, false);
        assert_eq!(satisfied(&one, &statuses), first, "{statuses:?}");
    }
}

#[test]
fn a_new_number_replaces_a_call_that_has_ended() {
    let old = child("a", 1, "failed");
    revises(None, &json!(1)).unwrap();
    revises(Some((&old, true)), &json!(2)).unwrap();
    assert!(revises(None, &json!(2)).is_err());
    assert!(revises(Some((&old, false)), &json!(2)).is_err());
    assert!(revises(Some((&old, true)), &json!(3)).is_err());
}

#[test]
fn the_parent_ends_only_when_every_call_is_dealt_with() {
    let of = |rows: &[(Value, bool)]| {
        let rows: Vec<_> = rows.iter().map(|(call, ended)| (call, *ended)).collect();
        concluded(&rows)
    };
    let mut adopted = child("a", 1, "completed");
    adopted["adopted"] = json!(true);
    let mut spare = child("b", 1, "failed");
    assert!(of(&[(adopted.clone(), true)]));
    assert!(!of(&[(adopted.clone(), true), (spare.clone(), true)]));
    spare["required"] = json!(false);
    assert!(of(&[(adopted.clone(), true), (spare.clone(), true)]));
    assert!(
        !of(&[(adopted.clone(), true), (spare, false)]),
        "it still runs"
    );
    let mut second = child("a", 2, "completed");
    let first = child("a", 1, "failed");
    assert!(!of(&[(first.clone(), true), (second.clone(), true)]));
    second["adopted"] = json!(true);
    assert!(of(&[(first, true), (second, true)]));
}

#[test]
fn a_single_first_child_stays_where_older_versions_put_it() {
    let mut r = json!({"status":"running"});
    assert_eq!(add(&mut r, child("a", 1, "running"), true).unwrap(), 0);
    assert!(r.get("children").is_none() && r.get("join").is_none());
    assert!(active(&r));
    assert_eq!(due(&r, 5).now, vec![vec![0]]);
    r["child"]["wake_at"] = json!(9);
    let asleep = Due {
        now: vec![],
        at: Some(9),
    };
    assert_eq!(due(&r, 5), asleep);
    r["child"]["status"] = json!("completed");
    resume(&mut r, 0);
    assert_eq!(
        r["receipt"],
        json!({"status":"completed","call_key":"a","call_revision":1,"interaction":null})
    );
    assert!(!active(&r) && !settled(&r));
    assert_eq!(add(&mut r, child("a", 2, "running"), true).unwrap(), 1);
    assert_eq!(latest(&r, &json!("a")).unwrap().0["call_revision"], 2);
}

#[test]
fn children_and_what_they_call_are_due_side_by_side() {
    let mut r = json!({});
    for key in ["a", "b", "c"] {
        add(&mut r, child(key, 1, "running"), false).unwrap();
    }
    add(&mut r["children"][1], child("x", 1, "running"), true).unwrap();
    r["children"][2]["wake_at"] = json!(9);
    assert!(!active(&r), "nobody waits for them");
    r["join"] = waits(&names(&[("a", 1), ("b", 1), ("c", 1)]), Until::All, false);
    assert_eq!(due(&r, 5).now, vec![vec![1], vec![2, 0]]);
    assert_eq!(due(&r, 5).at, Some(9));
    r["join"] = waits(&names(&[("c", 1), ("a", 1)]), Until::First, false);
    assert_eq!(due(&r, 9).now, vec![vec![3], vec![1]]);
    resume(&mut r, 3);
    assert!(active(&r), "neither has come to rest");
    let error = failure::coded("domain_service_rejected");
    assert!(absorb(&mut r["children"][2], &error, 9));
    resume(&mut r, 3);
    assert!(!active(&r));
    let told = r["receipt"]["calls"].as_array().unwrap();
    assert_eq!(
        (&told[0]["status"], &told[1]["status"]),
        (&json!("failed"), &json!("running"))
    );
    assert_eq!(told[0]["error_code"], "domain_service_rejected");
    assert!(told[0]["error_message"].is_string() && told[1]["error_code"].is_null());
    assert_eq!(told[0]["files"], json!([]));
}

#[test]
fn an_error_stays_with_a_child_whose_parent_is_told() {
    let refused = failure::coded("domain_service_rejected");
    let mut silent = child("a", 1, "running");
    silent["told"] = Value::Null;
    let before = silent.clone();
    assert!(!absorb(&mut silent, &refused, 1));
    assert_eq!(silent, before, "the request ends with it, as before");
    let mut told = child("a", 1, "running");
    add(&mut told, child("x", 1, "running"), true).unwrap();
    assert!(absorb(&mut told, &refused, 1));
    assert_eq!(
        (&told["status"], &told["child"]["status"]),
        (&json!("failed"), &json!("cancelled"))
    );
    // One that will be tried again waits by itself, the others go on.
    let mut late = child("a", 1, "running");
    assert!(absorb(
        &mut late,
        &failure::coded("domain_worker_timeout"),
        1
    ));
    assert_eq!(
        (&late["status"], &late["wake_at"]),
        (&json!("running"), &json!(1001))
    );
    let r = json!({"children":[late]});
    assert_eq!(held_up(&r).unwrap()["code"], "domain_worker_timeout");
    // What only an operator can clear up stops the whole request, and so does the store.
    for code in ["capability_denied", "storage_busy", "a_code_nobody_listed"] {
        assert!(!absorb(
            &mut child("a", 1, "running"),
            &failure::coded(code),
            1
        ));
    }
}
