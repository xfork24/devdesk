//! These functions are storage-adapter operations under the same lock as
//! issuing a delegation or acknowledging its result. Caller-provided agent
//! output is never sufficient authority to call them.
use super::*;

impl Ledger {
    pub(super) fn acknowledged(&self, parent: &str, success: bool) -> bool {
        self.parents
            .iter()
            .filter(|(_, p)| *p == parent)
            .all(|(child, _)| {
                let Some(record) = self.child_receipts.get(child) else {
                    return false;
                };
                record["acknowledged"] == true && (!success || record["status"] == "completed")
            })
            && self
                .remote
                .values()
                .filter(|r| r["parent"] == parent)
                .all(|r| {
                    r["acknowledged"] == true
                        && r["conflict"] != true
                        && if success {
                            r["status"] == "completed"
                        } else {
                            r["status"] == "stopped" && r["effects_clear"] == true
                        }
                })
    }
    pub(super) fn can_unwind(&self, parent: &str) -> bool {
        self.acknowledged(parent, false)
            && self
                .parents
                .iter()
                .filter(|(_, p)| *p == parent)
                .all(|(child, _)| {
                    self.holds_settled(child, false)
                        && self.operations_settled(child, false)
                        && self.can_unwind(child)
                })
    }
    pub(super) fn acknowledge(
        &mut self,
        a: &Authority<'_>,
        key: &str,
        digest: &str,
    ) -> Result<Value> {
        a.allow(if self.stopped(a.request_id) {
            Permission::Compensator
        } else {
            Permission::Worker
        })?;
        let receipt = if self.parents.get(key).is_some_and(|p| p == a.request_id) {
            self.child_receipts.get_mut(key)
        } else {
            self.remote
                .get_mut(key)
                .filter(|v| v["parent"] == a.request_id)
        }
        .ok_or_else(|| err("not_found", "委托回执不存在"))?;
        ensure(
            receipt["digest"] == digest && receipt["conflict"] != true,
            "revision_conflict",
        )?;
        if receipt["acknowledged"] != true {
            receipt["acknowledged"] = json!(true);
            receipt["accepted_by"] = json!(a.principal);
            receipt["accepted_at"] = json!(a.now_ms);
        }
        Ok(json!({"acknowledged":true}))
    }

    pub(super) fn delegations(&self, a: &Authority<'_>) -> Result<Value> {
        ensure(a.permission != Permission::Requester, "denied")?;
        let children = self
            .parents
            .iter()
            .filter(|(_, p)| *p == a.request_id)
            .map(|(child, _)| json!({"key":child,"receipt":self.child_receipts.get(child)}))
            .chain(
                self.remote
                    .iter()
                    .filter(|(_, r)| r["parent"] == a.request_id)
                    .map(|(k, r)| json!({"key":k,"receipt":r})),
            )
            .collect::<Vec<_>>();
        Ok(json!({"delegations":children}))
    }
}

/// Record a local child's terminal result in its own commit. A parent must
/// explicitly acknowledge this receipt. Closing a child never closes siblings.
pub fn seal_child(state: &mut Value, child: &str, status: &str) -> Result<()> {
    identifier(child)?;
    let mut ledger = Ledger::read(state)?;
    let Some(parent) = ledger.parents.get(child) else {
        return Ok(());
    };
    if let Some(prior) = ledger.child_receipts.get(child) {
        return ensure(prior["status"] == status, "revision_conflict");
    }
    ensure(can_finish(state, child, status)?, "needs_reconciliation")?;
    let digest = hash(&(
        parent,
        child,
        status,
        &ledger
            .operations
            .iter()
            .filter(|(_, op)| op.owner == child)
            .collect::<Vec<_>>(),
    ));
    ledger.child_receipts.insert(
        child.into(),
        json!({"status":status,"digest":digest,"acknowledged":false}),
    );
    ledger.write(state)
}

/// Record the original target and operation identity *before* a cross-store
/// delegation can be sent. The target independently records stop-before-start
/// with cancel(state, child_id), then checks is_stopped before admission.
pub fn link_remote(state: &mut Value, parent: &str, key: &str, target: &str) -> Result<()> {
    identifier(parent)?;
    identifier(key)?;
    identifier(target)?;
    let mut ledger = Ledger::read(state)?;
    if let Some(row) = ledger.remote.get(key) {
        return ensure(
            row["target"] == target && row["parent"] == parent,
            "idempotency_conflict",
        );
    }
    ensure(
        !ledger.stopped(parent)
            && !ledger.child_receipts.contains_key(parent)
            && !ledger.parents.contains_key(key)
            && key != parent,
        "blocked",
    )?;
    ledger.clear_to_act(parent)?;
    ledger.remote.insert(
        key.into(),
        json!({"parent":parent,"target":target,"status":"pending","acknowledged":false}),
    );
    ledger.write(state)
}

/// The observer must authenticate the named target and verify the signed
/// effect inventory before asserting clearance. A completion proof cannot
/// substitute for the required later stop proof. Contradictory evidence is
/// committed as a discrepancy and never counted as a successful stop.
pub fn remote_proof(
    state: &mut Value,
    a: &Authority<'_>,
    key: &str,
    target: &str,
    proof: &str,
    stopped: bool,
    effects_clear: bool,
) -> Result<()> {
    a.allow(Permission::Observer)?;
    identifier(a.principal)?;
    identifier(proof)?;
    let mut ledger = Ledger::read(state)?;
    ensure(!effects_clear || stopped, "invalid_params")?;
    let row = ledger
        .remote
        .get_mut(key)
        .ok_or_else(|| err("not_found", "委托不存在"))?;
    ensure(
        row["parent"] == a.request_id && row["target"] == target,
        "denied",
    )?;
    let digest = hash(&(a.request_id, key, target, proof, stopped, effects_clear));
    if row["digest"] == digest {
        return Ok(());
    }
    let field = if stopped { "stop" } else { "delivery" };
    if row[field]["digest"] == digest || row["previous_stop"]["digest"] == digest {
        return Ok(());
    }
    let item = json!({"digest":digest,"proof":proof,"observer":a.principal,"at":a.now_ms,"clear":effects_clear});
    if !row[field].is_null() && !(stopped && effects_clear && row[field]["clear"] == false) {
        row["conflict"] = json!(true);
        row["discrepancy"] = item;
    } else {
        if !row[field].is_null() {
            row["previous_stop"] = row[field].clone();
        }
        row[field] = item;
        if stopped || row["status"] != "stopped" {
            row["status"] = json!(if stopped { "stopped" } else { "completed" });
            row["digest"] = json!(digest);
            row["effects_clear"] = json!(effects_clear);
            row["acknowledged"] = json!(false);
        }
    }
    ledger.write(state)
}
