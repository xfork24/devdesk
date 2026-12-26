//! One scoped, text-only workflow step. The isolated harness receives only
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
    r["round"] = json!({"id":key,"role":role,"binding":binding,"input":e["input"],"spec":spec});
    r["status"] = json!("waiting_agent");
    Ok(())
}
pub(super) fn handle(c: &Cluster, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    let principal = text(a, "principal")?;
    let rid = text(p, "request_id")?;
    c.authorized(a,|t|{
        let mut r=t.get("request",rid)?;
        if matches!(method,"service.agent.review_rollback"|"service.agent.rollback"){
            return rollback::resolve(c,t,&mut r,a,method,p);
        }
        if matches!(method,"service.agent.tool"|"service.agent.review_tool"|"service.agent.approve_tool"|"service.agent.provision"){
            return bridge::handle(c,t,&mut r,a,method,p)
        }
        if method=="service.agent.reconcile" {
            checked(a["role"]=="admin" && r["status"]=="waiting_agent" && r["round"]["id"]==p["round_id"],"denied")?;
            checked(r["round"]["until"].as_u64().is_some_and(|u|u<=t.now),"active_grant")?;
            let proof=text(p,"evidence")?;
            checked(p["decision"]=="close_without_retry","invalid_decision")?;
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
            return Ok(old["result"].clone())
        }
        let round=&r["round"];
        checked(r["status"]=="waiting_agent" && round["binding"]["principal"]==principal &&
            c.cfg["agents"][text(round,"role")?]==round["binding"],"denied")?;
        if method=="service.agent.claim" {
            checked(round["grant"].is_null(),"needs_reconciliation")?;
            let grant=id();
            let duration=round["binding"]["grant_ms"].as_u64().unwrap_or(120000).clamp(1000,120000);
            let response=json!({"grant":grant,"role":round["role"],"input":round["input"],"round_id":round["id"],"model":round["binding"]["model"]});
            r["round"]["actor"]=credential(a);
            r["round"]["grant"]=json!(hash(&grant));
            r["round"]["until"]=json!(t.now+duration);
            r["round"]["generation"]=c.cfg["generation"].clone();
            c.save(t,&mut r,"agent.claimed",None)?;
            return Ok(response)
        }
        checked(method=="service.agent.deliver" && round["actor"]==credential(a) && round["grant"]==hash(&text(p,"grant")?) &&
            round["generation"]==c.cfg["generation"] && round["until"].as_u64().is_some_and(|u|u>t.now),"stale")?;
        let ok=DomainPackages::validate_service(&round["spec"],&p["delivery"]).is_ok();
        let ack=json!({"round_id":round["id"],"accepted":ok,"digest":hash(&p["delivery"])});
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
