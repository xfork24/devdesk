//! What one administrator may decide, what takes two, and which files contradict the rules.
use super::*;

const NOW: u64 = 1_000_000;

fn token(name: &str) -> String {
    format!("{name:-<32}")
}
fn file() -> Value {
    json!({"concurrency":4,"limits":{"tenant":{"queue":5}},"stall_ms":2000,
        "trusted_keys":[key("k1")],"release_approvers":{"promote":["ann"]},
        "tokens":{token("ann"):{"principal":"ann","role":"admin"},
            token("bob"):{"principal":"bob","role":"admin","expires_at":NOW+10},
            token("eve"):{"principal":"eve","role":"approver"}}})
}
fn key(id: &str) -> Value {
    json!({"key_id":id,"publisher":"p","public_key":format!("public {id}"),"added_at":1})
}
fn rules() -> Value {
    initial(&file(), true).unwrap()
}
fn new(name: &str, principal: &str, role: &str) -> Value {
    json!({"digest":fingerprint(&token(name)),"principal":principal,"role":role})
}
fn decide(what: Value) -> Result<Changed> {
    change(&rules(), &what, "ann", &Epochs::default(), NOW)
}
fn add(credential: Value) -> Result<Changed> {
    decide(json!({"credentials":{"add":[credential]}}))
}
fn code(done: Result<Changed>) -> String {
    done.err().map(|e| e.code).unwrap_or_default()
}

#[test]
fn the_file_gives_the_first_values_and_no_token() {
    let rules = rules();
    assert_eq!(rules["concurrency"], 4);
    assert_eq!(rules["queue_limit"], 1000);
    assert!(!rules.to_string().contains(&token("ann")));
    let ann = &rules["access"][fingerprint(&token("ann"))];
    assert_eq!(
        *ann,
        json!({"principal":"ann","role":"admin","auth_epoch":1})
    );
    assert!(initial(&file(), false).unwrap()["access"].is_null());
    for wrong in [
        json!({"concurrency":0}),
        json!({"queue_limit":"9"}),
        json!({"limits":null}),
        json!({"limits":{"tenant":{"disk":1}}}),
    ] {
        assert!(initial(&wrong, false).is_err(), "{wrong}");
    }
}

#[test]
fn one_administrator_changes_numbers_and_only_within_their_range() {
    let done = decide(json!({"set":{"concurrency":9,"stall_ms":null}})).unwrap();
    assert!(!done.widens);
    assert_eq!(done.rules["concurrency"], 9);
    assert_eq!(time(&done.rules, "stall_ms"), 300_000);
    assert_eq!(done.before, json!({"concurrency":4,"stall_ms":2000}));
    assert_eq!(done.after, json!({"concurrency":9,"stall_ms":null}));
    for wrong in [
        json!({"set":{"concurrency":0}}),
        json!({"set":{"concurrency":null}}),
        json!({"set":{"stall_ms":99}}),
        json!({"set":{"paused":true}}),
        json!({"set":{}}),
        json!({"tokens":{}}),
        json!({}),
        json!(null),
    ] {
        assert_eq!(code(decide(wrong.clone())), "invalid_change", "{wrong}");
    }
    assert_eq!(
        code(decide(json!({"set":{"limits":{"tenant":{}}}}))),
        "invalid_limits"
    );
    assert_eq!(
        code(decide(json!({"set":{"concurrency":4}}))),
        "nothing_to_change"
    );
}

#[test]
fn a_new_token_for_the_same_right_takes_one_and_every_other_takes_two() {
    assert!(!add(new("ann2", "ann", "admin")).unwrap().widens);
    // The same person in another role, and somebody new.
    assert!(add(new("ann2", "ann", "approver")).unwrap().widens);
    assert!(add(new("dan", "dan", "requester")).unwrap().widens);
    // Bob's right ends. A token that lasts longer gives him more than he has.
    assert!(add(new("bob2", "bob", "admin")).unwrap().widens);
    let mut same = new("bob2", "bob", "admin");
    same["expires_at"] = json!(NOW + 10);
    let same = json!({"credentials":{"add":[same]}});
    let by = |who| change(&rules(), &same, who, &Epochs::default(), NOW).unwrap();
    assert!(!by("bob").widens);
    // With Bob's token Ann could confirm what she proposed herself.
    assert!(by("ann").widens);
    assert!(!add(new("eve2", "eve", "approver")).unwrap().widens);
    // Rights that were revoked are no longer held.
    let mut epochs = Epochs::default();
    epochs.0.insert(("eve".into(), "approver".into()), 2);
    let again = json!({"credentials":{"add":[new("eve2", "eve", "approver")]}});
    let done = change(&rules(), &again, "ann", &epochs, NOW).unwrap();
    assert!(done.widens);
    let digest = fingerprint(&token("eve2"));
    assert_eq!(done.rules["access"][digest]["auth_epoch"], 2);
    // A narrower token is another right as well, because nothing says that it is narrower.
    let mut reader = new("r", "ann", "admin");
    reader["position"] = json!("workflow");
    assert!(add(reader).unwrap().widens);
}

