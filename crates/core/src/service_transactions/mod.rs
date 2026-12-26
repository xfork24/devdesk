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

mod effects;
mod resources;
#[cfg(test)]
mod tests;

use effects::{Evidence, Operation, Specification};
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
    },
    Assessment,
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
        match cmd {
            Command::Cancel => {
                a.allow(Permission::Requester)?;
                self.stop(a.request_id);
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
            Command::Reject {
                key,
                digest,
                attempt,
                reason,
            } => self.reject(a, &key, &digest, attempt, &reason),
            Command::Approve { key, digest, until } => self.approve(a, &key, &digest, until),
            Command::Revoke { key, digest, until } => self.revoke(a, &key, &digest, until),
            Command::Permit { key } => self.permit(a, &key),
            Command::Dispatch { key, attempt } => self.dispatch(a, &key, attempt),
            Command::ClosePermit { key, attempt } => self.close_permit(a, &key, attempt),
            Command::Observe { key, evidence } => self.observe(a, &key, evidence),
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

/// Apply one authorized command. Errors never modify state, including failures
/// half way through a local atomic group. A replay cannot grant egress.
pub fn apply(
    state: &mut Value,
    a: &Authority<'_>,
    command_id: &str,
    command: &Value,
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
        Command::Inspect { .. } | Command::Hold { .. } | Command::Assessment
    ) {
        return ledger.execute(a, cmd);
    }
    let key = hash(&(a.request_id, a.principal, a.permission, command_id));
    let fingerprint = hash(command);
    if let Some(prior) = ledger.commands.get(&key) {
        ensure(prior.fingerprint == fingerprint, "idempotency_conflict")?;
        let mut receipt = prior.result.clone();
        receipt["replay"] = json!(true);
        return Ok(receipt);
    }
    let result = ledger.execute(a, cmd)?;
    let mut saved = result.clone();
    if let Some(object) = saved.as_object_mut() {
        object.remove("dispatch");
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

/// Called inside admission of a new child, before admitting any child action.
pub fn link_child(state: &mut Value, parent: &str, child: &str) -> Result<()> {
    identifier(parent)?;
    identifier(child)?;
    let mut ledger = Ledger::read(state)?;
    ensure(
        parent != child && !ledger.stopped(parent) && !ledger.stopped(child),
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
    if success && ledger.stopped(request_id) {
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
    for id in ids {
        if !ledger.operations_settled(id, success) || !ledger.holds_settled(id, success) {
            return Ok(false);
        }
    }
    Ok(true)
}
