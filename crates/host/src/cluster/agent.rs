//! Scoped workflow sessions. The isolated harness receives only
//! its frozen input. A lost grant never automatically restarts a paid turn.
use super::*;

pub(super) fn prepare(c: &Cluster, r: &mut Value, e: &Value) -> Outcome<()> {
    let op = &r["contract"]["operations"][text(e, "operation")?];
    checked(
        op["kind"] == "command"
            && op["effect"] == "workflow"
            && op["target"] == "workflow.step.dispatch",
        "denied",
    )?;
    let role = text(&op["fixed"], "role")?;
    let spec = &r["contract"]["resources"][text(&op["fixed"], "spec")?];
    let binding = &c.cfg["agents"][role];
    text(binding, "principal")?;
    text(binding, "model")?;
    checked(
        spec.is_object() && op["input_schema"].is_object(),
        "invalid_spec",
    )?;
    DomainPackages::validate_service(&op["input_schema"], &e["input"]).map_err(|e| e.code)?;
    let key = kernel::command(r, "agent").map_err(|e| e.code)?;
    r["round"] = json!({"id":key,"turn":1,"discussion":[],"role":role,"binding":binding,"input":e["input"],"spec":spec});
    if let Some(skill) = release::improvement::skill(&c.cfg, &r["manifest"])? {
        checked(skill["role"] == r["round"]["role"], "skill_scope_mismatch")?;
        r["round"]["skill"] = skill;
    }
    r["status"] = json!("waiting_agent");
    Ok(())
}
pub(super) fn revoke(round: &mut Value) {
    for key in ["grant", "actor", "generation", "until", "approvals"] {
        round[key] = Value::Null;
    }
}

fn checkpoint(r: &mut Value, p: &Value, principal: &str, at: u64) -> Outcome<Value> {
    let round = &mut r["round"];
    let turn = round["turn"].as_u64().unwrap_or(1);
    checked(p["round_id"] == round["id"] && p["turn"] == turn, "stale")?;
    checked(round["checkpoint"]["turn"] != turn, "already_checkpointed")?;
    let message = text(p, "message")?;
    let context = &p["context"];
    let grant = text(p, "grant")?;
    checked(
        context.as_object().is_some_and(|v| !v.is_empty())
            && context.to_string().len() <= 16384
            && message.len() <= 4096
            && !message.contains(grant)
            && !context.to_string().contains(grant),
        "invalid_context",
    )?;
    let checkpoint =
        json!({"turn":turn,"digest":hash(&(context,message,&round["id"],turn)), "context":context});
    let entry = json!({"turn":turn,"actor":principal,"role":round["role"],"model":round["binding"]["model"],
        "message":message,"at":at,"context_digest":checkpoint["digest"]});
    if round["discussion"].is_null() {
        round["discussion"] = json!([])
    }
    round["discussion"]
        .as_array_mut()
        .ok_or("invalid_context")?
        .push(entry);
    round["checkpoint"] = checkpoint;
    Ok(json!({"turn":turn,"checkpoint":round["checkpoint"]["digest"]}))
}

