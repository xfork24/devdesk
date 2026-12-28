//! Every end a turn can have, and whether another one may follow without a person.
use super::*;

fn round() -> Value {
    let mut round = json!({"id":"r","turn":1,"binding":{"max_turns":3}});
    begin(&mut round, true, 100);
    round
}
fn end(outcome: &str) -> Value {
    json!({"outcome":outcome,"usage":{"input":10,"cached":0,"output":2,"micros":7}})
}
fn reason(round: &Value) -> String {
    lost(round).unwrap_err().message
}

#[test]
fn a_turn_without_a_call_has_cost_nothing() {
    let mut round = round();
    assert_eq!(lost(&round).unwrap(), Proof::Unspent);
    for (call, outcome) in [("a", "unsent"), ("b", "refused")] {
        assert!(send(&mut round, call, 101).unwrap());
        assert!(reason(&round).contains("可能已经计费"));
        settle(&mut round, call, &json!({"outcome":outcome}), 102).unwrap();
        assert_eq!(lost(&round).unwrap(), Proof::Unspent, "{outcome}");
        assert!(unspent(&round));
    }
    assert_eq!(counted(&round)["sent"], 1, "what never left is not counted");
}

#[test]
fn an_executor_that_does_not_ask_proves_nothing() {
    let mut round = round();
    begin(&mut round, false, 100);
    assert!(reason(&round).contains("没有逐次登记"));
    assert!(!unspent(&round));
    assert!(send(&mut round, "a", 101).is_err());
}

#[test]
fn a_call_without_a_known_end_stays_with_a_person() {
    let mut round = round();
    send(&mut round, "a", 101).unwrap();
    assert!(
        !send(&mut round, "a", 101).unwrap(),
        "a lost permission is given again"
    );
    assert_eq!(
        send(&mut round, "b", 101).unwrap_err().code,
        "model_call_open"
    );
    settle(
        &mut round,
        "a",
        &json!({"outcome":"unknown","code":"timeout"}),
        102,
    )
    .unwrap();
    assert!(reason(&round).contains("可能已经计费"));
    assert_eq!(
        send(&mut round, "b", 103).unwrap_err().code,
        "model_call_open"
    );
    assert_eq!(
        send(&mut round, "a", 103).unwrap_err().code,
        "model_call_ended"
    );
    // Nothing that is said later turns it into a call that has cost nothing.
    assert!(settle(&mut round, "a", &json!({"outcome":"unsent"}), 104).is_err());
    assert!(!unspent(&round));
}

#[test]
fn an_answer_is_only_worth_going_on_with_if_it_was_kept() {
    let mut round = round();
    send(&mut round, "a", 101).unwrap();
    assert!(settle(&mut round, "a", &end("answered"), 102).unwrap());
    assert!(!settle(&mut round, "a", &end("answered"), 103).unwrap());
    assert!(reason(&round).contains("没有保存"));
    keep(&mut round, &json!({"said":"one"}));
    assert_eq!(lost(&round).unwrap(), Proof::Kept);
    // The next answer is not covered by what was kept before it.
    send(&mut round, "b", 104).unwrap();
    settle(&mut round, "b", &end("answered"), 105).unwrap();
    assert!(reason(&round).contains("没有保存"));
    keep(&mut round, &json!({"said":"two"}));
    pass_on(&mut round, Proof::Kept);
    assert_eq!(round["turn"], 2);
    assert_eq!(round["checkpoint"]["context"], json!({"said":"two"}));
    begin(&mut round, true, 200);
    assert_eq!(
        lost(&round).unwrap(),
        Proof::Unspent,
        "old calls belong to the old turn"
    );
    pass_on(&mut round, Proof::Unspent);
    assert_eq!(
        round["checkpoint"]["context"],
        json!({"said":"two"}),
        "the context is carried on"
    );
    assert_eq!(round["checkpoint"]["turn"], 2);
    begin(&mut round, true, 300);
    assert!(
        reason(&round).contains("用完"),
        "an executor that keeps failing comes to an end"
    );
    exempt(&mut round);
    assert_eq!(lost(&round).unwrap(), Proof::Unspent);
}

#[test]
fn only_plain_numbers_are_counted() {
    let mut round = round();
    send(&mut round, "a", 101).unwrap();
    for wrong in [
        json!({"outcome":"answered","usage":{"text":"secret"}}),
        json!({"outcome":"answered","usage":{"input":-1}}),
        json!({"outcome":"answered","usage":{"input":"1"}}),
        json!({"outcome":"free"}),
    ] {
        assert!(settle(&mut round, "a", &wrong, 102).is_err(), "{wrong}");
    }
    settle(&mut round, "a", &end("answered"), 102).unwrap();
    send(&mut round, "b", 103).unwrap();
    settle(
        &mut round,
        "b",
        &json!({"outcome":"answered","usage":{"input":1,"output":null}}),
        104,
    )
    .unwrap();
    let found = counted(&round);
    assert_eq!(
        (&found["input"], &found["output"]),
        (&json!(11), &Value::Null)
    );
    assert_eq!(found["answered"], 2);
}

#[test]
fn a_provider_that_is_down_is_asked_less_and_less_often() {
    let mut round = round();
    set_back(&mut round, "model_unavailable", "503", 0, 1_000).unwrap();
    assert_eq!(standing(&round, 1_000), Standing::Until(11_000));
    assert_eq!(standing(&round, 11_000), Standing::Open);
    set_back(&mut round, "model_rate_limited", "429", 3_600_000, 1_000).unwrap();
    assert_eq!(
        standing(&round, 1_000),
        Standing::Until(3_601_000),
        "the provider named a time"
    );
    for _ in 0..40 {
        set_back(&mut round, "model_unavailable", "503", 0, 0).unwrap();
    }
    assert_eq!(round["setback"]["retry_at"], 600_000);
    set_back(&mut round, "executor_stopping", "", 0, 0).unwrap();
    assert_eq!(standing(&round, 0), Standing::Open);
    assert!(set_back(&mut round, "bored", "", 0, 0).is_err());
}

#[test]
fn a_round_that_waits_for_a_person_is_nobodys_work() {
    let mut round = round();
    round["calls"] = json!({"one":{"state":"pending","asked_at":150}});
    assert_eq!(standing(&round, 200), Standing::Person);
    assert!(asked(&round));
    begin(&mut round, true, 200);
    assert!(
        !asked(&round),
        "a question of an earlier turn excuses nothing"
    );
    round["calls"]["one"]["state"] = json!("approved");
    assert_eq!(standing(&round, 200), Standing::Open);
    round["grant"] = json!("g");
    round["until"] = json!(300);
    assert_eq!(standing(&round, 200), Standing::Until(300));
    assert_eq!(standing(&round, 300), Standing::Open);
    send(&mut round, "a", 210).unwrap();
    assert_eq!(standing(&round, 300), Standing::Person);
}