#[test]
fn a_token_is_replaced_in_one_change_and_never_returns() {
    let old = fingerprint(&token("ann"));
    let swap = json!({"credentials":{"withdraw":[old],"add":[new("ann2", "ann", "admin")]}});
    let done = decide(swap).unwrap();
    assert!(!done.widens);
    assert!(done.rules["access"].get(&old).is_none());
    assert_eq!(done.before["credentials"][&old]["principal"], "ann");
    let back = json!({"credentials":{"add":[new("ann", "ann", "admin")]}});
    let refused = change(&done.rules, &back, "ann", &Epochs::default(), NOW);
    assert_eq!(code(refused), "credential_known");
    for wrong in [
        json!({"digest":token("raw"),"principal":"x","role":"admin"}),
        json!({"digest":fingerprint("x"),"principal":"x","role":"root"}),
        json!({"digest":fingerprint("x"),"principal":"x","role":"adapter"}),
        json!({"digest":fingerprint("x"),"role":"admin"}),
        json!({"digest":fingerprint("x"),"principal":"x","role":"admin","expires_at":NOW}),
    ] {
        assert_eq!(code(add(wrong.clone())), "invalid_credential", "{wrong}");
    }
}

#[test]
fn an_administrator_remains_who_can_still_act() {
    let mut both = vec![fingerprint(&token("ann"))];
    // Bob is one for ten more milliseconds.
    assert!(decide(json!({"credentials":{"withdraw":both}})).is_ok());
    let later = change(
        &rules(),
        &json!({"credentials":{"withdraw":both}}),
        "ann",
        &Epochs::default(),
        NOW + 10,
    );
    assert_eq!(code(later), "last_administrator");
    both.push(fingerprint(&token("bob")));
    assert_eq!(
        code(decide(json!({"credentials":{"withdraw":both}}))),
        "last_administrator"
    );
    let unknown = json!({"credentials":{"withdraw":[fingerprint("x")]}});
    assert_eq!(code(decide(unknown)), "unknown_credential");
}

#[test]
fn a_new_publisher_takes_two_and_a_withdrawn_one_never_returns() {
    let done = decide(json!({"publisher_keys":{"add":[key("k2")]}})).unwrap();
    assert!(done.widens);
    assert_eq!(done.rules["trusted_keys"], json!([key("k1"), key("k2")]));
    let done = change(
        &done.rules,
        &json!({"publisher_keys":{"withdraw":["k1"]}}),
        "ann",
        &Epochs::default(),
        NOW,
    )
    .unwrap();
    assert!(!done.widens);
    assert_eq!(done.rules["trusted_keys"], json!([key("k2")]));
    let back = json!({"publisher_keys":{"add":[key("k1")]}});
    let back = change(&done.rules, &back, "ann", &Epochs::default(), NOW);
    assert_eq!(code(back), "key_withdrawn");
    assert_eq!(
        code(decide(json!({"publisher_keys":{"add":[key("k1")]}}))),
        "invalid_key"
    );
    let mut unsigned = rules();
    unsigned["trusted_keys"] = Value::Null;
    let first = json!({"publisher_keys":{"add":[key("k1")]}});
    let first = change(&unsigned, &first, "ann", &Epochs::default(), NOW);
    assert_eq!(code(first), "unsigned_deployment");
}

#[test]
fn more_release_approvers_take_two_and_fewer_take_one() {
    let widens = |who: Value| decide(json!({"release_approvers":who})).unwrap().widens;
    assert!(widens(json!({"promote":["ann","bob"]})));
    assert!(widens(json!({"promote":["ann"],"rollback":["ann"]})));
    assert!(widens(json!(null)));
    assert!(!widens(json!({"promote":[]})));
    let mut open = rules();
    open["release_approvers"] = Value::Null;
    let first = json!({"release_approvers":{"promote":["bob"]}});
    let first = change(&open, &first, "ann", &Epochs::default(), NOW).unwrap();
    assert!(!first.widens);
}

