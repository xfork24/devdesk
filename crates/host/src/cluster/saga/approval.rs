//! An approval is worth as much as the person who gave it. Once that person may no longer
//! approve, it is taken back, and somebody else can approve the same operation.
use super::*;

/// Takes back the approval of `key` if its approver lost the permission.
pub(in crate::cluster) fn lost(
    t: &mut Tx,
    ledger: &mut Value,
    r: &Value,
    key: &str,
) -> Outcome<()> {
    let approver = &r["approvers"][hash(&key)];
    if approver.is_null() || super::super::authorize(t, approver).is_ok() {
        return Ok(());
    }
    void(ledger, text(r, "id")?, t.now, key, "approval_revoked").map(drop)
}

pub(super) fn void(ledger: &mut Value, id: &str, now: u64, key: &str, why: &str) -> Outcome<bool> {
    let actor = authority(id, now, tx::Permission::Worker, "void");
    tx::saga::void_approval(ledger, &actor, key, why).map_err(|e| e.code)
}
