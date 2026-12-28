//! A paid crop has an identity even when its HTTP response was lost. Only a
//! full set of signed target receipts releases unused project budget. A charge
//! proves neither the presence of the OCR body nor that it is safe to resend.
use super::*;
use crate::material_processor::ocr_policy::verify_receipt;
use devdesk_domain::MaterialRef;

pub(in crate::cluster) fn uncertain(t: &mut Tx, r: &Value) -> Outcome<bool> {
    if r["intent"]["effect"]["operation"] != "recognize" {
        return Ok(false);
    }
    let binding = t.get("ocr.binding", &hash(&(&r["id"], &r["step"])))?;
    Ok(binding["state"] == "awaiting_receipt" && binding["settlement"].is_null())
}

fn verify(binding: &Value, proofs: &Value) -> Outcome<u64> {
    let pages = binding["pages"].as_u64().ok_or("missing_pages")?;
    let regions = binding["regions"].as_u64().ok_or("missing_regions")?;
    let expected = pages
        .checked_mul(regions)
        .filter(|n| (1..=4096).contains(n))
        .ok_or("invalid_batch")?;
    let entries = proofs
        .as_array()
        .filter(|v| v.len() as u64 == expected)
        .ok_or("incomplete_proof")?;
    let public: [u8; 32] = STANDARD
        .decode(text(binding, "receipt_public_key")?)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or("invalid_receipt_key")?;
    let batch = text(binding, "batch_id")?;
    let mut total = 0u64;
    for (i, proof) in entries.iter().enumerate() {
        let i = i as u64;
        let id =
            MaterialRef::digest(format!("{batch}/{}/0/{}", i / regions, i % regions).as_bytes());
        checked(proof.to_string().len() <= 8192, "invalid_proof")?;
        let amount = verify_receipt(proof, &public, binding, &id).ok_or("invalid_proof")?;
        total = total.checked_add(amount).ok_or("invalid_charge")?;
    }
    Ok(total)
}

pub(in crate::cluster) fn reconcile(c: &Cluster, actor: &Value, p: &Value) -> Outcome<Value> {
    checked(actor["role"] == "admin", "denied")?;
    let rid = text(p, "request_id")?;
    let key = hash(&(rid, p["step"].as_u64().ok_or("missing_step")?));
    // Verify potentially large receipt sets without holding the writer lock.
    let binding = c.viewed(actor, |t| t.get("ocr.binding", &key))?;
    checked(
        matches!(
            binding["state"].as_str(),
            Some("awaiting_receipt" | "acknowledged" | "reconciled")
        ),
        "not_dispatched",
    )?;
    let charged = verify(&binding, &p["proofs"])?;
    let digest = hash(&p["proofs"]);
    c.authorized(actor,|t|{
        let mut current=t.get("ocr.binding",&key)?;
        if let Some(prior)=current.get("settlement"){
            checked(prior["digest"]==digest,"conflicting_evidence")?;
            return Ok(prior.clone())
        }
        checked(current==binding,"stale")?;
        let mut r=t.get("request",rid)?;
        let missing=binding["state"]=="awaiting_receipt";
        if missing {
            let stopped=r["status"]=="cancelling" && r["pending"]=="ocr_needs_reconciliation";
            let blocked=r["status"]=="blocked" && r["error"]["code"]=="ocr_needs_reconciliation";
            checked((stopped||blocked) && r["step"]==p["step"],"not_blocked")?;
        }
        let mut quota=t.get("meta",QUOTA)?;
        let unused=binding["estimated_micros"].as_u64().and_then(|v|v.checked_sub(charged)).ok_or("invalid_charge")?;
        quota["reserved_micros"]=json!(quota["reserved_micros"].as_u64().and_then(|v|v.checked_sub(unused)).ok_or("invalid_quota")?);
        let receipt=json!({"digest":digest,"charged_micros":charged,"released_micros":unused,"actor":actor["principal"],"at_ms":t.now,"body_available":!missing});
        current["settlement"]=receipt.clone();
        current["state"]=json!("reconciled");
        t.put("ocr.proofs",&key,&p["proofs"],None)?;
        t.put("ocr.binding",&key,&current,None)?;
        t.put("meta",QUOTA,&quota,None)?;
        let about=json!({"request_id":rid,"detail":{"digest":digest,"charged_micros":charged}});
        audit::note(t,audit::Kind::Provider,"reconcile",actor,about)?;
        if missing && r["status"]=="cancelling" {
            r["pending"]=json!("stopping");
            r["ocr_settlement"]=json!(digest);
            let open=kernel::transition::Open{
                delegate:r["delegating"].is_string(),
                ledger:binding::unsettled(t,&r,"cancelled")?,
                recognition:false,
            };
            if let Some(end)=kernel::transition::settled(&mut r,&open) {
                c.save(t,&mut r,&end.event,None)?;
            } else {
                c.save(t,&mut r,"request.cancelling",None)?;
            }
        } else if missing{
            let end=kernel::transition::given_up(&mut r,&coded("ocr_body_unavailable"),"request.failed",t.now);
            r["error"]["receipt_digest"]=json!(digest);
            c.save(t,&mut r,&end.event,None)?;
        }
        Ok(receipt)
    })
}