#[test]
fn a_file_that_lags_behind_is_told_from_one_that_contradicts() {
    let agreed = Compared {
        differs: vec![],
        asks: json!({}),
    };
    assert_eq!(compare(&rules(), &file(), true), agreed);
    // A field that is not there says nothing, and a Runtime has no word on scheduling or tokens.
    assert_eq!(compare(&rules(), &json!({}), true), agreed);
    let other = json!({"concurrency":7,"tokens":{token("x"):{"principal":"x","role":"admin"}}});
    assert_eq!(compare(&rules(), &other, false), agreed);
    let found = compare(&rules(), &other, true);
    assert_eq!(found.differs, ["tokens"]);
    assert_eq!(found.asks, json!({"concurrency":7}));
    // The same token for somebody else.
    let mut turned = file();
    turned["tokens"][token("eve")]["role"] = json!("admin");
    assert_eq!(compare(&rules(), &turned, true).differs, ["tokens"]);
    // What was in force before is no contradiction, whether it was added or taken back since.
    let step = json!({"publisher_keys":{"withdraw":["k1"],"add":[key("k2")]},
        "credentials":{"withdraw":[fingerprint(&token("eve"))]}});
    let now = decide(step).unwrap().rules;
    assert_eq!(compare(&now, &file(), true), agreed);
    let mut strange = file();
    strange["trusted_keys"] = json!([key("k3")]);
    assert_eq!(compare(&now, &strange, false).differs, ["trusted_keys"]);
}

#[test]
fn taking_over_a_file_settles_the_named_fields_and_brings_nothing_back() {
    let eve = fingerprint(&token("eve"));
    let now = decide(json!({"credentials":{"withdraw":[eve]}}))
        .unwrap()
        .rules;
    let mut next = file();
    next["concurrency"] = json!(7);
    next["queue_limit"] = json!(3);
    next["tokens"][token("dan")] = json!({"principal":"dan","role":"requester"});
    next["trusted_keys"] = json!([key("k2")]);
    let fields = ["concurrency", "tokens", "trusted_keys"].map(String::from);
    let done = adopt(&now, &next, &fields).unwrap();
    assert_eq!(done.rules["concurrency"], 7);
    assert_eq!(done.rules["queue_limit"], 1000);
    assert!(done.rules["access"].get(&eve).is_none());
    assert_eq!(
        done.rules["access"][fingerprint(&token("dan"))]["principal"],
        "dan"
    );
    assert_eq!(done.rules["trusted_keys"], json!([key("k1"), key("k2")]));
    assert!(!done.after.to_string().contains(&token("dan")));
    assert_eq!(
        compare(&done.rules, &next, true).differs,
        Vec::<String>::new()
    );
}

#[test]
fn after_a_handover_exactly_the_signed_file_counts() {
    let gone = fingerprint(&token("eve"));
    let rules = decide(json!({"credentials":{"withdraw":[gone]}}))
        .unwrap()
        .rules;
    let mut next = file();
    next["tokens"]
        .as_object_mut()
        .unwrap()
        .remove(&token("bob"));
    next["tokens"][token("new")] = json!({"principal":"new","role":"admin"});
    next["trusted_keys"] = json!([key("k2")]);
    let done = hand_over(&rules, &next);
    let access = done.rules["access"].as_object().unwrap();
    assert_eq!(access.len(), 2);
    assert!(access.contains_key(&fingerprint(&token("new"))));
    // The file still names a token that was withdrawn meanwhile.
    assert!(done.rules["withdrawn"].get(&gone).is_some());
    assert!(
        done.rules["withdrawn"]
            .get(fingerprint(&token("bob")))
            .is_some()
    );
    assert_eq!(done.rules["trusted_keys"], json!([key("k2")]));
    assert_eq!(done.rules["withdrawn_keys"], json!([key("k1")]));
    assert!(!done.after.to_string().contains(&token("new")));
}

#[test]
fn a_token_in_the_wrong_place_is_not_repeated() {
    let secret = token("ann");
    for wrong in [
        json!({&secret:{"principal":"ann"}}),
        json!({"set":{&secret:1}}),
        json!({"credentials":{&secret:1}}),
        json!({"credentials":{"add":[{&secret:1}]}}),
        json!({"credentials":{"withdraw":[&secret]}}),
        json!({"credentials":{"add":[new("x","x",&secret)]}}),
    ] {
        let refusal = decide(wrong).err().unwrap();
        assert!(!format!("{refusal:?}").contains(&secret), "{refusal:?}");
    }
}
