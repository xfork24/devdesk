//! AT-28: random orders, refunds, refusals, lost messages, crashed senders and withdrawn
//! approvals against a target that keeps its own books and never protects the platform from
//! itself. `DEVDESK_SEED=n` runs one seed again.
use super::*;

const SEEDS: u64 = 200;
const STEPS: usize = 140;
const PRICE: u64 = 100;

/// Names the seed of a run that failed, whatever made it fail.
struct Trail(u64);
impl Drop for Trail {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("replay with DEVDESK_SEED={}", self.0);
        }
    }
}

struct Entry {
    units: u64,
    receipt: String,
    /// The receipt this entry pays back.
    original: Option<String>,
}

/// What travels to the target. A question has no body.
#[derive(Clone)]
struct Message {
    request: String,
    key: String,
    attempt: u64,
    digest: Value,
    body: Option<(u64, Option<String>, u64)>,
}

#[derive(Default)]
struct Target {
    entries: BTreeMap<String, Entry>,
    /// Attempts that are over, with the answer they always get.
    sealed: BTreeMap<(String, u64), Value>,
}

struct World {
    state: u64,
    faults: bool,
    now: u64,
    count: u64,
    ledger: Value,
    requests: Vec<Value>,
    target: Target,
    wire: Vec<Message>,
    mail: Vec<(String, String, Value)>,
    /// Approvals somebody has given and not taken back: until when they count.
    approved: BTreeMap<String, u64>,
    sent: BTreeSet<(String, u64)>,
}

fn ended(r: &Value) -> bool {
    matches!(
        r["status"].as_str(),
        Some("completed" | "failed" | "cancelled")
    )
}