/// A voluntary handoff or explicit reconciliation of an expired turn may
/// preserve completed tool receipts but never a grant or unused approval.
fn handoff(round: &mut Value, p: &Value) -> Outcome<Value> {
    let turn = round["turn"].as_u64().unwrap_or(1);
    checked(
        turn < round["binding"]["max_turns"]
            .as_u64()
            .unwrap_or(8)
            .clamp(1, 32),
        "turn_limit",
    )?;
    checked(
        round["id"] == p["round_id"]
            && p["turn"] == turn
            && round["checkpoint"]["turn"] == turn
            && round["checkpoint"]["context"].is_object()
            && round["checkpoint"]["digest"] == p["checkpoint"],
        "needs_reconciliation",
    )?;
    revoke(round);
    round["turn"] = json!(turn + 1);
    Ok(json!({"turn":turn+1,"round_id":round["id"],"revoked":true}))
}
pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    let principal = text(a, "principal")?;
    let rid = text(p, "request_id")?;
    c.authorized(a,|t|{
        let mut r=t.get("request",rid)?;
        if matches!(method,"service.agent.review_rollback"|"service.agent.rollback"){
            return rollback::resolve(c,t,&mut r,a,method,p);
        }
        if r["status"]=="waiting_agent" { binding::forward(t,&r)?; }
        if matches!(method,"service.agent.tool"|"service.agent.review_tool"|"service.agent.approve_tool"|"service.agent.provision"){
            return bridge::handle(c,t,&mut r,a,method,p)
        }
        if method=="service.agent.reconcile" {
            checked(a["role"]=="admin" && r["status"]=="waiting_agent" && r["round"]["id"]==p["round_id"],"denied")?;
            checked(r["round"]["until"].as_u64().is_some_and(|u|u<=t.now),"active_grant")?;
            let proof=text(p,"evidence")?;
            if p["decision"]=="resume_checkpoint" {
                let ack=handoff(&mut r["round"],p)?;
                r["round"]["resolution"]=json!({"principal":principal,"evidence":proof,"decision":"resume_checkpoint"});
                c.save(t,&mut r,"agent.reconciled",None)?;
                return Ok(ack);
            }
            checked(p["decision"]=="close_without_retry","invalid_decision")?;
            revoke(&mut r["round"]);
            r["round"]["resolution"]=json!({"principal":principal,"evidence":proof});
            r["status"]=json!("failed");
            r["error"]=json!({"code":"agent_turn_unresolved"});
            c.save(t,&mut r,"agent.closed",None)?;
            return Ok(json!({"closed":true}));
        }
        checked(a["role"]=="agent","denied")?;
        let key=hash(&(principal,rid,method,text(p,"command_id")?));
        let old=t.get("agent_command",&key)?;
        if !old.is_null(){
            checked(old["signature"]==hash(p),"idempotency_conflict")?;
            checked(method!="service.agent.claim","needs_reconciliation")?;
            return Ok(old["result"].clone())
        }
        let round=&r["round"];
        checked(r["status"]=="waiting_agent" && round["binding"]["principal"]==principal &&
            c.cfg["agents"][text(round,"role")?]==round["binding"],"denied")?;
        if method=="service.agent.claim" {
            checked(round["grant"].is_null(),"needs_reconciliation")?;
            let turn=round["turn"].as_u64().unwrap_or(1);
            checked(turn==1 || (round["checkpoint"]["turn"]==turn-1 && round["checkpoint"]["context"].is_object()),"needs_reconciliation")?;
            let grant=id();
            let duration=round["binding"]["grant_ms"].as_u64().unwrap_or(120000).clamp(1000,120000);
            let response=json!({"skill":round["skill"],"grant":grant,"role":round["role"],"input":round["input"],"round_id":round["id"],"model":round["binding"]["model"],
                "turn":turn,"until":t.now+duration,"context":round["checkpoint"]["context"],
                "tools":round["tool_receipts"].as_object().map(|items|items.keys().collect::<Vec<_>>()).unwrap_or_default()});
            r["round"]["actor"]=credential(a);
            r["round"]["grant"]=json!(hash(&grant));
            r["round"]["until"]=json!(t.now+duration);
            r["round"]["generation"]=c.cfg["generation"].clone();
            // Keep a claim tombstone, never the grant itself. A delayed HTTP
            // retry of a previous claim cannot accidentally acquire a new turn.
            t.put("agent_command",&key,&json!({"signature":hash(p),"issued":turn}),None)?;
            c.save(t,&mut r,"agent.claimed",None)?;
            return Ok(response)
        }
        checked(round["actor"]==credential(a) && round["grant"]==hash(&text(p,"grant")?) &&
            round["generation"]==c.cfg["generation"] && round["until"].as_u64().is_some_and(|u|u>t.now),"stale")?;
        if matches!(method,"service.agent.checkpoint"|"service.agent.yield"){
            let (event,ack)=if method=="service.agent.checkpoint"{
                ("agent.checkpoint",checkpoint(&mut r,p,principal,t.now)?)
            } else {
                ("agent.yielded",handoff(&mut r["round"],p)?)
            };
            c.save(t,&mut r,event,None)?;
            t.put("agent_command",&key,&json!({"signature":hash(p),"result":ack}),None)?;
            return Ok(ack)
        }
        checked(method=="service.agent.deliver","denied")?;
        checked(p["delivery"].to_string().len()<=65536 && !p["delivery"].to_string().contains(text(p,"grant")?),"invalid_delivery")?;
        let ok=DomainPackages::validate_service(&round["spec"],&p["delivery"]).is_ok();
        let reference=hash(&(rid,&round["id"],&round["turn"],&p["delivery"]));
        let ack=json!({"round_id":round["id"],"accepted":ok,"digest":hash(&p["delivery"]),"delivery_ref":reference,
            "turn":round["turn"],"reason":if ok{"spec_satisfied"}else{"spec_mismatch"}});
        t.put("agent_delivery",&reference,&json!({"request_id":rid,"round_id":round["id"],"turn":round["turn"],
            "actor":principal,"delivery":p["delivery"],"decision":ack}),None)?;
        revoke(&mut r["round"]);
        r["round"]["delivery"]=p["delivery"].clone();
        r["round"]["decision"]=ack.clone();
        if ok{
            r["receipt"]=json!({"round_id":ack["round_id"],"delivery":p["delivery"]});
            r["status"]=json!("queued");
            c.save(t,&mut r,"delivery.accepted",Some(t.now))?;
        }else{
            r["status"]=json!("failed");
            r["error"]=json!({"code":"delivery_rejected"});
            c.save(t,&mut r,"delivery.rejected",None)?;
        }
        t.put("agent_command",&key,&json!({"signature":hash(p),"result":ack}),None)?;
        Ok(ack)
    })
}
