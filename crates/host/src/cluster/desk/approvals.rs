//! Everything the signed-in person may decide now, over all requests, the oldest first.
use super::*;

/// How often one call looks for more requests before it returns a short page.
const BATCHES: usize = 8;

pub(super) fn list(c: &Cluster, t: &mut Tx, a: &Value, p: &Value) -> Outcome<Value> {
    let mut desk = Desk {
        c,
        actor: a,
        role: text(a, "role")?,
        principal: text(a, "principal")?,
        whole: None,
        stock: None,
    };
    if !p["request_id"].is_null() {
        let r = t.get("request", text(p, "request_id")?)?;
        let items = if r.is_null() || terminal(&r) {
            vec![]
        } else {
            desk.items(t, &r)?
        };
        return Ok(json!({"items":items,"next_cursor":null}));
    }
    let wanted = size(p)?;
    let mut last = position(p)?;
    let mut items = vec![];
    for _ in 0..BATCHES {
        let asked = Asked {
            role: desk.role,
            owner: (desk.role == "requester").then_some(desk.principal),
            ledger_only: c.cfg["transaction_only"] == true,
        };
        let batch = t.asking(&asked, borrowed(&last), wanted as i64)?;
        for r in &batch {
            items.extend(desk.items(t, r)?);
            last = after(r);
            if items.len() >= wanted {
                return Ok(json!({"items":items,"next_cursor":cursor(&last)}));
            }
        }
        if batch.len() < wanted {
            return Ok(json!({"items":items,"next_cursor":null}));
        }
    }
    Ok(json!({"items":items,"next_cursor":cursor(&last)}))
}

struct Desk<'a> {
    c: &'a Cluster,
    actor: &'a Value,
    role: &'a str,
    principal: &'a str,
    /// The ledger of a scope that is not split, read once.
    whole: Option<Value>,
    /// The balances that writes of agents would change, read once.
    stock: Option<Value>,
}

impl Desk<'_> {
    fn items(&mut self, t: &mut Tx, r: &Value) -> Outcome<Vec<Value>> {
        let mut found = vec![];
        if r["status"] == "waiting_interaction" && r["interaction"]["role"] == self.role {
            found.extend(self.question(t, r)?);
        }
        if self.role != "approver" || r["owner"] == self.principal {
            return Ok(found);
        }
        let writes = bridge::awaiting(self.c, t, r, self.principal, &mut self.stock)?;
        found.extend(writes);
        if transactional(self.c)
            && (r["has_transactions"] == true || self.c.cfg["transaction_only"] == true)
        {
            found.extend(self.operations(t, r)?);
        }
        Ok(found)
    }

    fn question(&self, t: &mut Tx, r: &Value) -> Outcome<Option<Value>> {
        if (self.role == "requester" && r["owner"] != self.principal)
            || (self.role == "approver" && r["owner"] == self.principal)
        {
            return Ok(None);
        }
        let q = &r["interaction"];
        let mut blocked = verdict(admission::recheck(self.c, r, t.now))?.err();
        if blocked.is_none() {
            blocked = verdict(binding::forward(t, r))?.err();
        }
        if q["quorum"].is_number() {
            let prior = r["decisions"].as_array().map(Vec::as_slice);
            let prior = prior.unwrap_or_default();
            if self.role != "approver"
                || r["owner"] == self.principal
                || kernel::decision::remaining(q, prior, self.principal).is_err()
            {
                return Ok(None);
            }
            let votes = prior
                .iter()
                .filter(|d| d["interaction_id"] == q["interaction_id"]);
            for vote in votes {
                if verdict(authorize(t, &vote["actor"]))?.is_err() {
                    blocked = Some("approval_revoked".into());
                }
            }
        }
        Ok(Some(json!({"kind":"question","request_id":r["id"],
            "key":q["interaction_id"],"version":hash(&(&q["interaction_id"],&q["revision"])),
            "asked_by":r["owner"],"since":r["progress_at"],"request":api::visible(api::view(r), self.role),
            "expired":q["expires_at"].as_u64().is_some_and(|until| until <= t.now),
            "valid_until":q["expires_at"],"blocked":blocked,
            "decisions":if blocked.is_none() {q["actions"].clone()} else {json!([])}})))
    }

    fn operations(&mut self, t: &mut Tx, r: &Value) -> Outcome<Vec<Value>> {
        let id = text(r, "id")?;
        let own;
        let ledger = if t.split() {
            own = t.ledger_of(id)?;
            &own
        } else {
            if self.whole.is_none() {
                self.whole = Some(t.get("meta", "transactions")?);
            }
            self.whole.as_ref().ok_or("missing_ledger_read")?
        };
        let mut book = tx::Book::open(ledger).map_err(|e| e.code)?;
        for key in book.approved(id, t.now) {
            let approver = &r["approvers"][hash(&key)];
            if !approver.is_null() && verdict(authorize(t, approver))?.is_err() {
                book.without_approval(id, t.now, &key, "approval_revoked")
                    .map_err(|e| e.code)?;
            }
        }
        book.awaiting(id, t.now)
            .into_iter()
            .map(|seen| self.operation(r, ledger, seen, t.now))
            .collect()
    }

    fn operation(&self, r: &Value, ledger: &Value, mut seen: Value, now: u64) -> Outcome<Value> {
        let key = text(&seen, "key")?.to_owned();
        let meta = &r["saga_ops"][&key];
        let until = [&seen["expires_at"], &self.actor["expires_at"]]
            .iter()
            .filter_map(|v| v.as_u64())
            .min()
            .ok_or("invalid_expiry")?;
        let (mut decisions, mut blocked) = (vec![], None);
        for kind in ["approve", "reject"] {
            let body = json!({"op":"command","command":{"kind":kind,"key":key,"until":until}});
            let answer = decision::acceptable(self.c, r, ledger, self.actor, &body, now);
            match verdict(answer)? {
                Ok(()) => decisions.push(kind),
                Err(code) => blocked = Some(code),
            }
        }
        let route = &self.c.cfg["saga_targets"][text(&seen, "target")?];
        let target = json!({"name":seen["target"],"merchant":route["merchant"],
            "account":route["account"],"recipient":route["recipient"]});
        let ended = seen["earlier"].as_array().and_then(|items| items.last());
        let ended = ended.and_then(|approval| approval["ended_at"].as_u64());
        seen["since"] = json!(r["progress_at"].as_u64().max(ended));
        seen["kind"] = json!("transaction");
        seen["request_id"] = r["id"].clone();
        seen["service"] = r["service"].clone();
        seen["asked_by"] = r["owner"].clone();
        seen["version"] = json!(hash(&(&key, &seen["digest"], &seen["revision"])));
        seen["direction"] = json!(if seen["reverse"].is_string() {
            "reverse"
        } else if seen["original"].is_object() {
            "refund"
        } else {
            "forward"
        });
        for field in ["name", "action", "subject"] {
            seen[field] = meta[field].clone();
        }
        if seen["name"].is_null() {
            seen["name"] = r["transaction_bindings"][&key]["operation"].clone();
        }
        seen["team"] = meta["owner"].clone();
        seen["business_attempt"] = meta["business"]["grant"].clone();
        seen["target"] = target;
        seen["valid_until"] = json!(until);
        seen["decisions"] = json!(decisions);
        seen["blocked"] = json!(blocked);
        Ok(seen)
    }
}
