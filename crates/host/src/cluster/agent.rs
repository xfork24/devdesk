//! Scoped workflow sessions. The isolated harness receives only
//! its frozen input. A lost grant never automatically restarts a paid turn.
use super::*;
mod calls;
pub(super) mod desk;

/// `grant_ms` of a position: the first value, the smallest and the largest.
pub(super) const GRANT_MS: (u64, u64, u64) = (120_000, 1_000, 120_000);

pub(super) fn prepare(c: &Cluster, r: &mut Value, e: &Value) -> Outcome<()> {
    let op = &r["contract"]["operations"][text(e, "operation")?];
    let role = text(&op["fixed"], "role")?;
    let binding = &c.cfg["agents"][role];
    text(binding, "principal")?;
    text(binding, "model")?;
    let skill = release::improvement::skill(&c.cfg, &r["manifest"])?;
    r["round"] = kernel::capability::round(r, e, binding, skill, DomainPackages::validate_service)
        .map_err(|e| e.code)?;
    // Whether the model is chosen when a turn is claimed, or is the one of the binding.
    r["round"]["chosen"] = json!(agent_provider::chosen(&r["contract"]));
    r["status"] = json!("waiting_agent");
    Ok(())
}
pub(super) fn revoke(round: &mut Value, now: u64) {
    end_turn(round, false, now);
}
fn end_turn(round: &mut Value, awaiting: bool, now: u64) {
    for key in ["grant", "actor", "generation", "until"] {
        round[key] = Value::Null;
    }
    kernel::tool::calls::end_turn(round, awaiting, now);
}

fn checkpoint(r: &mut Value, p: &Value, principal: &str, at: u64) -> Outcome<Value> {
    let round = &mut r["round"];
    let turn = round["turn"].as_u64().unwrap_or(1);
    checked(p["round_id"] == round["id"] && p["turn"] == turn, "stale")?;
    checked(round["checkpoint"]["turn"] != turn, "already_checkpointed")?;
    let message = text(p, "message")?;
    let context = calls::context(p, round, message)?;
    let checkpoint =
        json!({"turn":turn,"digest":hash(&(context,message,&round["id"],turn)), "context":context});
    let entry = json!({"turn":turn,"actor":principal,"role":round["role"],"model":round["provider"].get("model").unwrap_or(&round["binding"]["model"]),
        "message":message,"at":at,"context_digest":checkpoint["digest"]});
    if round["discussion"].is_null() {
        round["discussion"] = json!([])
    }
    round["discussion"]
        .as_array_mut()
        .ok_or("invalid_context")?
        .push(entry);
    kernel::turn::keep(round, context);
    round["checkpoint"] = checkpoint;
    Ok(json!({"turn":turn,"checkpoint":round["checkpoint"]["digest"]}))
}

