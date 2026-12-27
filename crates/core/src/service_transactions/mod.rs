//! Pure transaction decisions over a single, serializable conflict domain.
//!
//! Adapters hold the authoritative write lock across lease/permission validation,
//! apply, and commit of both this value and the request. Only a newly committed
//! dispatch response may pass the egress gate. Never expose the stored state to
//! a caller or infer a permission from a request payload.
use devdesk_domain::{Result, configuration_hash as hash, err};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod children;
pub use children::{link_remote, remote_proof, seal_child};
mod effects;
pub use effects::{Book, disputed};
pub mod outlook;
mod resources;
pub use resources::stock;
pub mod saga;
#[cfg(test)]
mod tests;

use effects::{Envelope, Evidence, Operation, Specification};
use resources::{Hold, Inventory, Revision};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Admin,
    Worker,
    Approver,
    Observer,
    Compensator,
    Requester,
}

/// All fields must be derived by the adapter, including the database clock and
/// a globally unique lease generation. Never accept these as part of a command.
pub struct Authority<'a> {
    pub request_id: &'a str,
    pub principal: &'a str,
    pub lease: &'a str,
    pub now_ms: u64,
    pub permission: Permission,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    commands: BTreeMap<String, Receipt>,
    stopped: BTreeSet<String>,
    operations: BTreeMap<String, Operation>,
    inventory: BTreeMap<String, Inventory>,
    holds: BTreeMap<String, Hold>,
    postings: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
    parents: BTreeMap<String, String>,
    #[serde(default)]
    inbox: BTreeMap<String, Envelope>,
    #[serde(default)]
    stops: BTreeMap<String, Value>,
    #[serde(default)]
    child_receipts: BTreeMap<String, Value>,
    #[serde(default)]
    remote: BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    fingerprint: String,
    result: Value,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Plan {
        spec: Specification,
    },
    Approve {
        key: String,
        digest: String,
        until: u64,
        /// Which question is answered. The digest alone names the content, and the same content
        /// is asked for again when an approval has ended.
        #[serde(default)]
        revision: Option<u64>,
    },
    Assessment,
    Delegations,
    Acknowledge {
        key: String,
        digest: String,
    },
    Abort {
        reason: String,
    },
    Reject {
        key: String,
        digest: String,
        attempt: u64,
        reason: String,
    },
    Revoke {
        key: String,
        digest: String,
        until: u64,
    },
    Permit {
        key: String,
    },
    Dispatch {
        key: String,
        attempt: u64,
    },
    ClosePermit {
        key: String,
        attempt: u64,
    },
    Observe {
        key: String,
        evidence: Evidence,
    },
    Audit {
        key: String,
    },
    Receive {
        key: String,
        target: String,
        message_id: String,
        evidence: Evidence,
    },
    Consume {
        key: String,
        envelope: String,
        revision: u64,
    },
    Reconcile {
        key: String,
        revision: u64,
        ticket: String,
        evidence: Evidence,
    },
    Probe {
        key: String,
        revision: u64,
    },
    ExtendProbes {
        key: String,
        revision: u64,
        limit: u64,
        until: u64,
        reason: String,
    },
    Correction {
        key: String,
        revision: u64,
        ticket: String,
        assignee: String,
    },
    CloseUnsent {
        key: String,
        revision: u64,
        reason: String,
    },
    Waive {
        key: String,
        revision: u64,
        units: u64,
        responsible: String,
        reason: String,
    },
    Inspect {
        key: String,
    },
    Cancel,
    Alias {
        key: String,
        alias: String,
    },
    Define {
        resource: String,
        capacity: u64,
    },
    Reserve {
        key: String,
        resource: String,
        units: u64,
        until: u64,
    },
    Renew {
        key: String,
        revision: u64,
        until: u64,
    },
    Confirm {
        key: String,
        revision: u64,
    },
    ReverseHold {
        key: String,
        revision: u64,
    },
    Release {
        key: String,
    },
    Expire {
        key: String,
    },
    Hold {
        key: String,
    },
    Atomic {
        changes: Vec<Revision>,
    },
}

fn ensure(ok: bool, code: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(err(code, "事务操作不满足准入条件"))
    }
}

fn identifier(id: &str) -> Result<()> {
    ensure(
        !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.chars().any(char::is_control),
        "invalid_params",
    )
}

impl Authority<'_> {
    fn allow(&self, permission: Permission) -> Result<()> {
        ensure(self.permission == permission, "denied")
    }
}

