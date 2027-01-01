use super::*;

/// Records what a cluster would record: every save is an event with the whole request.
struct Book {
    row: Value,
    events: Vec<Value>,
    now: u64,
}

impl Book {
    fn new() -> Self {
        let row = json!({"id":"r","project_id":"p","owner":"o","digest":"d","service":"s","version":1,
            "contract":{"operations":{"read":{"kind":"query","effect":"state_get","target":"query.domain.entity"},
                "save":{"kind":"command","effect":"state_put","target":"domain.entity.put"}}},"input":{"title":"t"},"files":[],"interaction_mode":"interactive",
            "status":"queued","step":0,"epoch":0});
        let mut book = Self {
            row,
            events: vec![],
            now: 1000,
        };
        book.save("request.accepted");
        book
    }
    fn save(&mut self, kind: &str) {
        self.now += 1;
        let revision = self.row["revision"].as_u64().unwrap_or(0) + 1;
        self.row["revision"] = json!(revision);
        if matches!(
            self.row["status"].as_str(),
            Some("cancelling" | "cancelled" | "failed")
        ) {
            clear_wait(&mut self.row);
        }
        self.events.push(
            json!({"revision":revision,"type":kind,"status":self.row["status"],
            "step":self.row["step"],"checkpoint":self.row}),
        );
    }
    fn start(&mut self) {
        self.row["status"] = json!("running");
        self.row["epoch"] = json!(self.row["epoch"].as_u64().unwrap() + 1);
        self.save("request.started");
    }
    fn step(&mut self, next: Value, receipt: Value) {
        let revision = self.row["revision"].as_u64().unwrap() + 1;
        let scope = ExecutionScope::bind(&self.row).unwrap();
        let facts = Facts::of(receipt.clone());
        let made = reduce(
            &scope,
            &mut self.row,
            &next,
            facts,
            self.now,
            |row, op, effect| match op {
                ServiceOperation::Interaction => {
                    ask(row, effect, "question", revision, 0);
                    Ok(Next::Suspended("interaction.required", None))
                }
                ServiceOperation::Business => {
                    row["receipt"] = json!({"key":"k","revision":1});
                    Ok(Next::Progress)
                }
                ServiceOperation::Workflow => {
                    row["round"] = json!({"id":"round"});
                    row["status"] = json!("waiting_agent");
                    Ok(Next::Suspended("agent.required", None))
                }
                ServiceOperation::Call => {
                    let group = children::group(effect)?.unwrap();
                    for one in &group.calls {
                        let mut child = json!({"id":one["call_key"],"parent_request_id":"r","project_id":"p",
                            "digest":"d","version":1,"contract":{},"interaction_mode":"none","input":{},
                            "files":[],"status":"running","step":0,"told":true,"required":false});
                        for key in ["call_key", "call_revision", "service"] {
                            child[key] = one[key].clone();
                        }
                        private::add(row, child, false)?;
                    }
                    row["join"] = children::waits(&group.calls, group.until, false);
                    Ok(Next::Suspended("child.accepted", None))
                }
                ServiceOperation::Complete => {
                    if effect["state"].is_array() {
                        row["receipt"] = receipt.clone();
                        if receipt["conflict"] == true {
                            return Ok(Next::Progress);
                        }
                    }
                    complete(row, effect)?;
                    Ok(Next::Suspended("request.completed", None))
                }
                _ => Err(invalid()),
            },
        );
        let kind = stands(&mut self.row, &made.unwrap());
        self.row["lease_losses"] = json!(0);
        failure::resolved(&mut self.row);
        self.save(kind);
    }
    /// A child takes a step, or fails with this code.
    fn child(&mut self, slot: usize, answer: std::result::Result<Value, &str>) {
        let now = self.now;
        let child = private::at_mut(&mut self.row, slot).unwrap();
        let kind = match answer {
            Ok(effect) => {
                let scope = ExecutionScope::bind(child).unwrap();
                let next = json!({"state":{},"effect":effect});
                let made = reduce(&scope, child, &next, Facts::default(), now, |row, _, e| {
                    complete(row, e)?;
                    Ok(Next::Suspended("child.completed", None))
                });
                failure::resolved(child);
                match made.unwrap() {
                    Next::Suspended(kind, _) => kind,
                    Next::Wake(_) => "child.waiting",
                    _ => "child.progress",
                }
            }
            Err(code) => {
                assert!(private::absorb(child, &failure::coded(code), now));
                match child["status"] == "running" {
                    true => "child.waiting",
                    false => "child.completed",
                }
            }
        };
        if child["status"] != "running" {
            private::resume(&mut self.row, slot);
        }
        failure::resolved(&mut self.row);
        if let Some(why) = private::held_up(&self.row).cloned() {
            self.row["last_step_error"] = why;
        }
        self.save(kind);
    }
    fn refuse(&mut self, code: &str) {
        let error = failure::coded(code);
        let verdict = decision::record_failure(&mut self.row, &error, self.now, false);
        if verdict.action == Action::Defer {
            self.row["status"] = json!("queued");
        }
        self.save(&verdict.event);
    }
    fn cancel(&mut self) {
        transition::cancel(&mut self.row, "o").unwrap();
        self.save("request.cancelling");
        let end = transition::settled(&mut self.row, &Open::default()).unwrap();
        self.save(&end.event);
    }
    fn result(&self) -> Value {
        history(&self.events).unwrap()["result"].clone()
    }
}