/// A voluntary handoff or explicit reconciliation of an expired turn may
/// preserve completed tool receipts and open questions, but never a grant or unused approval.
/// `awaiting`: the agent hands over because it waits for a person. What that person has decided
/// meanwhile is what it waits for, so it stays.
fn handoff(round: &mut Value, p: &Value, now: u64) -> Outcome<Value> {
    let turn = round["turn"].as_u64().unwrap_or(1);
    // Whoever hands over because a person has to decide has not used up a turn.
    let awaiting = p["awaiting"] == true;
    let waiting = kernel::turn::asked(round) || (awaiting && kernel::turn::awaited(round));
    checked(waiting || kernel::turn::another(round), "turn_limit")?;
    checked(
        round["id"] == p["round_id"]
            && p["turn"] == turn
            && round["checkpoint"]["turn"] == turn
            && round["checkpoint"]["context"].is_object()
            && round["checkpoint"]["digest"] == p["checkpoint"],
        "needs_reconciliation",
    )?;
    end_turn(round, awaiting, now);
    round["turn"] = json!(turn + 1);
    if waiting {
        kernel::turn::exempt(round);
    }
    Ok(json!({"turn":turn+1,"round_id":round["id"],"revoked":true}))
}
pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    if matches!(method, "service.agent.waiting" | "service.agent.status") {
        return desk::handle(c, a, method, p);
    }
    let principal = text(a, "principal")?;
    let rid = text(p, "request_id")?;
    // The request is the first record a transaction locks, so two instances of a round and the
    // approvers of its writes follow each other here and hold up nobody else.
    let act = |t: &mut Tx| {
        let mut r = t.get("request", rid)?;
        if matches!(
            method,
            "service.agent.review_rollback" | "service.agent.rollback"
        ) {
            return rollback::resolve(c, t, &mut r, a, method, p);
        }
        if r["status"] == "waiting_agent" {
            binding::forward(t, &r)?;
        }
        if method != "service.agent.reconcile" {
            admission::recheck(c, &r, t.now)?;
        }
        if matches!(
            method,
            "service.agent.tool"
                | "service.agent.review_tool"
                | "service.agent.approve_tool"
                | "service.agent.reject_tool"
                | "service.agent.provision"
        ) {
            return bridge::handle(c, t, &mut r, a, method, p);
        }
        if method == "service.agent.reconcile" {
            checked(
                a["role"] == "admin"
                    && r["status"] == "waiting_agent"
                    && r["round"]["id"] == p["round_id"],
                "denied",
            )?;
            checked(
                r["round"]["until"].as_u64().is_some_and(|u| u <= t.now),
                "active_grant",
            )?;
            let proof = text(p, "evidence")?;
            agent_provider::account(t, &mut r, "reconciled")?;
            let about =
                json!({"request_id":rid,"reason":proof,"detail":{"round_id":p["round_id"]}});
            audit::note(t, audit::Kind::Decision, text(p, "decision")?, a, about)?;
            if p["decision"] == "resume_checkpoint" {
                // What was kept with the last answer is as good as a checkpoint for a person.
                let round = &mut r["round"];
                if round["checkpoint"]["turn"] != round["turn"]
                    && round["progress"]["turn"] == round["turn"]
                {
                    round["checkpoint"] = round["progress"].clone();
                }
                let ack = handoff(&mut r["round"], p, t.now)?;
                r["round"]["resolution"] =
                    json!({"principal":principal,"evidence":proof,"decision":"resume_checkpoint"});
                c.save(t, &mut r, "agent.reconciled", None)?;
                return Ok(ack);
            }
            checked(p["decision"] == "close_without_retry", "invalid_decision")?;
            revoke(&mut r["round"], t.now);
            r["round"]["resolution"] = json!({"principal":principal,"evidence":proof});
            let error = coded("agent_turn_unresolved");
            let end = kernel::transition::given_up(&mut r, &error, "agent.closed", t.now);
            c.save(t, &mut r, &end.event, None)?;
            return Ok(json!({"closed":true}));
        }
        checked(a["role"] == "agent", "denied")?;
        let key = hash(&(principal, rid, method, text(p, "command_id")?));
        let old = t.get("agent_command", &key)?;
        if !old.is_null() {
            checked(old["signature"] == hash(p), "idempotency_conflict")?;
            checked(method != "service.agent.claim", "needs_reconciliation")?;
            return Ok(old["result"].clone());
        }
        let round = &r["round"];
        checked(
            r["status"] == "waiting_agent"
                && round["binding"]["principal"] == principal
                && c.cfg["agents"][text(round, "role")?] == round["binding"],
            "denied",
        )?;
        if method == "service.agent.claim" {
            calls::resume(c, t, &mut r)?;
            let round = &r["round"];
            checked(round["grant"].is_null(), "needs_reconciliation")?;
            let recorded = p["recorded"] == true;
            if recorded && kernel::tool::calls::waiting(round) {
                // The question of the lost turn can be decided now. Nobody holds the round meanwhile.
                return Ok(json!({"claimed":false,"reason":"awaiting_approval"}));
            }
            let turn = round["turn"].as_u64().unwrap_or(1);
            checked(
                turn == 1
                    || (round["checkpoint"]["turn"] == turn - 1
                        && round["checkpoint"]["context"].is_object()),
                "needs_reconciliation",
            )?;
            kernel::turn::begin(&mut r["round"], recorded, t.now);
            agent_provider::reserve(c, t, &mut r)?;
            let round = &r["round"];
            let model = round["provider"]
                .get("model")
                .unwrap_or(&round["binding"]["model"]);
            let grant = id();
            let (first, low, high) = GRANT_MS;
            let duration = round["binding"]["grant_ms"].as_u64();
            let duration = duration.unwrap_or(first).clamp(low, high);
            let mut response = json!({"skill":round["skill"],"grant":grant,"role":round["role"],"input":round["input"],"round_id":round["id"],"model":model,
                "turn":turn,"at":t.now,"until":t.now+duration,"spec":round["spec"],
                "instructions":round["binding"]["instructions"],"context":round["checkpoint"]["context"]});
            for (key, value) in bridge::offer(round).as_object().into_iter().flatten() {
                response[key] = value.clone();
            }
            r["round"]["actor"] = credential(a);
            r["round"]["grant"] = json!(hash(&grant));
            r["round"]["until"] = json!(t.now + duration);
            r["round"]["generation"] = c.cfg["generation"].clone();
            // Keep a claim tombstone, never the grant itself. A delayed HTTP
            // retry of a previous claim cannot accidentally acquire a new turn.
            t.put(
                "agent_command",
                &key,
                &json!({"signature":hash(p),"issued":turn}),
                None,
            )?;
            c.save(t, &mut r, "agent.claimed", None)?;
            return Ok(response);
        }
        checked(
            round["actor"] == credential(a)
                && round["grant"] == hash(&text(p, "grant")?)
                && round["generation"] == c.cfg["generation"]
                && round["until"].as_u64().is_some_and(|u| u > t.now),
            "stale",
        )?;
        if matches!(
            method,
            "service.agent.send" | "service.agent.settle" | "service.agent.release"
        ) {
            let ack = calls::handle(c, t, &mut r, method, p)?;
            t.put(
                "agent_command",
                &key,
                &json!({"signature":hash(p),"result":ack}),
                None,
            )?;
            return Ok(ack);
        }
        if matches!(method, "service.agent.checkpoint" | "service.agent.yield") {
            let (event, ack) = if method == "service.agent.checkpoint" {
                ("agent.checkpoint", checkpoint(&mut r, p, principal, t.now)?)
            } else {
                let ack = handoff(&mut r["round"], p, t.now)?;
                if !p["code"].is_null() {
                    calls::set_back(&mut r, p, t.now)?;
                }
                ("agent.yielded", ack)
            };
            agent_provider::account(t, &mut r, event)?;
            c.save(t, &mut r, event, None)?;
            t.put(
                "agent_command",
                &key,
                &json!({"signature":hash(p),"result":ack}),
                None,
            )?;
            return Ok(ack);
        }
        checked(method == "service.agent.deliver", "denied")?;
        checked(
            p["delivery"].to_string().len() <= 65536
                && !p["delivery"].to_string().contains(text(p, "grant")?),
            "invalid_delivery",
        )?;
        let result =
            kernel::capability::delivery(round, &p["delivery"], DomainPackages::validate_service);
        let ok = result.is_ok();
        let note = &p["note"];
        checked(
            note.is_null() || note.as_str().is_some_and(|n| n.len() <= 512),
            "invalid_note",
        )?;
        let reference = hash(&(rid, &round["id"], &round["turn"], &p["delivery"]));
        let ack = json!({"round_id":round["id"],"accepted":ok,"digest":hash(&p["delivery"]),"delivery_ref":reference,
            "turn":round["turn"],"reason":if ok{"spec_satisfied"}else{"spec_mismatch"},
            "detail":result.as_ref().err().map(|e|&e.message),"note":note});
        t.put(
            "agent_delivery",
            &reference,
            &json!({"request_id":rid,"round_id":round["id"],"turn":round["turn"],
            "actor":principal,"delivery":p["delivery"],"decision":ack}),
            None,
        )?;
        agent_provider::account(t, &mut r, "delivery")?;
        revoke(&mut r["round"], t.now);
        r["round"]["delivery"] = p["delivery"].clone();
        r["round"]["decision"] = ack.clone();
        match result {
            Ok(receipt) => {
                r["receipt"] = receipt;
                r["status"] = json!("queued");
                c.save(t, &mut r, "delivery.accepted", Some(t.now))?;
            }
            Err(error) => {
                let end = kernel::decision::record_failure(&mut r, &error, t.now, false);
                c.save(t, &mut r, &end.event, None)?;
            }
        }
        t.put(
            "agent_command",
            &key,
            &json!({"signature":hash(p),"result":ack}),
            None,
        )?;
        Ok(ack)
    };
    // Whoever only looks locks nothing.
    if matches!(
        method,
        "service.agent.review_tool" | "service.agent.review_rollback"
    ) {
        c.viewed(a, act)
    } else {
        c.together(a, act)
    }
}