impl Ledger {
    fn read(value: &Value) -> Result<Self> {
        if value.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(value.clone()).map_err(|_| err("storage", "事务记录无法读取"))
    }

    fn write(self, value: &mut Value) -> Result<()> {
        *value = serde_json::to_value(self).map_err(|_| err("storage", "事务记录无法提交"))?;
        Ok(())
    }

    fn stopped(&self, request: &str) -> bool {
        let mut id = request;
        while !self.stopped.contains(id) {
            let Some(parent) = self.parents.get(id) else {
                return false;
            };
            id = parent;
        }
        true
    }

    fn stop_for(&mut self, a: &Authority<'_>, reason: &str) {
        self.stops
            .entry(a.request_id.to_owned())
            .or_insert_with(|| {
                json!({"revision":1,"reason":reason,
            "actor":a.principal,"at":a.now_ms,"role":a.permission})
            });
        self.stop(a.request_id);
    }

    fn stop(&mut self, request: &str) {
        self.stopped.insert(request.to_owned());
        let closing: Vec<_> = self
            .operations
            .iter()
            .filter(|(_, op)| self.stopped(&op.owner))
            .map(|(key, _)| key.clone())
            .collect();
        for key in closing {
            if let Some(op) = self.operations.get_mut(&key) {
                op.cancel();
            }
        }
    }

    fn execute(&mut self, a: &Authority<'_>, cmd: Command) -> Result<Value> {
        if matches!(
            &cmd,
            Command::Reserve { .. }
                | Command::Renew { .. }
                | Command::Confirm { .. }
                | Command::Release { .. }
                | Command::ReverseHold { .. }
                | Command::Plan { .. }
                | Command::Approve { .. }
                | Command::Permit { .. }
                | Command::Dispatch { .. }
                | Command::ClosePermit { .. }
        ) {
            self.clear_to_act(a.request_id)?;
            if self.child_receipts.contains_key(a.request_id) && !self.stopped(a.request_id) {
                return Err(err("terminal", "子调用已结束"));
            }
            if self.stopped(a.request_id)
                && matches!(
                    &cmd,
                    Command::Release { .. }
                        | Command::ReverseHold { .. }
                        | Command::Plan { .. }
                        | Command::Permit { .. }
                        | Command::Dispatch { .. }
                )
            {
                ensure(self.can_unwind(a.request_id), "needs_reconciliation")?;
            }
        }
        match cmd {
            Command::Cancel => {
                a.allow(Permission::Requester)?;
                self.stop_for(a, "cancelled");
                Ok(json!({"stopped":true}))
            }
            Command::Alias { key, alias } => {
                a.allow(Permission::Admin)?;
                identifier(&alias)?;
                ensure(
                    self.operations.contains_key(&key)
                        && !self.operations.contains_key(&alias)
                        && !self.aliases.contains_key(&alias),
                    "idempotency_conflict",
                )?;
                self.aliases.insert(alias, key);
                Ok(json!({"registered":true}))
            }
            Command::Plan { spec } => self.plan(a, spec),
            Command::Assessment => Ok(self.assess(a)),
            Command::Delegations => self.delegations(a),
            Command::Acknowledge { key, digest } => self.acknowledge(a, &key, &digest),
            Command::Abort { reason } => {
                a.allow(Permission::Worker)?;
                identifier(&reason)?;
                self.stop_for(a, &reason);
                Ok(json!({"stopped":true}))
            }
            Command::Reject {
                key,
                digest,
                attempt,
                reason,
            } => self.reject(a, &key, &digest, attempt, &reason),
            Command::Approve {
                key,
                digest,
                until,
                revision,
            } => self.approve(a, &key, &digest, until, revision),
            Command::Revoke { key, digest, until } => self.revoke(a, &key, &digest, until),
            Command::Permit { key } => self.permit(a, &key),
            Command::Dispatch { key, attempt } => self.dispatch(a, &key, attempt),
            Command::ClosePermit { key, attempt } => self.close_permit(a, &key, attempt),
            Command::Observe { key, evidence } => self.observe(a, &key, evidence),
            Command::Audit { key } => self.audit(a, &key),
            Command::Receive {
                key,
                target,
                message_id,
                evidence,
            } => self.receive(a, &key, &target, &message_id, evidence),
            Command::Consume {
                key,
                envelope,
                revision,
            } => self.consume(a, &key, &envelope, revision),
            Command::Reconcile {
                key,
                revision,
                ticket,
                evidence,
            } => self.reconcile(a, &key, revision, &ticket, evidence),
            Command::Probe { key, revision } => self.probe(a, &key, revision),
            Command::ExtendProbes {
                key,
                revision,
                limit,
                until,
                reason,
            } => self.extend_probes(a, &key, revision, limit, until, &reason),
            Command::Correction {
                key,
                revision,
                ticket,
                assignee,
            } => self.correction(a, &key, revision, &ticket, &assignee),
            Command::CloseUnsent {
                key,
                revision,
                reason,
            } => self.close_unsent(a, &key, revision, &reason),
            Command::Waive {
                key,
                revision,
                units,
                responsible,
                reason,
            } => self.waive(a, &key, revision, units, &responsible, &reason),
            Command::Inspect { key } => Ok(self.operation(a, &key)?.summary()),
            Command::Define { resource, capacity } => self.define(a, resource, capacity),
            Command::Reserve {
                key,
                resource,
                units,
                until,
            } => self.reserve(a, key, resource, units, until),
            Command::Renew {
                key,
                revision,
                until,
            } => self.renew(a, &key, revision, until),
            Command::Confirm { key, revision } => self.confirm(a, &key, revision),
            Command::ReverseHold { key, revision } => self.reverse_hold(a, &key, revision),
            Command::Release { key } => self.release(a, &key, false),
            Command::Expire { key } => self.release(a, &key, true),
            Command::Hold { key } => self.hold(a, &key),
            Command::Atomic { changes } => self.atomic(a, changes),
        }
    }
}