/// Computing, a file, a question, a write and the end.
fn whole() -> Book {
    let mut book = Book::new();
    book.start();
    book.step(
        json!({"state":{"n":1},"effect":{"kind":"continue"}}),
        Value::Null,
    );
    book.step(
        json!({"state":{"n":2},"effect":{"kind":"wait","seconds":2},"progress":{"at":"wait"}}),
        Value::Null,
    );
    book.start();
    book.refuse("docker_daemon_unavailable");
    book.start();
    let file = json!({"state":{"n":3},"effect":{"kind":"file","name":"f","content":"long"}});
    book.row["intent"] = file.clone();
    book.save("effect.prepared");
    book.step(file, json!({"file_id":"f","output":{"file_id":"f"}}));
    book.step(
        json!({"state":{"n":4},"effect":{"kind":"interaction","role":"reviewer","actions":["ok"],
            "schema":{"type":"object"}}}),
        Value::Null,
    );
    book.row["status"] = json!("queued");
    book.row["interaction"] = Value::Null;
    book.row["receipt"] = json!({"action":"ok"});
    book.save("interaction.resolved");
    book.start();
    book.step(
        json!({"state":{"n":5},"effect":{"kind":"business","operation":"read","key":"k"}}),
        Value::Null,
    );
    book.step(
        json!({"state":{"n":6},"effect":{"kind":"workflow"}}),
        Value::Null,
    );
    book.row["status"] = json!("queued");
    book.row["round"] = Value::Null;
    book.save("delivery.accepted");
    book.start();
    book.step(
        json!({"state":{},"effect":{"kind":"complete","files":["f"],"result":{"a":1}}}),
        Value::Null,
    );
    book
}

/// 带写入的办结：第一次冲突，处理器换号后办结。
#[test]
fn a_completion_with_writes_follows_the_recorded_receipt() {
    let numbered = |n: u64| {
        json!({"state":{"n":n},"effect":{"kind":"complete","files":[],"result":{"n":n},
            "on_conflict":"receipt","state":[{"operation":"save","key":"daily","data":{"n":n},
                "expected_revision":n - 1}]}})
    };
    let mut book = Book::new();
    book.start();
    let conflict = json!({"conflict":true,"conflicts":[{"operation":"save","key":"daily"}]});
    book.step(numbered(1), conflict);
    assert_eq!(book.row["status"], "running");
    let wrote = json!({"state":[{"operation":"save","key":"daily","revision":2}]});
    book.step(numbered(2), wrote);
    assert_eq!(book.row["status"], "completed");
    let found = history(&book.events).unwrap();
    assert_eq!(found["result"], "equal", "{found:#}");
    assert_eq!(found["decided"], 3, "{found:#}");
}

#[test]
fn a_whole_history_comes_out_the_same() {
    let found = history(&whole().events).unwrap();
    assert_eq!(found["result"], "equal", "{found:#}");
    assert_eq!((&found["decided"], &found["told"]), (&json!(9), &json!(8)));
    assert!(!found.to_string().contains("long"));
}

#[test]
fn every_way_to_stop_or_end_comes_out_the_same() {
    for code in [
        "domain_service_rejected",
        "receipt_unknown",
        "ocr_busy",
        "domain_worker_timeout",
    ] {
        let mut book = Book::new();
        book.start();
        book.refuse(code);
        assert_eq!(book.result(), "equal", "{code}");
    }
    let mut book = Book::new();
    book.start();
    book.cancel();
    assert_eq!(book.result(), "equal");

    let mut book = Book::new();
    book.start();
    for limit in [1, 1] {
        match transition::lease_lost(&mut book.row, limit, 5) {
            Some(verdict) => book.save(&verdict.event),
            None => book.start(),
        }
    }
    assert_eq!(book.row["status"], "blocked");
    handling::resume(&mut book.row, "admin", "节点已恢复", 9).unwrap();
    book.save("request.resumed");
    book.start();
    transition::given_up(
        &mut book.row,
        &failure::coded("ocr_body_unavailable"),
        "request.failed",
        9,
    );
    book.save("request.failed");
    let found = history(&book.events).unwrap();
    assert_eq!(found["result"], "equal", "{found:#}");
}

/// Two children of three complete, one of them after a pause, and one is refused.
fn family() -> Book {
    let mut book = Book::new();
    book.start();
    let one = |key: &str| json!({"call_key":key,"call_revision":1,"service":"c"});
    book.step(
        json!({"state":{},"effect":{"kind":"call","calls":[one("a"),one("b"),one("c")]}}),
        Value::Null,
    );
    let end = || json!({"kind":"complete","files":[],"result":{"a":1}});
    book.child(1, Ok(json!({"kind":"continue"})));
    book.child(2, Err("domain_service_rejected"));
    book.child(3, Err("docker_daemon_unavailable"));
    book.child(1, Ok(end()));
    book.child(3, Ok(end()));
    book
}

