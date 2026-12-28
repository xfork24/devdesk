//! One request as its operator sees it: the steps, the business operations with their evidence,
//! and the actions that would be accepted now, each with what it asks for.
use super::*;
use kernel::handling::Move;

pub(super) fn show(c: &Cluster, t: &mut Tx, a: &Value, p: &Value) -> Outcome<Value> {
    let (role, principal) = (text(a, "role")?, text(a, "principal")?);
    let id = text(p, "request_id")?;
    let r = t.get("request", id)?;
    let operator = role == "admin";
    checked(
        r.is_object() && (operator || role == "requester" && r["owner"] == principal),
        "denied",
    )?;
    let ledger = if r["has_transactions"] == true || c.cfg["transaction_only"] == true {
        t.ledger_of(id)?
    } else {
        Value::Null
    };
    let operations = operations(&ledger, &r, t.now, operator)?;
    let mut request = api::view(&r);
    let turn = kernel::handling::turn(&r);
    let line = requests::summary(&r, turn, role);
    for (key, value) in line.as_object().into_iter().flatten() {
        request[key] = value.clone();
    }
    for key in ["step", "resolutions"] {
        request[key] = r[key].clone();
    }
    if operator {
        for key in ["epoch", "step_errors", "lease_losses", "tx_abort"] {
            request[key] = r[key].clone();
        }
        request["lease_until"] = r["until"].clone();
    }
    let offers = Offers {
        c,
        r: &r,
        ledger: &ledger,
        actor: a,
        principal,
    };
    let actions = if operator {
        offers.operator(t, &operations)?
    } else {
        offers.cancel(t, "service.cancel", &operations)?
    };
    let offered: Vec<_> = actions
        .iter()
        .filter_map(|i| i["action"].as_str())
        .collect();
    let others = request["handling"]["actions"].as_array().cloned();
    let elsewhere: Vec<_> = others
        .into_iter()
        .flatten()
        .filter(|i| {
            !i["action"]
                .as_str()
                .is_some_and(|name| offered.contains(&name))
        })
        .collect();
    Ok(
        json!({"request":request,"operations":operations,"actions":actions,
        "elsewhere":elsewhere,"own_request":r["owner"] == principal}),
    )
}

fn operations(ledger: &Value, r: &Value, now: u64, full: bool) -> Outcome<Vec<Value>> {
    if ledger.is_null() {
        return Ok(vec![]);
    }
    let book = tx::Book::open(ledger).map_err(|e| e.code)?;
    let mut found = book
        .operations(text(r, "id")?, now, full)
        .map_err(|e| e.code)?;
    for item in &mut found {
        let meta = &r["saga_ops"][text(item, "key")?];
        for field in ["name", "action", "subject", "reversible_until"] {
            item[field] = meta[field].clone();
        }
        item["team"] = meta["owner"].clone();
    }
    let order = r["saga_order"].as_array();
    let place = |item: &Value| order.and_then(|o| o.iter().position(|key| *key == item["key"]));
    found.sort_by_key(place);
    Ok(found)
}

struct Offers<'a> {
    c: &'a Cluster,
    r: &'a Value,
    ledger: &'a Value,
    actor: &'a Value,
    principal: &'a str,
}

/// Any text is as good as another here: what is asked is whether the action is allowed at all.
const ANY: &str = "-";

fn words(name: &str) -> Value {
    json!({"name":name,"type":"text"})
}