impl Receipt {
    fn replay(&self, fingerprint: &str) -> Result<Value> {
        ensure(self.fingerprint == fingerprint, "idempotency_conflict")?;
        let mut receipt = self.result.clone();
        receipt["replay"] = json!(true);
        Ok(receipt)
    }
}

/// An authenticated approver may recover a lost acknowledgement even after
/// the continuation moved on. A replay never creates or extends a grant.
pub fn approval_receipt(
    state: &Value,
    request_id: &str,
    principal: &str,
    command_id: &str,
    command: &Value,
) -> Result<Option<Value>> {
    identifier(request_id)?;
    identifier(principal)?;
    identifier(command_id)?;
    ensure(
        matches!(
            command["kind"].as_str(),
            Some("approve" | "reject" | "revoke")
        ),
        "denied",
    )?;
    let key = hash(&(request_id, principal, Permission::Approver, command_id));
    Ledger::read(state)?
        .commands
        .get(&key)
        .map(|prior| prior.replay(&hash(command)))
        .transpose()
}

/// Apply one authorized command. Errors never modify state, including failures
/// half way through a local atomic group. A replay cannot grant egress.
pub fn apply(
    state: &mut Value,
    a: &Authority<'_>,
    command_id: &str,
    command: &Value,
) -> Result<Value> {
    apply_inner(state, a, command_id, command, false)
}

/// For a sealed request or an already delivered mounted effect there is no
/// worker lease left to consume another callback. Persist adjudication and
/// its replay receipt together. This path cannot authorize any other command.
pub fn apply_late(
    state: &mut Value,
    a: &Authority<'_>,
    command_id: &str,
    command: &Value,
) -> Result<Value> {
    a.allow(Permission::Observer)?;
    ensure(command["kind"] == "receive", "denied")?;
    apply_inner(state, a, command_id, command, true)
}