#[test]
fn the_steps_and_failures_of_children_come_out_the_same() {
    let book = family();
    let receipt = book.row["receipt"]["calls"].clone();
    let ends: Vec<_> = receipt.as_array().unwrap().iter().collect();
    let ends: Vec<_> = ends.iter().map(|one| &one["status"]).collect();
    assert_eq!(json!(ends), json!(["completed", "failed", "completed"]));
    let found = history(&book.events).unwrap();
    assert_eq!(found["result"], "equal", "{found:#}");
    assert_eq!(found["decided"], 7);

    let changed = |revision: usize, path: &str, value: Value| {
        let mut events = book.events.clone();
        let row = &mut events[revision - 1]["checkpoint"];
        *row.pointer_mut(path).unwrap() = value;
        let found = history(&events).unwrap();
        found["steps"][revision - 1]["field"].clone()
    };
    // A child that failed is recorded as cancelled.
    let state = changed(5, "/children/1/status", json!("cancelled"));
    assert_eq!(state, "status");
    let verdict = changed(6, "/children/2/decision/verdict/action", json!("close"));
    assert_eq!(verdict, "verdict");
    // The parent goes on before everybody has come to rest.
    let early = changed(7, "/join", Value::Null);
    assert_eq!(early, "join");
    // A sibling of the child that took a step.
    let other = changed(8, "/children/1/status", json!("completed"));
    assert_eq!(other, "children");
}

/// Changes one recorded event, and everything that was derived from it.
fn changed(at: &str, change: impl Fn(&mut Value)) -> Value {
    let mut events = whole().events;
    let event = events.iter_mut().find(|e| e["type"] == at).unwrap();
    change(&mut event["checkpoint"]);
    let cp = &mut event["checkpoint"]["continuation"];
    if let Some(row) = cp.as_object_mut() {
        row.remove("seal");
        cp["seal"] = json!(hash(cp));
    }
    event["status"] = event["checkpoint"]["status"].clone();
    let found = history(&events).unwrap();
    let steps = found["steps"].as_array().unwrap();
    let step = steps.iter().find(|s| s["event"] == at).unwrap();
    json!([
        found["result"],
        step["found"],
        step["field"],
        step["missing"]
    ])
}

#[test]
fn a_verdict_that_differs_from_history_is_named_with_its_field() {
    let verdict = changed("request.completed", |r| {
        r["continuation"]["verdict"]["action"] = json!("wait");
    });
    assert_eq!(
        verdict,
        json!(["different", "different", "continuation.verdict", null])
    );
    let state = changed("request.completed", |r| r["status"] = json!("failed"));
    assert_eq!(state, json!(["different", "different", "status", null]));
    let reason = changed("effect.deferred", |r| {
        r["last_step_error"]["code"] = json!("internal");
    });
    assert_eq!(
        reason,
        json!(["different", "different", "last_step_error", null])
    );
    let state = changed("interaction.resolved", |r| r["status"] = json!("blocked"));
    assert_eq!(
        (&state[1], &state[2]),
        (&json!("different"), &json!("status"))
    );
}

#[test]
fn an_older_record_is_not_comparable_and_names_what_it_lacks() {
    let old = changed("request.completed", |r| {
        r["continuation"].as_object_mut().unwrap().remove("asked");
    });
    assert_eq!(
        old,
        json!([
            "not_comparable",
            "not_comparable",
            null,
            "continuation.asked"
        ])
    );
    // The rule is not named. The usual one is tried, and nothing is claimed when it differs.
    let mut book = Book::new();
    book.start();
    transition::given_up(
        &mut book.row,
        &failure::coded("receipt_unknown"),
        "agent.closed",
        9,
    );
    book.save("agent.closed");
    let last = book.events.last_mut().unwrap();
    last["checkpoint"]["decision"]
        .as_object_mut()
        .unwrap()
        .remove("entry");
    assert_eq!(book.result(), "not_comparable");
    let events = &whole().events[3..];
    let found = history(events).unwrap();
    assert_eq!(found["steps"][0]["missing"], "the events before this one");
    assert_eq!(found["result"], "not_comparable");
}

#[test]
fn another_interpreter_and_a_broken_record_are_refused() {
    let refused = |change: fn(&mut Vec<Value>)| {
        let mut events = whole().events;
        change(&mut events);
        history(&events).unwrap_err().code
    };
    let other = refused(|events| {
        events[2]["checkpoint"]["continuation"]["interpreter"] = json!("future");
    });
    assert_eq!(other, "incompatible_checkpoint");
    let sealed = refused(|events| {
        events[2]["checkpoint"]["continuation"]["verdict"]["action"] = json!("wait");
    });
    assert_eq!(sealed, "incompatible_checkpoint");
    assert_eq!(refused(|events| drop(events.remove(4))), "missing_fact");
    assert_eq!(
        refused(|events| events[3]["status"] = json!("failed")),
        "missing_fact"
    );
    assert_eq!(refused(Vec::clear), "missing_fact");
}
