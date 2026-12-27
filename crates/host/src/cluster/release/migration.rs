//! A protocol-only repin at a quiescent interaction. Never change code,
//! a provider, an effect or a pending question on behalf of a publisher.
use super::*;
use crate::cluster::{Cluster, Tx, checked};

pub(in crate::cluster) fn apply(
    cluster: &Cluster,
    t: &mut Tx,
    state: &mut Value,
    cmd: &Value,
) -> Result<Value> {
    let approval = text(cmd, "approval")?;
    let key = hash(&(approval, &state["source"]));
    let fingerprint = hash(cmd);
    if let Some(saved) = state["decisions"].get(&key) {
        checked(saved["fingerprint"] == fingerprint, "approval_already_used")?;
        return Ok(saved.clone());
    }
    check_revision(state, cmd)?;
    let request = text(cmd, "request_id")?;
    let source = text(cmd, "from")?;
    let target = text(cmd, "release_id")?;
    let mut row = t.get("request", request)?;
    checked(
        row["id"] == request
            && row["release_id"] == source
            && state["pins"][request]["release_id"] == source
            && row["revision"].is_u64()
            && row["revision"] == cmd["request_revision"],
        "request_revision_changed",
    )?;
    // V1 workers can leave an obsolete scheduled_for when suspending a V2
    // submission. Only queued/running are claimable. save() clears this stale
    // projection atomically with the checked waiting-state revision.
    checked(
        row["status"] == "waiting_interaction"
            && row["interaction"].is_object()
            && row["has_transactions"] != true
            && row["relay"].is_null(),
        "migration_unsafe",
    )?;
    let before = &state["manifests"][source];
    let after = &state["manifests"][target];
    checked(
        source != target
            && state["published"][target] == true
            && row["digest"] == after["package_digest"]
            && [
                "package_digest",
                "verified",
                "version",
                "bindings",
                "improvement",
            ]
            .iter()
            .all(|k| before[*k] == after[*k])
            && before["verified"].is_object()
            && cluster.matches_manifest(after),
        "incompatible_migration",
    )?;
    // Verify the way back, even if this request held the last reference.
    rollout::coverage(state, [source, target], None, t.now)?;
    let next = revision(state).checked_add(1).ok_or("revision_exhausted")?;
    state["revision"] = json!(next);
    state["pins"][request] = json!({"release_id":target,"revision":next});
    row["manifest"] = snapshot(state, request).ok_or("missing_release")?;
    devdesk_core::service_runtime::decision::repin(&mut row, target, &fingerprint)
        .map_err(|e| e.code)?;
    row["release_revision"] = json!(next);
    row["migration"] =
        json!({"from":source,"to":target,"fingerprint":fingerprint,"actor":cmd["approved_by"]});
    cluster.save(t, &mut row, "request.migrated", None)?;
    let receipt = json!({"op":"migrate","approval":approval,"approved_by":cmd["approved_by"],"scope":cmd["scope"],
        "fingerprint":fingerprint,"request_id":request,"previous":source,"release_id":target,
        "at_ms":t.now,"revision":next,"request_revision":row["revision"]});
    state["decisions"][key] = receipt.clone();
    Ok(receipt)
}
