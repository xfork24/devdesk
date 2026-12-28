//! What an administrator decides about all calls at once: who may not call any more, and whether
//! the service takes new requests.
use super::*;

pub(super) fn revoke(c: &Cluster, a: &Value, p: &Value) -> Outcome<Value> {
    let (owner, role) = (text(a, "principal")?, text(a, "role")?);
    checked(role == "admin", "denied")?;
    let principal = text(p, "principal")?;
    let target = text(p, "role")?;
    checked(principal != owner, "denied")?;
    let key = hash(&(principal, target));
    c.authorized(a,|t|{
        let old=t.get("access",&key)?;
        let epoch=old["epoch"].as_u64().unwrap_or(1);
        let command=hash(&(owner,text(p,"command_id")?));
        if old["command"]==command{
            checked(old["signature"]==hash(p),"idempotency_conflict")?;
            return Ok(old)
        }
        checked(p["expected_epoch"]==epoch,"stale")?;
        let next=epoch.checked_add(1).ok_or("epoch_limit")?;
        let receipt=json!({"epoch":next,"at":t.now,"revoked_by":owner,"command":command,"signature":hash(p)});
        t.put("access",&key,&receipt,None)?;
        let about=json!({"reason":p["reason"],"detail":{"principal":principal,"role":target,"epoch":next}});
        audit::note(t,audit::Kind::Access,"revoke",a,about)?;
        Ok(receipt)
    })
}

pub(super) fn admission(c: &Cluster, a: &Value, p: &Value) -> Outcome<Value> {
    let (owner, role) = (text(a, "principal")?, text(a, "role")?);
    checked(role == "admin", "denied")?;
    c.authorized(a,|t|{
        let old=t.get("meta","admission")?;
        let revision=old["revision"].as_u64().unwrap_or(0);
        let key=hash(&(owner,text(p,"command_id")?));
        let prior=t.get("admission_audit",&key)?;
        if !prior.is_null() {
            checked(prior["signature"]==hash(p),"idempotency_conflict")?;
            return Ok(prior);
        }
        checked(p["expected_revision"]==revision && p["paused"].is_boolean(),"stale")?;
        let mut receipt=json!({"revision":revision+1,"paused":p["paused"],"actor":owner,"at":t.now,"signature":hash(p)});
        if !p["reason"].is_null() { receipt["reason"]=json!(text(p,"reason")?.trim()); }
        t.put("admission_audit",&key,&receipt,None)?;
        t.put("meta","admission",&receipt,None)?;
        let action=if p["paused"]==true {"pause"} else {"resume"};
        let about=json!({"reason":receipt["reason"],"detail":{"revision":revision+1}});
        audit::note(t,audit::Kind::Admission,action,a,about)?;
        Ok(receipt)
    })
}