impl Offers<'_> {
    fn operator(&self, t: &mut Tx, operations: &[Value]) -> Outcome<Vec<Value>> {
        let mut found = vec![];
        let mut copy = self.r.clone();
        if kernel::handling::resume(&mut copy, self.principal, ANY, t.now).is_ok() {
            found.push(json!({"action":"resume","method":"service.resolve",
                "inputs":[words("reason")]}));
        }
        // Whoever placed the order does not decide what becomes of its money.
        if self.r["owner"] != self.principal {
            // The platform takes back one entry after the other. The open question names the one
            // it cannot, the others may still go back by themselves. Without a question the
            // platform is at work, and nobody has to sign for what it is about to take back.
            let handling = kernel::handling::shown(self.r, false);
            let asked = &handling["operation"]["key"];
            for item in operations.iter().filter(|_| !handling.is_null()) {
                if item["reverse"].is_null() && (asked.is_null() || *asked == item["key"]) {
                    found.extend(self.settle(t, item)?);
                }
            }
            found.extend(self.attempt(t, operations)?);
        }
        for item in operations {
            found.extend(self.ask(t, item)?);
        }
        found.extend(self.cancel(t, "service.resolve", operations)?);
        Ok(found)
    }

    /// Ends the request. `leaves`: what the target has done or may still do, which the end of
    /// the request does not take back by itself.
    fn cancel(&self, t: &mut Tx, method: &str, operations: &[Value]) -> Outcome<Vec<Value>> {
        let r = self.r;
        if terminal(r) || r["status"] == "cancelling" || material::uncertain(t, r)? {
            return Ok(vec![]);
        }
        if r["has_transactions"] == true || self.c.cfg["transaction_only"] == true {
            let (mut ledger, mut copy) = (self.ledger.clone(), r.clone());
            if verdict(transactions::cancel(&mut ledger, &mut copy, self.principal))?.is_err() {
                return Ok(vec![]);
            }
        }
        let leaves: Vec<_> = operations
            .iter()
            .filter(|i| {
                i["residual"] != 0 || matches!(i["stage"].as_str(), Some("sent" | "conflict"))
            })
            .map(|i| {
                json!({"key":i["key"],"name":i["name"],"target":i["target"],"stage":i["stage"],
                    "units":if i["residual"] == 0 {&i["units"]} else {&i["residual"]},
                    "currency":i["currency"],"receipt":i["receipt"]})
            })
            .collect();
        let inputs = if method == "service.resolve" {
            json!([words("reason")])
        } else {
            json!([])
        };
        Ok(vec![
            json!({"action":"cancel","method":method,"inputs":inputs,"leaves":leaves}),
        ])
    }

    /// What may become of an entry that stays with its target.
    fn settle(&self, t: &mut Tx, item: &Value) -> Outcome<Vec<Value>> {
        let mut found = vec![];
        let key = &item["key"];
        let about = json!({"method":"service.resolve","key":key,"name":item["name"],
            "currency":item["currency"]});
        // All that is left, or the part the contract plans by itself.
        for units in [&item["remaining"], &Value::Null] {
            let (mut ledger, mut copy) = (self.ledger.clone(), self.r.clone());
            let wanted = json!({"key":key,"units":units});
            let asked = saga::plan_undo(self.c, t, &mut copy, &mut ledger, &wanted);
            if let Ok(planned) = verdict(asked)? {
                let mut offer = about.clone();
                offer["action"] = json!("replace_undo");
                offer["inputs"] = json!([{"name":"units","type":"integer","min":1,
                    "max":planned["units"],"value":planned["units"]},words("reason")]);
                found.push(offer);
                break;
            }
        }
        let mut ledger = self.ledger.clone();
        let residue = json!({"responsible":ANY,"items":[{"key":key,"units":item["residual"]}]});
        let asked = saga::waive(&mut ledger, self.r, t.now, self.principal, ANY, &residue);
        if verdict(asked)?.is_ok() {
            let mut offer = about;
            offer["action"] = json!("accept_residual");
            offer["inputs"] = json!([{"name":"units","type":"integer","exact":item["residual"]},
                words("responsible"),words("reason")]);
            found.push(offer);
        }
        Ok(found)
    }

    /// Another attempt at a business that has left no trace. One answer covers every operation
    /// on the same subject.
    fn attempt(&self, t: &mut Tx, operations: &[Value]) -> Outcome<Vec<Value>> {
        let mut found: Vec<Value> = vec![];
        for item in operations.iter().filter(|i| i["reverse"].is_null()) {
            if found.iter().any(|i| i["subject"] == item["subject"]) {
                continue;
            }
            let key = text(item, "key")?;
            let asked = saga::grants(self.c, t, self.r, self.ledger, self.principal, ANY, key);
            if let Ok(grants) = verdict(asked)? {
                let covers: Vec<_> = grants
                    .iter()
                    .map(|(name, _, grant)| json!({"name":name,"attempt":grant["attempt"]}))
                    .collect();
                found.push(
                    json!({"action":"allow_attempt","method":"service.resolve","key":key,
                    "subject":item["subject"],"covers":covers,"inputs":[words("reason")]}),
                );
            }
        }
        Ok(found)
    }

    /// Commands on the ledger about an entry whose outcome is not clear.
    fn ask(&self, t: &mut Tx, item: &Value) -> Outcome<Vec<Value>> {
        if !transactional(self.c) || item["audit"]["manual"] != true {
            return Ok(vec![]);
        }
        let (key, revision) = (&item["key"], &item["revision"]);
        let more = item["audit"]["probes"].as_u64().unwrap_or(0) + 1;
        let mut found = vec![];
        for (step, command, inputs) in [
            (
                Move::ExtendProbes,
                json!({"kind":"extend_probes","key":key,"revision":revision,"limit":more,
                    "until":t.now + 1,"reason":ANY}),
                json!([{"name":"limit","type":"integer","min":more},
                    {"name":"until","type":"time","min":t.now},words("reason")]),
            ),
            (
                Move::Correction,
                json!({"kind":"correction","key":key,"revision":revision,"ticket":ANY,
                    "assignee":ANY}),
                json!([words("ticket"), words("assignee")]),
            ),
        ] {
            let body = json!({"op":"command","command_id":ANY,"command":command});
            if self.accepted(&body, t.now)? {
                found.push(
                    json!({"action":step.name(),"method":"service.transaction","key":key,
                    "revision":revision,"name":item["name"],"inputs":inputs}),
                );
            }
        }
        Ok(found)
    }

    fn accepted(&self, body: &Value, now: u64) -> Outcome<bool> {
        let (c, r) = (self.c, self.r);
        let allowed = decision::acceptable(c, r, self.ledger, self.actor, body, now);
        if verdict(allowed)?.is_err() {
            return Ok(false);
        }
        let (mut ledger, mut copy) = (self.ledger.clone(), r.clone());
        let generation = text(&c.cfg, "generation")?;
        let asked = transactions::execute(
            &mut ledger,
            &mut copy,
            self.actor,
            body,
            "",
            now,
            generation,
        );
        Ok(verdict(asked)?.is_ok())
    }
}