impl World {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66,
            faults: true,
            now: 1_000,
            count: 0,
            ledger: Value::Null,
            requests: vec![],
            target: Target::default(),
            wire: vec![],
            mail: vec![],
            approved: BTreeMap::new(),
            sent: BTreeSet::new(),
        }
    }
    fn random(&mut self, below: u64) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % below
    }
    /// One time in `n`, while things may still go wrong.
    fn mishap(&mut self, n: u64) -> bool {
        self.faults && self.random(n) == 0
    }
    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }
    fn run(&mut self, request: &str, role: Permission, command: Value) -> Result<Value> {
        let token = format!("command-{}", self.next());
        let principal = format!("{role:?}");
        let auth = Authority {
            request_id: request,
            principal: &principal,
            lease: "node",
            now_ms: self.now,
            permission: role,
        };
        let late = command["kind"] == "receive";
        let act = if late { apply_late } else { apply };
        act(&mut self.ledger, &auth, &token, &command)
    }

    /// The rest of an order: a charge, then the record that depends on it.
    fn plan(&mut self, i: usize) -> bool {
        let r = &self.requests[i];
        let (id, made) = (r["id"].as_str().unwrap().to_owned(), &r["saga_order"]);
        let planned = made.as_array().unwrap().len();
        let source = r["refunds"].clone();
        if planned == 2 || (planned == 1 && !source.is_null()) {
            return false;
        }
        let key = format!("{id}-{planned}");
        let mut spec = json!({"key":key,"payload":{},"currency":"X","units":PRICE,"target":"bank",
            "expires_at":self.now + 20_000,"max_attempts":3});
        if planned == 1 {
            spec["depends_on"] = json!([made[0]]);
        }
        if !source.is_null() {
            spec["refunds"] = source;
            spec["irreversible"] = json!(true);
            spec["units"] = json!(1 + self.random(PRICE));
        }
        match self.run(&id, Worker, json!({"kind":"plan","spec":spec})) {
            Ok(_) => self.remember(i, &key, Value::Null),
            // Somebody else has taken what was left of the original entry.
            Err(e) => {
                assert_eq!(e.code, "insufficient_capacity");
                self.requests[i]["status"] = json!("failed");
            }
        }
        true
    }
    fn remember(&mut self, i: usize, key: &str, reverse: Value) {
        let until = self.now + 60_000;
        let r = &mut self.requests[i];
        r["saga_order"].as_array_mut().unwrap().push(json!(key));
        r["saga_ops"][key] = json!({"owner":"team","failure":"reverse","reversible_until":until,
            "wait":key,"reverse":reverse});
    }
    fn open(&mut self, refunds: Value) {
        let id = format!("order-{}", self.next());
        self.requests.push(
            json!({"id":id,"status":"blocked","saga_order":[],"saga_ops":{},
            "saga_holds":{},"refunds":refunds}),
        );
        self.plan(self.requests.len() - 1);
    }
    /// Pays back a part of a sale that is over, in a request of its own.
    fn refund(&mut self) {
        let over = |r: &&Value| r["status"] == "completed" && r["refunds"].is_null();
        let sales: Vec<_> = self.requests.iter().filter(over).collect();
        if !sales.is_empty() {
            let sources: Vec<_> = sales.iter().map(|r| r["saga_order"][0].clone()).collect();
            let n = self.random(sources.len() as u64) as usize;
            self.open(sources[n].clone());
        }
    }
    fn stop(&mut self, i: usize) {
        let r = &mut self.requests[i];
        if !ended(r) {
            cancel(&mut self.ledger, r["id"].as_str().unwrap()).unwrap();
            r["status"] = json!("cancelling");
        }
    }

    fn decide(&self, i: usize) -> Value {
        let step = saga::decision(&self.ledger, &self.requests[i], self.now).unwrap();
        // I11: whatever is open names what happens next, why, and who sees to it.
        for field in ["op", "owner", "reason"] {
            assert!(
                step[field].as_str().is_some_and(|v| !v.is_empty()),
                "{step}"
            );
        }
        step
    }

    /// One turn of the driver for one request.
    fn drive(&mut self, i: usize) {
        if ended(&self.requests[i]) {
            return;
        }
        let step = self.decide(i);
        if step["due"].as_u64().is_none_or(|due| due > self.now) {
            return;
        }
        let id = self.requests[i]["id"].as_str().unwrap().to_owned();
        let key = step["key"].as_str().unwrap_or_default().to_owned();
        let role = if step["direction"] == "reverse" {
            Compensator
        } else {
            Worker
        };
        match step["op"].as_str().unwrap() {
            "abort" => {
                self.stop(i);
                self.requests[i]["aborted"] = json!(true);
            }
            "resume" => {
                assert!(saga::resumable(&self.ledger, &id, self.now).unwrap());
                if !self.plan(i) {
                    assert!(can_finish(&self.ledger, &id, "completed").unwrap());
                    self.requests[i]["status"] = json!("completed");
                }
            }
            "settle" => self.settle(i, &id),
            "close_permit" => {
                let command = json!({"kind":"close_permit","key":key,"attempt":step["attempt"]});
                self.run(&id, role, command).unwrap();
            }
            "close_unsent" => {
                let command = json!({"kind":"close_unsent","key":key,"revision":step["revision"],
                    "reason":"expired"});
                self.run(&id, role, command).unwrap();
            }
            "inverse" => {
                let units = 1 + self.random(step["remaining"].as_u64().unwrap());
                self.inverse(i, &key, units);
            }
            "permit" => self.send(&id, &key, role),
            "probe" => self.ask(&id, &key, &step),
            _ => {}
        }
    }
    fn settle(&mut self, i: usize, id: &str) {
        let left = !residuals(&self.ledger, id).unwrap().is_empty();
        let status = if left || self.requests[i]["aborted"] == true {
            "failed"
        } else {
            "cancelled"
        };
        assert!(can_finish(&self.ledger, id, status).unwrap());
        self.requests[i]["status"] = json!(status);
    }
    fn inverse(&mut self, i: usize, original: &str, units: u64) {
        let id = self.requests[i]["id"].as_str().unwrap().to_owned();
        let key = format!("undo-{}", self.next());
        let spec = json!({"key":key,"payload":{},"currency":"X","units":units,"target":"bank",
            "reverse":original,"expires_at":self.now + 20_000,"max_attempts":3});
        self.run(&id, Compensator, json!({"kind":"plan","spec":spec}))
            .unwrap();
        self.remember(i, &key, json!(original));
    }
    fn send(&mut self, id: &str, key: &str, role: Permission) {
        let Ok(grant) = self.run(id, role, json!({"kind":"permit","key":key})) else {
            // The approval or the time ran out between the decision and this turn.
            return;
        };
        if self.mishap(8) {
            return;
        }
        let command = json!({"kind":"dispatch","key":key,"attempt":grant["attempt"]});
        let sent = self.run(id, role, command.clone()).unwrap()["dispatch"].clone();
        let attempt = grant["attempt"].as_u64().unwrap();
        // I7: an approval stands behind it, and one permit sends once.
        assert!(
            self.approved
                .get(key)
                .is_some_and(|until| *until > self.now)
        );
        assert!(self.sent.insert((key.to_owned(), attempt)));
        assert!(self.run(id, role, command).is_err());
        let principal = format!("{role:?}");
        let auth = Authority {
            request_id: id,
            principal: &principal,
            lease: "node",
            now_ms: self.now,
            permission: role,
        };
        saga::declare_probes(&mut self.ledger, &auth, key, 300, &[100, 300], 900).unwrap();
        let row = planned(&self.ledger, id, key).unwrap();
        let source = [&row["spec"]["reverse"], &row["spec"]["refunds"]];
        let original = source.iter().find_map(|k| k.as_str()).map(|k| {
            let entry = &self.target.entries[k];
            entry.receipt.clone()
        });
        let body = (
            sent["units"].as_u64().unwrap(),
            original,
            row["spec"]["expires_at"].as_u64().unwrap(),
        );
        self.post(Message {
            request: id.to_owned(),
            key: key.to_owned(),
            attempt,
            digest: sent["digest"].clone(),
            body: Some(body),
        });
    }
    fn ask(&mut self, id: &str, key: &str, step: &Value) {
        let auth = Authority {
            request_id: id,
            principal: "observer",
            lease: "node",
            now_ms: self.now,
            permission: Observer,
        };
        let revision = step["revision"].as_u64().unwrap();
        saga::probe(&mut self.ledger, &auth, key, revision).unwrap();
        self.post(Message {
            request: id.to_owned(),
            key: key.to_owned(),
            attempt: step["attempt"].as_u64().unwrap(),
            digest: step["digest"].clone(),
            body: None,
        });
    }
    fn post(&mut self, message: Message) {
        if self.mishap(6) {
            return;
        }
        if message.body.is_none() && self.mishap(10) {
            // A proxy that repeats what it carries.
            self.wire.push(message.clone());
        }
        self.wire.push(message);
    }

    /// The target takes the messages in any order.
    fn arrive(&mut self) {
        if self.wire.is_empty() {
            return;
        }
        let n = self.random(self.wire.len() as u64) as usize;
        let message = self.wire.swap_remove(n);
        let answer = self.answer(&message);
        if !self.mishap(6) {
            if self.mishap(8) {
                let copy = (message.request.clone(), message.key.clone(), answer.clone());
                self.mail.push(copy);
            }
            self.mail.push((message.request, message.key, answer));
        }
    }
    fn answer(&mut self, m: &Message) -> Value {
        let slot = (m.key.clone(), m.attempt);
        if let Some(known) = self.target.sealed.get(&slot) {
            return known.clone();
        }
        let receipt = format!("receipt-{}", self.next());
        let mut verdict = "not_applied";
        let mut units = 0;
        match &m.body {
            None if self.mishap(5) => {
                return json!({"digest":m.digest,"attempt":m.attempt,"verdict":"unknown",
                    "receipt":receipt});
            }
            Some((_, _, expires)) if self.now >= *expires => {}
            Some(_) if self.mishap(12) => verdict = "rejected",
            Some(_) if self.mishap(8) => {}
            Some((asked, original, _)) => {
                // I4: a repeated attempt never meets an entry of its own.
                assert!(!self.target.entries.contains_key(&m.key), "{} twice", m.key);
                (verdict, units) = ("applied", *asked);
                self.target.entries.insert(
                    m.key.clone(),
                    Entry {
                        units,
                        receipt: receipt.clone(),
                        original: original.clone(),
                    },
                );
            }
            None => {}
        }
        let answer = json!({"digest":m.digest,"attempt":m.attempt,"verdict":verdict,
            "receipt":receipt,"units":units,"closed":true});
        self.target.sealed.insert(slot, answer.clone());
        answer
    }
    fn receive(&mut self) {
        if self.mail.is_empty() {
            return;
        }
        let n = self.random(self.mail.len() as u64) as usize;
        let (request, key, evidence) = self.mail.swap_remove(n);
        if saga::nothing_new(&self.ledger, &request, &key, &evidence).unwrap() {
            return;
        }
        let message = format!("message-{}", self.next());
        let command = json!({"kind":"receive","key":key,"target":"bank","message_id":message,
            "evidence":evidence});
        self.run(&request, Observer, command).unwrap();
        // The target never contradicts itself, so nothing here may look like it did.
        assert!(!disputed(&self.ledger, &request).unwrap(), "{evidence}");
    }

    /// An approver answers what waits for one, or takes an earlier answer back.
    fn approve(&mut self, i: usize) {
        if ended(&self.requests[i]) {
            return;
        }
        let step = self.decide(i);
        let id = self.requests[i]["id"].as_str().unwrap().to_owned();
        let key = step["key"].as_str().unwrap_or_default().to_owned();
        if step["op"] == "permit" && self.mishap(4) {
            self.withdraw(&id, &key, &step);
        } else if step["op"] == "approve" {
            let (digest, attempt) = (&step["digest"], &step["attempt"]);
            if self.mishap(20) {
                let command = json!({"kind":"reject","key":key,"digest":digest,"attempt":attempt,
                    "reason":"no"});
                self.run(&id, Approver, command).unwrap();
                if is_stopped(&self.ledger, &id).unwrap() {
                    self.requests[i]["status"] = json!("cancelling");
                }
                return;
            }
            let last = step["expires_at"].as_u64().unwrap();
            let until = (self.now + 1 + self.random(9_000)).min(last);
            let command = json!({"kind":"approve","key":key,"digest":digest,"until":until});
            if self.run(&id, Approver, command).is_ok() {
                self.approved.insert(key, until);
            }
        }
    }
    fn withdraw(&mut self, id: &str, key: &str, step: &Value) {
        if self.random(2) == 0 {
            // The approver lost the right to approve.
            let auth = Authority {
                request_id: id,
                principal: "platform",
                lease: "node",
                now_ms: self.now,
                permission: Worker,
            };
            assert!(saga::void_approval(&mut self.ledger, &auth, key, "revoked").unwrap());
        } else {
            let until = self.approved[key];
            let command = json!({"kind":"revoke","key":key,"digest":step["digest"],"until":until});
            self.run(id, Approver, command).unwrap();
        }
        self.approved.remove(key);
    }

    /// An administrator decides about what nobody may undo by himself.
    fn resolve(&mut self, i: usize) {
        if ended(&self.requests[i]) {
            return;
        }
        let step = self.decide(i);
        if step["op"] != "review" {
            return;
        }
        let id = self.requests[i]["id"].as_str().unwrap().to_owned();
        let key = step["key"].as_str().unwrap().to_owned();
        let left = step["remaining"].as_u64().unwrap_or(0);
        if step["reason"] == "undo_refused" && left > 0 && self.random(3) > 0 {
            let units = 1 + self.random(left);
            return self.inverse(i, &key, units);
        }
        let waive = |units: &Value| {
            json!({"kind":"waive","key":key,"revision":step["revision"],"units":units,
                "responsible":"treasury","reason":"agreed"})
        };
        assert!(self.run(&id, Admin, waive(&json!(PRICE + 1))).is_err());
        self.run(&id, Admin, waive(&step["residual"])).unwrap();
    }

    fn step(&mut self) {
        self.now += self.random(250);
        let n = self.requests.len() as u64;
        let i = self.random(n) as usize;
        match self.random(20) {
            0 if n < 5 => self.open(Value::Null),
            1 | 2 if n < 10 => self.refund(),
            3 if self.mishap(4) => self.stop(i),
            4 => self.now += self.random(12_000),
            5 | 6 => self.approve(i),
            7..=9 => self.arrive(),
            10..=12 => self.receive(),
            13 => self.resolve(i),
            _ => self.drive(i),
        }
        self.balance();
    }

    /// I5, in the books of the target: no entry ever gives back more than it took.
    fn balance(&self) {
        let mut taken: BTreeMap<&str, u64> = BTreeMap::new();
        for entry in self.target.entries.values() {
            if let Some(original) = &entry.original {
                *taken.entry(original).or_default() += entry.units;
            }
        }
        for entry in self.target.entries.values() {
            let back = taken.remove(entry.receipt.as_str()).unwrap_or(0);
            assert!(back <= entry.units, "{back} of {}", entry.units);
        }
        assert!(taken.is_empty(), "a refund names no entry: {taken:?}");
    }

    /// The faults are over: every request comes to an end that agrees with the target.
    fn finish(&mut self) {
        self.faults = false;
        for _ in 0..4_000 {
            let Some(i) = self.requests.iter().position(|r| !ended(r)) else {
                break;
            };
            self.now += 50;
            self.drive(i);
            self.approve(i);
            self.arrive();
            self.receive();
            self.resolve(i);
        }
        while !(self.wire.is_empty() && self.mail.is_empty()) {
            self.arrive();
            self.receive();
        }
        self.balance();
        for r in &self.requests {
            assert!(ended(r), "{r}");
            self.compare(r);
        }
    }
    fn compare(&self, r: &Value) {
        let id = r["id"].as_str().unwrap();
        let own = |key: &str| self.target.entries.get(key);
        let mut outside = 0;
        for (key, meta) in r["saga_ops"].as_object().unwrap() {
            let row = planned(&self.ledger, id, key).unwrap();
            let posted = own(key).map_or(0, |entry| entry.units);
            assert_eq!(row["applied"], posted, "{key}");
            match meta["reverse"].is_null() {
                true => outside += posted,
                false => outside -= posted,
            }
        }
        let left: u64 = residuals(&self.ledger, id)
            .unwrap()
            .iter()
            .map(|item| item["units"].as_u64().unwrap())
            .sum();
        match r["status"].as_str().unwrap() {
            "completed" if r["refunds"].is_null() => assert_eq!(outside, 2 * PRICE),
            "completed" => assert!(outside > 0),
            // An amount outside always has somebody who answers for exactly that amount.
            _ => assert_eq!(outside, left),
        }
    }
}

#[test]
fn no_order_of_events_loses_or_repeats_money() {
    let chosen = std::env::var("DEVDESK_SEED").ok();
    let seeds = match chosen.map(|seed| seed.parse().unwrap()) {
        Some(seed) => seed..seed + 1,
        None => 0..SEEDS,
    };
    let mut ends: BTreeMap<String, u64> = BTreeMap::new();
    for seed in seeds.clone() {
        let _trail = Trail(seed);
        let mut world = World::new(seed);
        world.open(Value::Null);
        for _ in 0..STEPS {
            world.step();
        }
        world.finish();
        for r in &world.requests {
            let kind = if r["refunds"].is_null() {
                "sale"
            } else {
                "refund"
            };
            let end = format!("{kind} {}", r["status"].as_str().unwrap());
            *ends.entry(end).or_default() += 1;
        }
    }
    // The runs have to reach every end, or they prove little.
    if seeds.count() > 1 {
        for end in [
            "sale completed",
            "sale cancelled",
            "sale failed",
            "refund completed",
        ] {
            assert!(ends.get(end).is_some_and(|n| *n > 10), "{ends:?}");
        }
    }
}