fn apply_inner(
    state: &mut Value,
    a: &Authority<'_>,
    command_id: &str,
    command: &Value,
    late: bool,
) -> Result<Value> {
    identifier(a.request_id)?;
    identifier(a.principal)?;
    identifier(command_id)?;
    if matches!(a.permission, Permission::Worker | Permission::Compensator) {
        ensure(!a.lease.is_empty(), "stale_lease")?;
    }
    let mut ledger = Ledger::read(state)?;
    let cmd: Command = serde_json::from_value(command.clone())
        .map_err(|_| err("invalid_params", "无法解析事务命令"))?;
    if matches!(
        &cmd,
        Command::Inspect { .. }
            | Command::Hold { .. }
            | Command::Assessment
            | Command::Delegations
            | Command::Audit { .. }
    ) {
        return ledger.execute(a, cmd);
    }
    let key = hash(&(a.request_id, a.principal, a.permission, command_id));
    let fingerprint = hash(command);
    if let Some(prior) = ledger.commands.get(&key) {
        return prior.replay(&fingerprint);
    }
    let mut result = ledger.execute(a, cmd)?;
    if late && result["pending"] == true {
        let key = command["key"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少业务键"))?;
        ledger.consume_checked(
            a,
            key,
            result["envelope"]
                .as_str()
                .ok_or_else(|| err("invalid_params", "缺少收件"))?,
            result["revision"]
                .as_u64()
                .ok_or_else(|| err("invalid_params", "缺少版本"))?,
        )?;
        let applied = ledger.planned(a.request_id, key)?;
        result["pending"] = json!(false);
        result["stage"] = applied["stage"].clone();
        result["revision"] = applied["revision"].clone();
    }
    let mut saved = result.clone();
    if let Some(object) = saved.as_object_mut() {
        object.remove("dispatch");
        object.remove("probe");
    }
    ledger.commands.insert(
        key,
        Receipt {
            fingerprint,
            result: saved,
        },
    );
    ledger.write(state)?;
    Ok(result)
}

/// Read the original intent only after authenticating access to this exact
/// request. This internal view can contain business payloads. Do not send it
/// to API callers in lieu of the redacted assessment.
pub fn planned(state: &Value, request_id: &str, key: &str) -> Result<Value> {
    identifier(request_id)?;
    identifier(key)?;
    let ledger = Ledger::read(state)?;
    ledger.planned(request_id, key)
}

/// What the request left outside, and who answers for it.
pub fn residuals(state: &Value, request_id: &str) -> Result<Vec<Value>> {
    identifier(request_id)?;
    Ok(Ledger::read(state)?.residuals(request_id))
}

pub fn is_stopped(state: &Value, request_id: &str) -> Result<bool> {
    identifier(request_id)?;
    Ok(Ledger::read(state)?.stopped(request_id))
}

/// Called inside admission of a new child, before admitting any child action.
pub fn link_child(state: &mut Value, parent: &str, child: &str) -> Result<()> {
    identifier(parent)?;
    identifier(child)?;
    let mut ledger = Ledger::read(state)?;
    ensure(
        parent != child
            && !ledger.stopped(parent)
            && !ledger.stopped(child)
            && !ledger.child_receipts.contains_key(parent)
            && !ledger.remote.contains_key(child),
        "blocked",
    )?;
    if let Some(owner) = ledger.parents.get(child) {
        return ensure(owner == parent, "idempotency_conflict");
    }
    ensure(
        !ledger.parents.values().any(|id| id == child)
            && !ledger.operations.values().any(|op| op.owner == child)
            && !ledger.holds.values().any(|hold| hold.owner == child),
        "blocked",
    )?;
    ledger.clear_to_act(parent)?;
    let mut ancestor = parent;
    for depth in 0..64 {
        let Some(next) = ledger.parents.get(ancestor) else {
            break;
        };
        ensure(depth < 63 && next != child, "blocked")?;
        ancestor = next;
    }
    ledger.parents.insert(child.into(), parent.into());
    ledger.write(state)
}

/// Used by a trusted cancellation/timeout transaction. No external action runs.
pub fn cancel(state: &mut Value, request_id: &str) -> Result<()> {
    identifier(request_id)?;
    let mut ledger = Ledger::read(state)?;
    ledger.stop(request_id);
    ledger.write(state)
}

/// The caller additionally checks workflow, child receipt and output gates in
/// its enclosing transaction. Never advance on an unknown terminal status.
pub fn can_finish(state: &Value, request_id: &str, status: &str) -> Result<bool> {
    identifier(request_id)?;
    ensure(
        matches!(status, "completed" | "cancelled" | "failed"),
        "invalid_params",
    )?;
    let ledger = Ledger::read(state)?;
    let success = status == "completed";
    if ledger.clear_to_act(request_id).is_err() || (success && ledger.stopped(request_id)) {
        return Ok(false);
    }
    let mut ids = BTreeSet::from([request_id]);
    loop {
        let n = ids.len();
        for (child, parent) in &ledger.parents {
            if ids.contains(parent.as_str()) {
                ids.insert(child.as_str());
            }
        }
        if ids.len() == n {
            break;
        }
    }
    // Money that stayed outside is never reported as a completed cancellation.
    if status == "cancelled" && ids.iter().any(|id| !ledger.residuals(id).is_empty()) {
        return Ok(false);
    }
    for id in ids {
        if !ledger.acknowledged(id, success)
            || !ledger.operations_settled(id, success)
            || !ledger.holds_settled(id, success)
        {
            return Ok(false);
        }
    }
    Ok(true)
}
